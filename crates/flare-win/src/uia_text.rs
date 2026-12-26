//! The terminal's text as UI Automation sees it on Windows (issue #70, part 2): the counterpart of
//! [`crate::ax_caret`] on macOS. Narrator, Magnifier and other tools read a text control through ranges, which they
//! move by characters, words and lines, and turn into text and rectangles.
//!
//! This module holds the rules, pure and on every system, so they are tested without a window or COM. A range is two
//! places on the screen, never a copy of text. Every call takes the screen as it is now and clamps to it, so output or
//! a resize between two calls of a tool never makes a range invalid. A panic in a COM method ends the process, so
//! nothing here panics, whatever the range or the screen holds.
//!
//! Places given back have one spelling: the end of a row is the start of the row below, and the end of the screen is
//! column 0 of the row after the last. Places taken may use either.

use crate::system_caret::CARET_W;

/// A cell of the screen, or the place just before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub row: usize,
    pub col: usize,
}

/// The cells from `start` up to `end`, `end` not included. The same place twice is an empty range (a caret).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextRange {
    pub start: Pos,
    pub end: Pos,
}

/// Selected cells on one row of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub row: usize,
    pub col: usize,
    pub width: usize,
}

/// One row of the screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenRow {
    pub text: String,
    /// Where each cell starts in `text`, in bytes, and the text's length last: one more than there are columns. The
    /// second cell of a wide character is empty; every other cell holds a character, a blank one a space.
    pub offsets: Vec<usize>,
    /// The row continues the one above it (a soft wrap).
    pub wrapped: bool,
}

/// The visible screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Screen {
    pub cols: usize,
    pub rows: Vec<ScreenRow>,
    /// The selected cells, from the top down.
    pub selection: Vec<Span>,
    /// The selection is a rectangle, so its rows are separate pieces.
    pub block: bool,
}

/// Where the screen is read from. A tool may ask from any thread.
pub trait ScreenSource: Send + Sync {
    /// The screen now, or `None` once the terminal is gone.
    fn read(&self) -> Option<Screen>;
}

/// What a range grows to or moves by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// One character, with its combining marks and both cells of a wide one.
    Character,
    /// A run of text and the blanks after it. It may go on over a soft wrap.
    Word,
    /// One row of the screen.
    Line,
    /// The whole screen.
    Document,
}

impl Unit {
    /// UI Automation's `TextUnit` value: Format counts as Word, and Paragraph and Page as the whole document, as in
    /// Windows Terminal. `None` for a value it does not define.
    pub fn from_uia(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::Character),
            1 | 2 => Some(Self::Word),
            3 => Some(Self::Line),
            4..=6 => Some(Self::Document),
            _ => None,
        }
    }
}

/// One end of a range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endpoint {
    Start,
    End,
}

impl TextRange {
    /// The empty range at `at`.
    pub fn empty(at: Pos) -> Self {
        Self { start: at, end: at }
    }

    /// The place of one end.
    pub fn at(&self, end: Endpoint) -> Pos {
        match end {
            Endpoint::Start => self.start,
            Endpoint::End => self.end,
        }
    }
}

/// A rectangle in the window's client area, physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

// Inside, a place is one number: the cells before it, counted row by row. `total` is the end of the screen.
impl Screen {
    fn total(&self) -> usize {
        self.rows.len().saturating_mul(self.cols)
    }

    fn place(&self, pos: Pos) -> usize {
        if pos.row >= self.rows.len() {
            return self.total();
        }
        pos.row
            .saturating_mul(self.cols)
            .saturating_add(pos.col.min(self.cols))
    }

    fn pos(&self, place: usize) -> Pos {
        // No columns: the screen has one place.
        Pos {
            row: place.checked_div(self.cols).unwrap_or(0),
            col: place.checked_rem(self.cols).unwrap_or(0),
        }
    }

    fn range(&self, (start, end): (usize, usize)) -> TextRange {
        TextRange {
            start: self.pos(start),
            end: self.pos(end),
        }
    }

    /// Both ends as places in order. An end inside a wide character moves out, so the character is taken whole.
    fn ends(&self, range: TextRange) -> (usize, usize) {
        let (start, end) = (self.place(range.start), self.place(range.end));
        let first = self.lead(start);
        if end <= start {
            return (first, first);
        }
        (first, self.after_spacers(end))
    }

    /// The text of the columns `from..to` of a row; nothing for a row or offsets that do not hold them.
    fn cells(&self, row: usize, from: usize, to: usize) -> &str {
        let Some(row) = self.rows.get(row) else {
            return "";
        };
        match (row.offsets.get(from), row.offsets.get(to)) {
            (Some(&a), Some(&b)) => row.text.get(a..b).unwrap_or(""),
            _ => "",
        }
    }

    fn cell(&self, place: usize) -> &str {
        let Pos { row, col } = self.pos(place);
        self.cells(row, col, col.saturating_add(1))
    }

    /// The place is inside a wide character. A row's first cell always starts a character.
    fn is_spacer(&self, place: usize) -> bool {
        place < self.total() && self.pos(place).col > 0 && self.cell(place).is_empty()
    }

    /// The start of the character at `place`.
    fn lead(&self, mut place: usize) -> usize {
        while self.is_spacer(place) {
            place -= 1;
        }
        place
    }

    fn after_spacers(&self, mut place: usize) -> usize {
        while self.is_spacer(place) {
            place += 1;
        }
        place
    }

    fn is_blank(&self, place: usize) -> bool {
        self.cell(self.lead(place)).chars().all(char::is_whitespace)
    }

    fn is_wrapped(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(|r| r.wrapped)
    }

    /// A word starts here: text after a blank, or at the start of a row that does not continue the one above. The
    /// blanks at the top of the screen are a word of their own.
    fn is_word_start(&self, place: usize) -> bool {
        if place == 0 {
            return true;
        }
        if self.is_spacer(place) || self.is_blank(place) {
            return false;
        }
        let Pos { row, col } = self.pos(place);
        (col == 0 && !self.is_wrapped(row)) || self.is_blank(place - 1)
    }

    /// The start of the unit that holds `place`, a place before the end of the screen.
    fn unit_start(&self, mut place: usize, unit: Unit) -> usize {
        match unit {
            Unit::Character => self.lead(place),
            Unit::Word => {
                while !self.is_word_start(place) {
                    place -= 1;
                }
                place
            }
            Unit::Line => place - self.pos(place).col,
            Unit::Document => 0,
        }
    }

    /// The end of the unit that holds `place`, a place before the end of the screen: where the next one starts.
    fn unit_end(&self, place: usize, unit: Unit) -> usize {
        let total = self.total();
        match unit {
            Unit::Character => self.after_spacers(place + 1),
            Unit::Word => {
                let mut next = place + 1;
                while next < total && !self.is_word_start(next) {
                    next += 1;
                }
                next
            }
            Unit::Line => (place - self.pos(place).col).saturating_add(self.cols),
            Unit::Document => total,
        }
    }

    /// Goes `count` unit starts on or back and says how many it went. The end of the screen counts as a start only
    /// with `to_end`: a caret may stand there, a unit cannot.
    fn step(&self, mut place: usize, unit: Unit, count: i32, to_end: bool) -> (usize, i32) {
        let total = self.total();
        let mut moved = 0i32;
        while moved.unsigned_abs() < count.unsigned_abs() {
            let next = if count < 0 {
                if place == 0 {
                    break;
                }
                self.unit_start(place - 1, unit)
            } else {
                if place >= total {
                    break;
                }
                self.unit_end(place, unit)
            };
            if next >= total && !to_end {
                break;
            }
            place = next;
            moved += count.signum();
        }
        (place, moved)
    }

    /// The columns of each row between two places in order: (row, from, to).
    fn row_parts(&self, start: usize, end: usize) -> Vec<(usize, usize, usize)> {
        let cols = self.cols;
        if end <= start || cols == 0 {
            return Vec::new();
        }
        (start / cols..end.div_ceil(cols))
            .map(|row| {
                let first = row * cols;
                (row, start.saturating_sub(first), (end - first).min(cols))
            })
            .collect()
    }

    /// The parts that are read as text: without the blanks at a row's end, when the part reaches it. A row that goes
    /// on in the next one keeps them, because there they stand between two words.
    fn text_parts(&self, start: usize, end: usize) -> Vec<(usize, usize, usize)> {
        let mut parts = self.row_parts(start, end);
        for (row, from, to) in &mut parts {
            if *to < self.cols || self.is_wrapped(*row + 1) {
                continue;
            }
            while *to > *from && self.cells(*row, *to - 1, *to) == " " {
                *to -= 1;
            }
        }
        parts
    }
}

/// The range of the whole screen.
pub fn document(screen: &Screen) -> TextRange {
    screen.range((0, screen.total()))
}

/// One range for each row of the screen.
pub fn visible_rows(screen: &Screen) -> Vec<TextRange> {
    screen
        .row_parts(0, screen.total())
        .into_iter()
        .map(|(row, _, _)| TextRange {
            start: Pos { row, col: 0 },
            end: Pos {
                row: row + 1,
                col: 0,
            },
        })
        .collect()
}

/// The cursor's cell as an empty range.
pub fn caret(screen: &Screen, cell: Pos) -> TextRange {
    let place = screen.lead(screen.place(cell));
    screen.range((place, place))
}

/// What is selected on the screen: one range, or one for each row of a block. Nothing selected gives none.
pub fn selection_ranges(screen: &Screen) -> Vec<TextRange> {
    let places = |s: &Span| {
        let at = |col| screen.place(Pos { row: s.row, col });
        (at(s.col), at(s.col.saturating_add(s.width)))
    };
    let mut pieces: Vec<(usize, usize)> = screen.selection.iter().map(places).collect();
    if !screen.block {
        let whole = pieces.first().zip(pieces.last()).map(|(a, b)| (a.0, b.1));
        pieces = whole.into_iter().collect();
    }
    pieces.retain(|(start, end)| end > start);
    pieces
        .into_iter()
        .map(|piece| screen.range(screen.ends(screen.range(piece))))
        .collect()
}

/// The range's text, at most `max` UTF-16 units of it (a negative `max` is no limit). Rows are joined with CR LF, or
/// with nothing where the lower one continues the upper one.
pub fn text(screen: &Screen, range: TextRange, max: i32) -> String {
    let (start, end) = screen.ends(range);
    let mut out = String::new();
    for (i, (row, from, to)) in screen.text_parts(start, end).into_iter().enumerate() {
        if i > 0 && !screen.is_wrapped(row) {
            out.push_str("\r\n");
        }
        out.push_str(screen.cells(row, from, to));
    }
    let Ok(mut left) = usize::try_from(max) else {
        return out;
    };
    let cut = out.char_indices().find_map(|(at, ch)| {
        let units = ch.len_utf16();
        if units > left {
            return Some(at);
        }
        left -= units;
        None
    });
    if let Some(at) = cut {
        out.truncate(at);
    }
    out
}

/// The unit that holds the range's start. At the end of the screen that is the last unit.
pub fn expand(screen: &Screen, range: TextRange, unit: Unit) -> TextRange {
    let total = screen.total();
    if total == 0 {
        return TextRange::default();
    }
    let at = screen.ends(range).0.min(total - 1);
    screen.range((screen.unit_start(at, unit), screen.unit_end(at, unit)))
}

/// Moves the range by `count` units, back when it is negative, and says how many it moved. A range with text becomes
/// the unit it lands on; an empty one stays empty and may reach the end of the screen.
pub fn move_by(screen: &Screen, range: TextRange, unit: Unit, count: i32) -> (TextRange, i32) {
    let (start, end) = screen.ends(range);
    if start == end {
        let (place, moved) = screen.step(start, unit, count, true);
        return (screen.range((place, place)), moved);
    }
    let first = screen.unit_start(start, unit);
    let (place, moved) = screen.step(first, unit, count, false);
    if moved == 0 {
        return (range, 0);
    }
    (screen.range((place, screen.unit_end(place, unit))), moved)
}

/// Moves one end by `count` units and says how many it moved. The other end goes along when it would be passed.
pub fn move_endpoint(
    screen: &Screen,
    range: TextRange,
    end: Endpoint,
    unit: Unit,
    count: i32,
) -> (TextRange, i32) {
    let (a, b) = screen.ends(range);
    let from = match end {
        Endpoint::Start => a,
        Endpoint::End => b,
    };
    let (place, moved) = screen.step(from, unit, count, true);
    (with_end(screen, (a, b), end, place), moved)
}

/// Puts one end at `to`. The other end goes along when it would be passed.
pub fn move_endpoint_to(screen: &Screen, range: TextRange, end: Endpoint, to: Pos) -> TextRange {
    let place = screen.lead(screen.place(to));
    with_end(screen, screen.ends(range), end, place)
}

fn with_end(screen: &Screen, (a, b): (usize, usize), end: Endpoint, place: usize) -> TextRange {
    screen.range(match end {
        Endpoint::Start => (place, b.max(place)),
        Endpoint::End => (a.min(place), place),
    })
}

/// Below zero when the end of `a` is before the end of `b`, zero when they are the same place, else above zero.
pub fn compare_endpoints(
    screen: &Screen,
    a: TextRange,
    a_end: Endpoint,
    b: TextRange,
    b_end: Endpoint,
) -> i32 {
    let place = |range, end| {
        let (start, stop) = screen.ends(range);
        match end {
            Endpoint::Start => start,
            Endpoint::End => stop,
        }
    };
    place(a, a_end).cmp(&place(b, b_end)) as i32
}

/// The first place `needle` stands in the range, or the last one with `backward`. It is looked for in the text as
/// [`text`] gives it, so it may go over a soft wrap.
pub fn find(
    screen: &Screen,
    range: TextRange,
    needle: &str,
    backward: bool,
    ignore_case: bool,
) -> Option<TextRange> {
    // Letter by letter, so the text and the needle always fold the same way.
    let fold = |out: &mut String, s: &str| {
        if ignore_case {
            out.extend(s.chars().flat_map(char::to_lowercase));
        } else {
            out.push_str(s);
        }
    };
    let mut wanted = String::new();
    fold(&mut wanted, needle);
    if wanted.is_empty() {
        return None;
    }
    let (start, end) = screen.ends(range);
    let mut hay = String::new();
    // Where each cell (or line break) starts in `hay`, and the places before and after it.
    let mut marks: Vec<(usize, usize, usize)> = Vec::new();
    let mut last = start;
    for (i, (row, from, to)) in screen.text_parts(start, end).into_iter().enumerate() {
        let first = row * screen.cols;
        if i > 0 && !screen.is_wrapped(row) {
            marks.push((hay.len(), last, first));
            hay.push_str("\r\n");
        }
        for place in first + from..first + to {
            if !screen.is_spacer(place) {
                marks.push((hay.len(), place, screen.after_spacers(place + 1)));
                fold(&mut hay, screen.cell(place));
            }
        }
        last = first + to;
    }
    let at = if backward {
        hay.rfind(&wanted)
    } else {
        hay.find(&wanted)
    }?;
    let mark = |byte: usize| {
        let after = marks.partition_point(|m| m.0 <= byte);
        marks.get(after.checked_sub(1)?)
    };
    let found = (mark(at)?.1, mark(at + wanted.len() - 1)?.2);
    (found.1 > found.0).then(|| screen.range(found))
}

fn column_x(columns: &[i32], col: usize) -> i32 {
    columns.get(col).or(columns.last()).copied().unwrap_or(0)
}

fn row_y(top: i32, cell_h: i32, row: usize) -> i32 {
    let row = i32::try_from(row).unwrap_or(i32::MAX);
    top.saturating_add(row.saturating_mul(cell_h.max(1)))
}

/// One rectangle for each row of the range. An empty range gives a thin caret, so a magnifier has a place to follow.
/// `columns` holds the x of each column and of the grid's right edge, `top` the y of the first row.
pub fn rects(
    screen: &Screen,
    range: TextRange,
    columns: &[i32],
    top: i32,
    cell_h: i32,
) -> Vec<Rect> {
    let total = screen.total();
    if total == 0 {
        return Vec::new();
    }
    let h = cell_h.max(1);
    let (start, end) = screen.ends(range);
    if start == end {
        // The end of the screen is drawn at the end of its last row.
        let Pos { row, col } = if start >= total {
            Pos {
                row: last_row(screen),
                col: screen.cols,
            }
        } else {
            screen.pos(start)
        };
        return vec![Rect {
            x: column_x(columns, col),
            y: row_y(top, cell_h, row),
            w: CARET_W,
            h,
        }];
    }
    screen
        .row_parts(start, end)
        .into_iter()
        .map(|(row, from, to)| {
            let x = column_x(columns, from);
            Rect {
                x,
                y: row_y(top, cell_h, row),
                w: column_x(columns, to).saturating_sub(x).max(0),
                h,
            }
        })
        .collect()
}

fn last_row(screen: &Screen) -> usize {
    screen.rows.len().saturating_sub(1)
}

/// The cell nearest to a point of the client area; the arguments are those of [`rects`].
pub fn pos_at(screen: &Screen, columns: &[i32], top: i32, cell_h: i32, x: i32, y: i32) -> Pos {
    let down = (i64::from(y) - i64::from(top)).div_euclid(i64::from(cell_h.max(1)));
    let row = usize::try_from(down).unwrap_or(0).min(last_row(screen));
    let before = columns.iter().take(screen.cols).filter(|&&c| c <= x);
    let col = before.count().saturating_sub(1);
    screen.pos(screen.lead(screen.place(Pos { row, col })))
}

/// What to tell UI Automation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiaEvent {
    /// The terminal took the keyboard, or another terminal came to the front with it.
    FocusGained,
    /// The cursor's cell or the selection changed.
    SelectionChanged,
}

/// What an event is told for: a frame with the same key tells nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiaKey {
    /// The terminal (tab) in front.
    pub source: u64,
    /// The cursor's cell, `None` while it is out of view.
    pub caret: Option<Pos>,
    /// The generation of the selection.
    pub selection: u64,
}

/// Which event a frame makes. The terminal claims the focus while it holds the keyboard. Giving it up tells nothing:
/// what takes the focus tells its own.
#[derive(Debug, Default)]
pub struct UiaPlan {
    told: Option<UiaKey>,
}

impl UiaPlan {
    pub fn update(&mut self, claimed: bool, key: UiaKey) -> Option<UiaEvent> {
        let was = self.told;
        self.told = claimed.then_some(key);
        let now = self.told?;
        match was {
            Some(was) if was == now => None,
            Some(was) if was.source == now.source => Some(UiaEvent::SelectionChanged),
            _ => Some(UiaEvent::FocusGained),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row: a letter from U+1100 up is wide, U+0301 joins the letter before it, a leading `+` marks a soft wrap.
    fn row(cols: usize, line: &str) -> ScreenRow {
        let wrapped = line.starts_with('+');
        let mut cells: Vec<String> = Vec::new();
        for ch in line.trim_start_matches('+').chars() {
            if ch == '\u{301}' {
                cells.last_mut().expect("a letter").push(ch);
                continue;
            }
            cells.push(ch.to_string());
            if ch >= '\u{1100}' {
                cells.push(String::new());
            }
        }
        assert!(cells.len() <= cols, "{line:?} is too long");
        cells.resize(cols, " ".to_string());
        let mut out = ScreenRow {
            offsets: vec![0],
            wrapped,
            ..ScreenRow::default()
        };
        for cell in cells {
            out.text.push_str(&cell);
            out.offsets.push(out.text.len());
        }
        out
    }

    fn screen(cols: usize, lines: &[&str]) -> Screen {
        Screen {
            cols,
            rows: lines.iter().map(|line| row(cols, line)).collect(),
            ..Screen::default()
        }
    }

    fn at(row: usize, col: usize) -> Pos {
        Pos { row, col }
    }

    fn range(start: (usize, usize), end: (usize, usize)) -> TextRange {
        TextRange {
            start: at(start.0, start.1),
            end: at(end.0, end.1),
        }
    }

    fn all(s: &Screen, r: TextRange) -> String {
        text(s, r, -1)
    }

    /// Two words, an empty row and a word: 6 columns, 3 rows.
    fn sample() -> Screen {
        screen(6, &["ab cd", "", "ef"])
    }

    #[test]
    fn the_document_is_the_visible_screen_joined_by_line_breaks() {
        let s = sample();
        assert_eq!(document(&s), range((0, 0), (3, 0)));
        assert_eq!(all(&s, document(&s)), "ab cd\r\n\r\nef");
        let rows = visible_rows(&s);
        assert_eq!(
            rows,
            [
                range((0, 0), (1, 0)),
                range((1, 0), (2, 0)),
                range((2, 0), (3, 0))
            ]
        );
        let texts: Vec<String> = rows.iter().map(|&r| all(&s, r)).collect();
        assert_eq!(texts, ["ab cd", "", "ef"], "a row has no break of its own");
    }

    #[test]
    fn a_wrapped_row_joins_without_a_break() {
        let s = screen(4, &["abcd", "+ef"]);
        assert_eq!(all(&s, document(&s)), "abcdef");
        let s = screen(4, &["abc ", "+de"]);
        assert_eq!(
            all(&s, document(&s)),
            "abc de",
            "the space at the wrap stays"
        );
    }

    #[test]
    fn a_wide_character_is_one_character_over_two_cells() {
        let s = screen(6, &["a漢b"]);
        let wide = range((0, 1), (0, 3));
        assert_eq!(caret(&s, at(0, 2)), TextRange::empty(at(0, 1)));
        assert_eq!(
            expand(&s, TextRange::empty(at(0, 2)), Unit::Character),
            wide
        );
        assert_eq!(all(&s, wide), "漢");
        assert_eq!(
            move_by(&s, wide, Unit::Character, 1),
            (range((0, 3), (0, 4)), 1)
        );
        assert_eq!(
            move_by(&s, range((0, 3), (0, 4)), Unit::Character, -1),
            (wide, -1)
        );
        assert_eq!(all(&s, range((0, 2), (0, 3))), "漢", "cut at its start");
        assert_eq!(all(&s, range((0, 0), (0, 2))), "a漢", "cut at its end");
    }

    #[test]
    fn a_combining_mark_stays_with_its_letter() {
        let s = screen(4, &["e\u{301}x"]);
        let first = expand(&s, TextRange::empty(at(0, 0)), Unit::Character);
        assert_eq!(first, range((0, 0), (0, 1)));
        assert_eq!(all(&s, first), "e\u{301}");
    }

    #[test]
    fn a_typed_space_is_read_inside_a_row_and_trimmed_at_its_end() {
        let s = screen(6, &["a b"]);
        assert_eq!(all(&s, range((0, 0), (0, 2))), "a ");
        assert_eq!(all(&s, range((0, 3), (0, 5))), "  ");
        assert_eq!(all(&s, range((0, 0), (0, 6))), "a b");
        assert_eq!(all(&s, range((0, 0), (1, 0))), "a b");
    }

    #[test]
    fn character_word_and_line_units_move_and_expand() {
        let s = sample();
        let ab = expand(&s, TextRange::empty(at(0, 1)), Unit::Word);
        assert_eq!(ab, range((0, 0), (0, 3)));
        assert_eq!(all(&s, ab), "ab ");
        let cd = range((0, 3), (2, 0));
        assert_eq!(move_by(&s, ab, Unit::Word, 1), (cd, 1));
        let ef = range((2, 0), (3, 0));
        assert_eq!(move_by(&s, cd, Unit::Word, 1), (ef, 1));
        assert_eq!(move_by(&s, ef, Unit::Word, -2), (ab, -2));
        let line = expand(&s, TextRange::empty(at(0, 4)), Unit::Line);
        assert_eq!(line, range((0, 0), (1, 0)));
        assert_eq!(move_by(&s, line, Unit::Line, 2), (ef, 2));
        // From inside a unit, one step back is its own start.
        assert_eq!(
            move_by(&s, TextRange::empty(at(0, 4)), Unit::Word, -1),
            (TextRange::empty(at(0, 3)), -1)
        );
        assert_eq!(
            move_endpoint(
                &s,
                TextRange::empty(at(0, 0)),
                Endpoint::End,
                Unit::Character,
                2
            ),
            (range((0, 0), (0, 2)), 2)
        );
    }

    #[test]
    fn a_word_goes_on_over_a_soft_wrap_only() {
        let from = TextRange::empty(at(1, 0));
        let wrapped = screen(4, &["abcd", "+ef"]);
        assert_eq!(expand(&wrapped, from, Unit::Word), range((0, 0), (2, 0)));
        let hard = screen(4, &["abcd", "ef"]);
        assert_eq!(expand(&hard, from, Unit::Word), range((1, 0), (2, 0)));
    }

    #[test]
    fn units_cover_the_screen_without_a_gap() {
        let s = screen(5, &[" a漢 ", "+bc d", "", "e"]);
        for unit in [Unit::Character, Unit::Word, Unit::Line, Unit::Document] {
            let mut now = expand(&s, TextRange::default(), unit);
            assert_eq!(now.start, at(0, 0), "{unit:?}");
            loop {
                let (next, moved) = move_by(&s, now, unit, 1);
                if moved == 0 {
                    break;
                }
                assert_eq!(next.start, now.end, "{unit:?}");
                now = next;
            }
            assert_eq!(now.end, at(4, 0), "{unit:?}");
        }
    }

    #[test]
    fn a_larger_unit_is_the_document() {
        let units: Vec<Option<Unit>> = (-1..=7).map(Unit::from_uia).collect();
        assert_eq!(
            units,
            [
                None,
                Some(Unit::Character),
                Some(Unit::Word),
                Some(Unit::Word),
                Some(Unit::Line),
                Some(Unit::Document),
                Some(Unit::Document),
                Some(Unit::Document),
                None
            ]
        );
        let s = sample();
        let doc = document(&s);
        assert_eq!(expand(&s, range((1, 1), (1, 2)), Unit::Document), doc);
        assert_eq!(move_by(&s, doc, Unit::Document, 1), (doc, 0));
        let end = TextRange::empty(at(3, 0));
        assert_eq!(
            move_by(&s, TextRange::empty(at(1, 1)), Unit::Document, 5),
            (end, 1)
        );
    }

    #[test]
    fn moving_past_an_end_stops_and_counts_what_moved() {
        let s = sample();
        let (first, last) = (range((0, 0), (1, 0)), range((2, 0), (3, 0)));
        assert_eq!(move_by(&s, first, Unit::Line, 99), (last, 2));
        assert_eq!(move_by(&s, last, Unit::Line, i32::MIN), (first, -2));
        assert_eq!(move_by(&s, first, Unit::Line, -1), (first, 0));
        assert_eq!(move_by(&s, first, Unit::Line, 0), (first, 0));
        // A caret may stand at the very end; expanding there gives the last unit.
        let end = TextRange::empty(at(3, 0));
        assert_eq!(
            move_by(&s, TextRange::empty(at(2, 4)), Unit::Character, i32::MAX),
            (end, 2)
        );
        assert_eq!(expand(&s, end, Unit::Line), last);
    }

    #[test]
    fn moving_one_end_past_the_other_moves_both() {
        let s = sample();
        let r = range((0, 1), (0, 3));
        assert_eq!(
            move_endpoint(&s, r, Endpoint::Start, Unit::Character, 4),
            (TextRange::empty(at(0, 5)), 4)
        );
        assert_eq!(
            move_endpoint(&s, r, Endpoint::End, Unit::Character, -3),
            (TextRange::empty(at(0, 0)), -3)
        );
        assert_eq!(
            move_endpoint_to(&s, r, Endpoint::Start, at(1, 0)),
            TextRange::empty(at(1, 0))
        );
        assert_eq!(
            move_endpoint_to(&s, r, Endpoint::End, at(1, 0)),
            range((0, 1), (1, 0))
        );
    }

    #[test]
    fn ends_are_compared_by_place() {
        let s = sample();
        let (a, b) = (range((0, 0), (0, 6)), range((1, 0), (2, 0)));
        let cmp = |x, y| compare_endpoints(&s, a, x, b, y);
        assert_eq!(cmp(Endpoint::End, Endpoint::Start), 0, "one place");
        assert!(cmp(Endpoint::Start, Endpoint::Start) < 0);
        assert!(compare_endpoints(&s, b, Endpoint::End, a, Endpoint::End) > 0);
    }

    #[test]
    fn a_text_limit_never_splits_a_surrogate_pair() {
        let s = screen(4, &["a\u{1F600}b"]);
        let doc = document(&s);
        let limited: Vec<String> = (0..=4).map(|max| text(&s, doc, max)).collect();
        assert_eq!(
            limited,
            ["", "a", "a", "a\u{1F600}", "a\u{1F600}b"],
            "the character is two units"
        );
        assert_eq!(all(&s, doc), "a\u{1F600}b");
    }

    #[test]
    fn find_goes_both_ways_and_can_ignore_case() {
        let s = screen(8, &["Foo bar", "foo"]);
        let doc = document(&s);
        let (upper, lower) = (range((0, 0), (0, 3)), range((1, 0), (1, 3)));
        assert_eq!(find(&s, doc, "foo", false, false), Some(lower));
        assert_eq!(find(&s, doc, "Foo", true, false), Some(upper));
        assert_eq!(find(&s, doc, "FOO", false, true), Some(upper));
        assert_eq!(find(&s, doc, "FOO", true, true), Some(lower));
        assert_eq!(find(&s, doc, "zip", false, true), None);
        assert_eq!(find(&s, doc, "", false, true), None);
        assert_eq!(
            find(&s, range((0, 1), (1, 0)), "foo", false, true),
            None,
            "only inside the range"
        );
        let over = find(&s, doc, "bar\r\nfoo", false, false).expect("over a break");
        assert_eq!(over, range((0, 4), (1, 3)));
        assert_eq!(all(&s, over), "bar\r\nfoo");
    }

    #[test]
    fn a_found_range_keeps_its_cells() {
        let s = screen(6, &["a漢b"]);
        assert_eq!(
            find(&s, document(&s), "漢b", false, false),
            Some(range((0, 1), (0, 4)))
        );
        let s = screen(4, &["abcd", "+ef"]);
        assert_eq!(
            find(&s, document(&s), "de", false, false),
            Some(range((0, 3), (1, 1))),
            "over a soft wrap"
        );
        // The small form of this letter is longer than the letter.
        let s = screen(4, &["\u{130}xy"]);
        assert_eq!(
            find(&s, document(&s), "XY", false, true),
            Some(range((0, 1), (0, 3)))
        );
    }

    #[test]
    fn a_range_survives_a_smaller_screen() {
        let s = screen(3, &["abc", "de"]);
        assert_eq!(all(&s, range((0, 3), (2, 2))), "de");
        let gone = range((5, 5), (9, 9));
        assert_eq!(all(&s, gone), "");
        assert_eq!(expand(&s, gone, Unit::Line), range((1, 0), (2, 0)));
        assert_eq!(caret(&s, at(9, 9)), TextRange::empty(at(2, 0)));
    }

    #[test]
    fn a_block_selection_is_one_range_per_row() {
        let mut s = screen(6, &["abcdef", "ghijkl"]);
        assert!(selection_ranges(&s).is_empty(), "nothing selected");
        let span = |row, col, width| Span { row, col, width };
        s.selection = vec![span(0, 1, 2), span(1, 1, 2)];
        s.block = true;
        let ranges = selection_ranges(&s);
        assert_eq!(ranges, [range((0, 1), (0, 3)), range((1, 1), (1, 3))]);
        assert_eq!(all(&s, ranges[0]), "bc");
        s.selection = vec![span(0, 4, 2), span(1, 0, 2)];
        s.block = false;
        let ranges = selection_ranges(&s);
        assert_eq!(ranges, [range((0, 4), (1, 2))], "text runs on");
        assert_eq!(all(&s, ranges[0]), "ef\r\ngh");
        s.selection = vec![span(7, 0, 2)];
        assert!(selection_ranges(&s).is_empty(), "below the screen");
    }

    /// Column places with a fractional cell width: not a multiple of one number.
    const COLUMNS: [i32; 7] = [4, 12, 21, 29, 38, 46, 55];

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn rectangles_follow_the_column_places() {
        let s = screen(6, &["abcdef", "ghijkl"]);
        assert_eq!(
            rects(&s, range((0, 4), (1, 2)), &COLUMNS, 10, 18),
            [rect(38, 10, 17, 18), rect(4, 28, 17, 18)]
        );
    }

    #[test]
    fn an_empty_range_is_a_thin_caret() {
        let s = screen(6, &["abcdef", "ghijkl"]);
        assert_eq!(
            rects(&s, TextRange::empty(at(0, 2)), &COLUMNS, 10, 18),
            [rect(21, 10, CARET_W, 18)]
        );
        assert_eq!(
            rects(&s, TextRange::empty(at(2, 0)), &COLUMNS, 10, 18),
            [rect(55, 28, CARET_W, 18)],
            "the end of the screen is the end of its last row"
        );
    }

    #[test]
    fn a_point_gives_the_nearest_cell() {
        let s = screen(6, &["a漢b", "ghijkl"]);
        let get = |x, y| pos_at(&s, &COLUMNS, 10, 18, x, y);
        assert_eq!(get(4, 10), at(0, 0));
        assert_eq!(get(28, 27), at(0, 1), "the second half of a wide one");
        assert_eq!(get(29, 28), at(1, 3));
        assert_eq!(get(-100, -100), at(0, 0));
        assert_eq!(get(9999, 9999), at(1, 5));
        assert_eq!(get(i32::MIN, i32::MAX), at(1, 0));
    }

    const KEY: UiaKey = UiaKey {
        source: 1,
        caret: Some(Pos { row: 2, col: 5 }),
        selection: 0,
    };

    #[test]
    fn the_plan_tells_a_focus_once_and_a_move_once() {
        let mut p = UiaPlan::default();
        assert_eq!(p.update(true, KEY), Some(UiaEvent::FocusGained));
        assert_eq!(p.update(true, KEY), None);
        let moved = UiaKey {
            caret: Some(at(2, 6)),
            ..KEY
        };
        assert_eq!(p.update(true, moved), Some(UiaEvent::SelectionChanged));
        assert_eq!(p.update(true, moved), None);
    }

    #[test]
    fn another_tab_tells_the_focus_again() {
        let mut p = UiaPlan::default();
        p.update(true, KEY);
        let other = UiaKey { source: 2, ..KEY };
        assert_eq!(p.update(true, other), Some(UiaEvent::FocusGained));
        assert_eq!(p.update(true, other), None);
    }

    #[test]
    fn a_selection_change_is_told() {
        let mut p = UiaPlan::default();
        p.update(true, KEY);
        let selected = UiaKey {
            selection: 1,
            ..KEY
        };
        assert_eq!(p.update(true, selected), Some(UiaEvent::SelectionChanged));
    }

    #[test]
    fn nothing_is_told_without_the_keyboard() {
        let mut p = UiaPlan::default();
        assert_eq!(p.update(false, KEY), None);
        p.update(true, KEY);
        assert_eq!(p.update(false, KEY), None, "giving it up");
        let moved = UiaKey { caret: None, ..KEY };
        assert_eq!(p.update(false, moved), None);
        assert_eq!(p.update(true, moved), Some(UiaEvent::FocusGained));
    }

    #[test]
    fn an_empty_screen_never_panics() {
        // No rows, no columns, and rows whose offsets do not fit their text.
        let bad = |offsets: &[usize]| ScreenRow {
            text: "é漢".to_string(),
            offsets: offsets.to_vec(),
            wrapped: true,
        };
        let screens = [
            Screen::default(),
            Screen {
                cols: usize::MAX,
                ..Screen::default()
            },
            Screen {
                rows: vec![row(0, ""), row(0, "")],
                ..Screen::default()
            },
            Screen {
                cols: 3,
                rows: vec![bad(&[]), bad(&[0, 1, 99, 2]), bad(&[5, 2, 0])],
                selection: vec![Span {
                    row: 1,
                    col: usize::MAX,
                    width: usize::MAX,
                }],
                block: false,
            },
        ];
        let widths: [&[i32]; 3] = [&[], &[3], &COLUMNS];
        let places = [0, 1, 2, 3, usize::MAX];
        let mut spots = Vec::new();
        for row in places {
            spots.extend(places.map(|col| at(row, col)));
        }
        let units = [Unit::Character, Unit::Word, Unit::Line, Unit::Document];
        for s in &screens {
            document(s);
            visible_rows(s);
            selection_ranges(s);
            for &start in &spots {
                caret(s, start);
                for &end in &spots {
                    let r = TextRange { start, end };
                    text(s, r, 1);
                    find(s, r, "漢", true, true);
                    compare_endpoints(s, r, Endpoint::Start, r, Endpoint::End);
                    move_endpoint_to(s, r, Endpoint::End, start);
                    for columns in widths {
                        rects(s, r, columns, i32::MAX, i32::MAX);
                        pos_at(s, columns, i32::MIN, i32::MIN, i32::MAX, i32::MAX);
                    }
                    for unit in units {
                        expand(s, r, unit);
                        for count in [i32::MIN, -1, 0, 1, i32::MAX] {
                            move_by(s, r, unit, count);
                            move_endpoint(s, r, Endpoint::Start, unit, count);
                        }
                    }
                }
            }
        }
        assert_eq!(all(&screens[0], document(&screens[0])), "");
        assert!(rects(&screens[0], TextRange::default(), &COLUMNS, 0, 18).is_empty());
    }
}
