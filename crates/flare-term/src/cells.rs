//! Cells are not characters (Prism Terminal's termCells.ts, rule 21). The screen counts
//! cells: a wide character is two (the second a spacer of width 0), an emoji is one
//! character, a combining sequence is one cell holding several. Every text position here
//! is a char index (Unicode scalar value), and every caller converts through `index`.

/// What one screen cell holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellInfo {
    /// What the cell holds; "" for an empty cell and for a wide character's spacer.
    pub chars: String,
    /// 1, 2 for a wide character, 0 for its spacer.
    pub width: u8,
}

/// The cells as one string, with the char index where each cell's text starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellText {
    /// Empty cells as spaces, spacers as nothing.
    pub text: String,
    /// `index[i]` is where cell i's text starts (a spacer shares its character's);
    /// `index[cells.len()]` is the text length in chars.
    pub index: Vec<usize>,
    /// The cell just past the last one holding anything.
    pub text_end: usize,
}

/// Builds the text of a row of cells, empty cells as spaces.
pub fn cell_text(cells: &[CellInfo]) -> CellText {
    let mut text = String::new();
    let mut text_len = 0usize;
    let mut text_end = 0usize;
    let mut index = Vec::with_capacity(cells.len() + 1);
    for (i, cell) in cells.iter().enumerate() {
        if cell.width == 0 {
            index.push(if i > 0 { index[i - 1] } else { text_len });
            continue;
        }
        index.push(text_len);
        let piece = if cell.chars.is_empty() {
            " "
        } else {
            cell.chars.as_str()
        };
        text.push_str(piece);
        text_len += piece.chars().count();
        if !cell.chars.is_empty() {
            text_end = i + usize::from(cell.width.max(1));
        }
    }
    index.push(text_len);
    CellText {
        text,
        index,
        text_end,
    }
}

/// Where a cursor `back` cells before (or, negative, after) the position (`row`, `col`)
/// lands on a screen `cols` wide, following the wrap. Rows are never walked above 0.
pub fn cell_from(row: i32, col: i32, back: i32, cols: i32) -> (i32, i32) {
    let mut r = row;
    let mut c = col - back;
    while c < 0 && r > 0 {
        c += cols;
        r -= 1;
    }
    while c >= cols {
        c -= cols;
        r += 1;
    }
    (r, c.max(0))
}

/// One cell read into the reusable scratch: its chars and its width.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScratchCell {
    pub chars: String,
    pub width: u8,
}

impl ScratchCell {
    /// Back to ("", 1), keeping the buffer (perf 2026-12-23: a fresh `ScratchCell` per cell
    /// dropped it, so every cell read allocated).
    pub fn reset(&mut self) {
        self.chars.clear();
        self.width = 1;
    }
}

impl Default for ScratchCell {
    fn default() -> Self {
        Self {
            chars: String::new(),
            width: 1,
        }
    }
}

/// One line of a buffer, as the cell reader sees it.
pub trait LineLike {
    fn is_wrapped(&self) -> bool;
    /// Loads cell `x` into `into`; false when the line has no such cell.
    fn load_cell(&self, x: usize, into: &mut ScratchCell) -> bool;
    /// Appends an exact, self-delimiting signature of everything `load_cell` reads of cells
    /// `0..cols` AND of their hyperlinks to `out`, so two lines with equal signatures read the same
    /// (perf 2026-12-23). It is compared word for word, never by a hash alone: terminal output is
    /// untrusted, and a crafted hash collision must not make a cached link stand for other text.
    /// False, the default, when the line cannot give one cheaply (`out` is then left as it was):
    /// the reader builds the line instead.
    fn content_sig(&self, _cols: usize, _out: &mut Vec<u64>) -> bool {
        false
    }
    /// Appends the text of cells `0..cols` as `logical_line` joins it (an empty cell as a space, a
    /// spacer as nothing) and, per cell, how many chars it gave (0 only for a spacer).
    fn push_text(
        &self,
        cols: usize,
        out: &mut String,
        counts: &mut Vec<u32>,
        scratch: &mut ScratchCell,
    ) {
        for x in 0..cols {
            scratch.reset();
            // A missing cell reads as ("", 1), as `buffer_row_cells` reads it.
            self.load_cell(x, scratch);
            if scratch.width == 0 {
                counts.push(0);
            } else if scratch.chars.is_empty() {
                out.push(' ');
                counts.push(1);
            } else {
                out.push_str(&scratch.chars);
                counts.push(scratch.chars.chars().count() as u32);
            }
        }
    }
    /// Whether some cell of `0..cols` reads as text starting with `c`, without copying any cell.
    fn starts_any_cell_with(&self, cols: usize, c: char, scratch: &mut ScratchCell) -> bool {
        (0..cols).any(|x| {
            scratch.reset();
            self.load_cell(x, scratch) && scratch.chars.starts_with(c)
        })
    }
}

/// Appends `s` to a signature: its length, then its bytes in words (`LineLike::content_sig`).
pub fn sig_str(out: &mut Vec<u64>, s: &str) {
    out.push(s.len() as u64);
    for chunk in s.as_bytes().chunks(8) {
        let mut w = [0u8; 8];
        w[..chunk.len()].copy_from_slice(chunk);
        out.push(u64::from_le_bytes(w));
    }
}

/// Values by the exact signature of raw rows (`LineLike::content_sig`): a bucket per seeded 64-bit hash
/// (`sig_hash`), and in it the whole signature, compared word for word before a hit counts, so a crafted
/// collision only shares a bucket (security 2026-12-23).
pub struct SigMap<V> {
    map: std::collections::HashMap<u64, SigBucket<V>>,
}

/// The entries of one `SigMap` hash: each whole signature and its value.
type SigBucket<V> = Vec<(Box<[u64]>, V)>;

impl<V> Default for SigMap<V> {
    fn default() -> Self {
        Self::with_capacity(0)
    }
}

impl<V> SigMap<V> {
    pub fn with_capacity(n: usize) -> Self {
        Self {
            map: std::collections::HashMap::with_capacity(n),
        }
    }

    pub fn get(&self, h: u64, sig: &[u64]) -> Option<&V> {
        self.map
            .get(&h)?
            .iter()
            .find(|(k, _)| &k[..] == sig)
            .map(|(_, v)| v)
    }

    /// Takes the entry out, its signature with it (moved on, never copied).
    pub fn take(&mut self, h: u64, sig: &[u64]) -> Option<(Box<[u64]>, V)> {
        let bucket = self.map.get_mut(&h)?;
        let i = bucket.iter().position(|(k, _)| &k[..] == sig)?;
        let hit = bucket.swap_remove(i);
        if bucket.is_empty() {
            self.map.remove(&h);
        }
        Some(hit)
    }

    pub fn insert(&mut self, h: u64, sig: Box<[u64]>, v: V) {
        self.map.entry(h).or_default().push((sig, v));
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// A per-process seed for `sig_hash`, so a bucket cannot be aimed at from outside.
fn sig_seed() -> u64 {
    static SEED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SEED.get_or_init(|| {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(0x5EED);
        h.finish() | 1
    })
}

/// A fast seeded hash of a signature: it only picks the `SigMap` bucket; equality is always checked.
pub fn sig_hash(sig: &[u64]) -> u64 {
    let seed = sig_seed();
    let k = u128::from(seed | 0x9E37_79B9_7F4A_7C15);
    let mut h = seed;
    for &w in sig {
        let x = u128::from(h ^ w) * k;
        h = (x as u64) ^ ((x >> 64) as u64);
    }
    h
}

/// A buffer of lines.
pub trait BufferLike {
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn line(&self, y: usize) -> Option<&dyn LineLike>;
}

/// The cells of one row. None for a missing line; otherwise `cols` cells, every read going
/// through the ONE `scratch`, each value copied out. A missing cell reads as ("", 1).
pub fn buffer_row_cells(
    line: Option<&dyn LineLike>,
    cols: usize,
    scratch: &mut ScratchCell,
) -> Option<Vec<CellInfo>> {
    let line = line?;
    let mut out = Vec::with_capacity(cols);
    for x in 0..cols {
        scratch.reset();
        line.load_cell(x, scratch);
        out.push(CellInfo {
            chars: scratch.chars.clone(),
            width: scratch.width,
        });
    }
    Some(out)
}

/// The logical line holding buffer row `y`: its first and last rows across wraps, every
/// cell's width, the joined text, its index and the cell just past the last printed one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogicalLine {
    pub first: usize,
    pub last: usize,
    pub widths: Vec<u8>,
    pub text: String,
    pub index: Vec<usize>,
    pub text_end: usize,
    /// Where in `text` (char index) a row broken BY HAND starts (`by_hand`); empty unless asked
    /// for (`logical_line_in` with `hand`).
    pub joins: Vec<usize>,
    /// The read stopped at the window's top edge although the line goes on above it.
    pub cut_top: bool,
    /// The read stopped at the window's bottom edge although the line goes on below it.
    pub cut_bottom: bool,
}

/// What a path's piece can be made of: one character that is not a break of `paths.rs`
/// (white space, a quote, `<>|*?`) and not a box-drawing character (a table's or a frame's
/// edge, U+2500-U+257F). PT termCells.ts `PATHISH`.
fn pathish(s: &str) -> bool {
    let mut it = s.chars();
    let (Some(c), None) = (it.next(), it.next()) else {
        return false;
    };
    !(c.is_whitespace()
        || matches!(c, '"' | '\'' | '`' | '<' | '>' | '|' | '*' | '?')
        || ('\u{2500}'..='\u{257F}').contains(&c))
}

/// A ROW THE PROGRAM BROKE BY HAND (owner, 2026-10-21, PT #250: a path Claude printed was not a
/// link). Claude Code breaks its own lines at the window's width and writes each row on its own,
/// so the second row is never marked wrapped, and a long path became two pieces that each named
/// nothing. Row `y` carries on row `y - 1` when that row's last cell and this row's first both
/// hold a piece of a path, and the piece across the edge has a separator in it. Only PATHS are
/// read across it: a path that exists lights up, and a sentence that ends at the edge stays.
pub fn by_hand(b: &dyn BufferLike, cols: usize, y: usize, scratch: &mut ScratchCell) -> bool {
    if y == 0 || cols < 2 {
        return false;
    }
    let (Some(row), Some(above)) = (b.line(y), b.line(y - 1)) else {
        return false;
    };
    by_hand_rows(above, row, cols, scratch)
}

/// `by_hand` over the two rows themselves: `row` carries on `above`.
pub fn by_hand_rows(
    above: &dyn LineLike,
    row: &dyn LineLike,
    cols: usize,
    scratch: &mut ScratchCell,
) -> bool {
    if cols < 2 || row.is_wrapped() {
        return false;
    }
    // The cell as (pathish, holds a separator), or None for a wide character's spacer (skipped, as
    // PT's width 0 ""). Read through the one scratch, nothing copied (perf 2026-12-23).
    let mut at = |line: &dyn LineLike, x: usize| -> Option<(bool, bool)> {
        scratch.reset();
        line.load_cell(x, scratch);
        (!(scratch.chars.is_empty() && scratch.width == 0))
            .then(|| (pathish(&scratch.chars), scratch.chars.contains(['\\', '/'])))
    };
    let edge_ok = |c: Option<(bool, bool)>| c.is_some_and(|c| c.0);
    if !edge_ok(at(above, cols - 1)) || !edge_ok(at(row, 0)) {
        return false;
    }
    let mut sep = false;
    for x in (0..cols).rev() {
        let Some((ok, s)) = at(above, x) else {
            continue;
        };
        if !ok {
            break;
        }
        sep |= s;
    }
    for x in 0..cols {
        let Some((ok, s)) = at(row, x) else { continue };
        if !ok {
            break;
        }
        sep |= s;
    }
    sep
}

pub fn logical_line(b: &dyn BufferLike, cols: usize, y: usize) -> LogicalLine {
    logical_line_in(b, cols, y, false)
}

/// `logical_line`, and with `hand` across rows broken `by_hand` too, with `joins` saying where
/// those rows start in the text (PT termCells.ts `logicalLine(..., hand)`).
pub fn logical_line_in(b: &dyn BufferLike, cols: usize, y: usize, hand: bool) -> LogicalLine {
    logical_line_win(b, cols, y, hand, 0, usize::MAX)
}

/// How many rows each way from the row asked about the link scan reads of one logical line: a link or a
/// path is a few KB at most, and a megabyte of JSON on one line is thousands of rows (review #39).
pub const SCAN_WINDOW_ROWS: usize = 24;

/// `logical_line_in`, but the walk goes no further than `reach` rows from `y` each way, and never above
/// row `floor`: the line is read as a piece. The scan walks a long line piece by piece (each starting
/// where the last ended), so its work per pass is the window's, not the whole line's.
pub fn logical_line_win(
    b: &dyn BufferLike,
    cols: usize,
    y: usize,
    hand: bool,
    floor: usize,
    reach: usize,
) -> LogicalLine {
    let ext = line_extent(b, cols, y, hand, floor, reach);
    logical_line_of(b, cols, &ext)
}

/// Where a logical line read by `logical_line_win` starts and ends, without reading its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineExtent {
    pub first: usize,
    pub last: usize,
    pub cut_top: bool,
    pub cut_bottom: bool,
}

/// The rows `logical_line_win` would read, and whether it cut the line at either edge.
pub fn line_extent(
    b: &dyn BufferLike,
    cols: usize,
    y: usize,
    hand: bool,
    floor: usize,
    reach: usize,
) -> LineExtent {
    let mut scratch = ScratchCell::default();
    let mut goes_on = |r: usize| {
        b.line(r).is_some_and(LineLike::is_wrapped) || (hand && by_hand(b, cols, r, &mut scratch))
    };
    let lo = floor.max(y.saturating_sub(reach));
    let hi = y.saturating_add(reach);
    let mut first = y;
    while first > lo && goes_on(first) {
        first -= 1;
    }
    let mut last = y;
    while last + 1 < b.len() && last < hi && goes_on(last + 1) {
        last += 1;
    }
    let cut_top = first > 0 && first == lo && goes_on(first);
    let cut_bottom = last + 1 < b.len() && last >= hi && goes_on(last + 1);
    LineExtent {
        first,
        last,
        cut_top,
        cut_bottom,
    }
}

/// The logical line over the rows of `ext`.
pub fn logical_line_of(b: &dyn BufferLike, cols: usize, ext: &LineExtent) -> LogicalLine {
    let LineExtent {
        first,
        last,
        cut_top,
        cut_bottom,
    } = *ext;
    let mut scratch = ScratchCell::default();
    // The text, widths and index are built straight from the cells through the one scratch, as
    // `cell_text` would from a `Vec<CellInfo>`, with no String per cell (perf 2026-12-23).
    let mut hand_rows = Vec::new();
    let span = (last - first + 1).saturating_mul(cols);
    let mut widths: Vec<u8> = Vec::with_capacity(span);
    let mut index: Vec<usize> = Vec::with_capacity(span + 1);
    let mut text = String::with_capacity(span);
    let mut text_len = 0usize;
    let mut text_end = 0usize;
    for i in first..=last {
        let line = b.line(i);
        if i > first && !line.is_some_and(LineLike::is_wrapped) {
            hand_rows.push(i - first);
        }
        let Some(line) = line else { continue };
        for x in 0..cols {
            scratch.reset();
            line.load_cell(x, &mut scratch);
            let k = widths.len();
            let width = scratch.width;
            widths.push(width);
            if width == 0 {
                index.push(if k > 0 { index[k - 1] } else { text_len });
                continue;
            }
            index.push(text_len);
            if scratch.chars.is_empty() {
                text.push(' ');
                text_len += 1;
            } else {
                text.push_str(&scratch.chars);
                text_len += scratch.chars.chars().count();
                text_end = k + usize::from(width.max(1));
            }
        }
    }
    index.push(text_len);
    let joins = hand_rows
        .iter()
        .filter_map(|k| index.get(k * cols).copied())
        .collect();
    LogicalLine {
        first,
        last,
        widths,
        text,
        index,
        text_end,
        joins,
        cut_top,
        cut_bottom,
    }
}

/// The char index of the cell at buffer row `row`, column `col`, clamped to the line.
pub fn char_at_cell(line: &LogicalLine, cols: usize, row: i32, col: i32) -> usize {
    let cell = (row - line.first as i32) as i64 * cols as i64 + i64::from(col);
    let last = line.index.len() - 1;
    line.index[cell.clamp(0, last as i64) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::links::find_links;

    /// `T("ab")`: one width-1 cell per char. `W("日")`: a wide cell and its spacer.
    enum Part {
        T(&'static str),
        W(&'static str),
    }

    fn cells(parts: &[Part], pad: usize) -> Vec<CellInfo> {
        let mut out = Vec::new();
        for part in parts {
            match part {
                Part::T(s) => {
                    for ch in s.chars() {
                        out.push(CellInfo {
                            chars: ch.to_string(),
                            width: 1,
                        });
                    }
                }
                Part::W(s) => {
                    out.push(CellInfo {
                        chars: (*s).to_string(),
                        width: 2,
                    });
                    out.push(CellInfo {
                        chars: String::new(),
                        width: 0,
                    });
                }
            }
        }
        out.extend((0..pad).map(|_| CellInfo {
            chars: String::new(),
            width: 1,
        }));
        out
    }

    #[test]
    fn cell_text_trailing_blanks_are_spaces() {
        let t = cell_text(&cells(&[Part::T("PS C:\\> ")], 3));
        assert_eq!(t.text, "PS C:\\>    ");
        assert_eq!(t.text_end, 8);
        assert_eq!(t.index[8], 8);
    }

    #[test]
    fn cell_text_wide_is_two_cells_one_char() {
        let t = cell_text(&cells(&[Part::T("a"), Part::W("日"), Part::T("b")], 0));
        assert_eq!(t.text, "a日b");
        assert_eq!(t.index, vec![0, 1, 1, 2, 3]);
        assert_eq!(t.text_end, 4);
    }

    #[test]
    fn cell_text_emoji_keeps_link_edges() {
        let t = cell_text(&cells(&[Part::W("😀"), Part::T(" https://a.io/x more")], 0));
        let link = find_links(&t.text)[0];
        let first_h = 3usize;
        let after_x = 3 + "https://a.io/x".chars().count();
        let on = |cell: usize| t.index[cell] >= link.start && t.index[cell] < link.end;
        assert!(on(first_h));
        assert!(on(after_x - 1));
        assert!(!on(after_x));
    }

    #[test]
    fn cell_from_walks_back_over_wraps() {
        assert_eq!(cell_from(5, 2, 4, 10), (4, 8));
    }

    #[test]
    fn cell_from_moves_right_wrapping() {
        assert_eq!(cell_from(5, 9, -1, 10), (6, 0));
        assert_eq!(cell_from(5, 7, -1, 10), (5, 8));
    }

    #[test]
    fn cell_from_never_above_row_zero() {
        assert_eq!(cell_from(0, 1, 5, 10), (0, 0));
    }

    struct Row {
        text: &'static str,
        wrapped: bool,
    }
    impl LineLike for Row {
        fn is_wrapped(&self) -> bool {
            self.wrapped
        }
        fn load_cell(&self, x: usize, into: &mut ScratchCell) -> bool {
            into.chars = self
                .text
                .chars()
                .nth(x)
                .map(|c| c.to_string())
                .unwrap_or_default();
            into.width = 1;
            true
        }
    }
    struct Buf {
        rows: Vec<Row>,
    }
    impl BufferLike for Buf {
        fn len(&self) -> usize {
            self.rows.len()
        }
        fn line(&self, y: usize) -> Option<&dyn LineLike> {
            self.rows.get(y).map(|r| r as &dyn LineLike)
        }
    }
    fn buf(rows: &[(&'static str, bool)]) -> Buf {
        Buf {
            rows: rows
                .iter()
                .map(|&(text, wrapped)| Row { text, wrapped })
                .collect(),
        }
    }

    #[test]
    fn logical_line_joins_from_any_row() {
        let b = buf(&[
            ("$ ls", false),
            ("abcd", false),
            ("efgh", true),
            ("ij", true),
            ("next", false),
        ]);
        for y in [1, 2, 3] {
            let l = logical_line(&b, 4, y);
            assert_eq!((l.first, l.last), (1, 3));
            assert_eq!(l.text, "abcdefghij  ");
            assert_eq!(l.text_end, 10);
        }
    }

    // Owner, 2026-10-21 (PT #250): Claude Code breaks its own lines at the window's width and
    // writes each row on its own, so the next row is never marked wrapped.
    #[test]
    fn a_path_cut_at_the_edge_carries_on_into_the_next_row() {
        let b = buf(&[("at C:\\t\\scra", false), ("tch\\a.exe", false)]);
        assert!(by_hand(&b, 12, 1, &mut ScratchCell::default()));
        let l = logical_line_in(&b, 12, 1, true);
        assert_eq!((l.first, l.last), (0, 1));
        assert_eq!(l.text.trim_end(), "at C:\\t\\scratch\\a.exe");
        assert_eq!(l.joins, vec![12]);
        // Not asked for: the line is the row, as before.
        let l = logical_line(&b, 12, 1);
        assert_eq!((l.first, l.joins.len()), (1, 0));
        // A wrapped row is no join.
        let w = buf(&[("at C:\\t\\scra", false), ("tch\\a.exe", true)]);
        assert!(logical_line_in(&w, 12, 1, true).joins.is_empty());
    }

    #[test]
    fn no_hand_break_when_short_blank_or_no_separator() {
        let no = |rows: &[(&'static str, bool)], cols: usize| {
            !by_hand(&buf(rows), cols, 1, &mut ScratchCell::default())
        };
        assert!(no(&[("at C:\\t\\sc", false), ("ratch\\a.exe", false)], 12));
        assert!(no(&[("at C:\\t\\scra", false), (" tch\\a.exe", false)], 12));
        assert!(no(&[("a sentence e", false), ("nds here", false)], 12));
        // A frame's edge is no path.
        assert!(no(
            &[
                ("\u{2502} C:\\t\\a \u{2502}", false),
                ("\u{2502} b \u{2502}", false)
            ],
            10
        ));
        // A quote is a break.
        assert!(no(&[("x \"C:\\t\\ab\"", false), ("\"cd", false)], 11));
    }

    #[test]
    fn char_at_cell_clamps() {
        let b = buf(&[("abcd", false), ("ef", true)]);
        let l = logical_line(&b, 4, 0);
        assert_eq!(char_at_cell(&l, 4, 1, 1), 5);
        assert_eq!(char_at_cell(&l, 4, 0, -3), 0);
        assert_eq!(char_at_cell(&l, 4, 9, 9), l.text.chars().count());
    }

    #[test]
    fn buffer_row_cells_reuses_one_scratch() {
        use std::cell::{Cell, RefCell};
        struct Counting {
            calls: Cell<usize>,
            addrs: RefCell<Vec<usize>>,
            text: &'static str,
        }
        impl LineLike for Counting {
            fn is_wrapped(&self) -> bool {
                false
            }
            fn load_cell(&self, x: usize, into: &mut ScratchCell) -> bool {
                self.calls.set(self.calls.get() + 1);
                self.addrs.borrow_mut().push(into as *const _ as usize);
                into.chars = self
                    .text
                    .chars()
                    .nth(x)
                    .map(|c| c.to_string())
                    .unwrap_or_default();
                true
            }
        }
        let line = Counting {
            calls: Cell::new(0),
            addrs: RefCell::new(Vec::new()),
            text: "ab",
        };
        let mut scratch = ScratchCell::default();
        let got = buffer_row_cells(Some(&line), 3, &mut scratch).unwrap();
        let expect = vec![
            CellInfo {
                chars: "a".into(),
                width: 1,
            },
            CellInfo {
                chars: "b".into(),
                width: 1,
            },
            CellInfo {
                chars: String::new(),
                width: 1,
            },
        ];
        assert_eq!(got, expect);
        assert_eq!(line.calls.get(), 3);
        let addrs = line.addrs.borrow();
        assert!(addrs.iter().all(|a| *a == addrs[0]));
    }
}
