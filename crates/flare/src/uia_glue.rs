//! Gives the terminal in front to its UI Automation element (`flare_win::uia_terminal`, issue #70, part 2). Windows
//! only; the counterpart of `ax_terminal_sync` in window.rs.
//!
//! [`place`] runs after each drawn grid, with the cell the IME and the system caret are given (rule 1206). [`keys`]
//! runs at every frame, because a menu or a field takes the keyboard without a new grid. A frame that changes nothing
//! ends at a compare here. The text itself is read by [`TermScreen`], only when a tool asks, on the tool's thread.
//!
//! There is one element for a tab's two terminals: it is the one with the keyboard. [`place`] is called for that one
//! alone, the tab's own or the second shell in its drawer.

use std::cell::RefCell;
use std::sync::{Arc, Weak};

use flare_render::grid::{CellFlags, MAX_MARKS};
use flare_render::metrics::{CellMetrics, cell_origin};
use flare_term::caret_hold::CaretPos;
use flare_term::handle::TermHandle;
use flare_term::screen_reader::{ScreenRead, ScreenReader};
use flare_win::uia_terminal::{self, UiaFrame};
use flare_win::uia_text::{Pos, Rect, Screen, ScreenRow, ScreenSource, Span};

use crate::AppWindow;
use crate::host::GridHost;
use crate::shell_drawer::Typing;
use crate::window::{FrontCell, hwnd_of, terminal_has_keys, typing_now};

/// One terminal's screen, for a tool on any thread. It keeps no closed tab alive.
struct TermScreen(ScreenReader);

impl ScreenSource for TermScreen {
    fn read(&self) -> Option<Screen> {
        self.0.read().map(to_screen)
    }
}

fn source_of(handle: &TermHandle) -> Arc<dyn ScreenSource> {
    Arc::new(TermScreen(handle.screen_reader()))
}

/// The grid's copy as text. The second cell of a wide character holds nothing; every other cell holds a character, and
/// one that draws nothing (an unwritten cell, a tab) is a space. A tool's thread runs this, so it must not panic.
fn to_screen(read: ScreenRead) -> Screen {
    let grid = &read.grid;
    let cols = grid.cols();
    let row = |r: usize| {
        let mut row = ScreenRow {
            text: String::with_capacity(cols),
            offsets: Vec::with_capacity(cols + 1),
            wrapped: read.wrapped.get(r).copied().unwrap_or(false),
        };
        for c in 0..cols {
            row.offsets.push(row.text.len());
            let cell = grid.cell(c, r);
            if cell.flags.contains(CellFlags::WIDE_SPACER) {
                continue;
            }
            let ch = if cell.ch.is_control() { ' ' } else { cell.ch };
            row.text.push(ch);
            if let Some(marks) = &cell.combining {
                row.text.extend(marks.iter().take(MAX_MARKS));
            }
        }
        row.offsets.push(row.text.len());
        row
    };
    Screen {
        cols,
        rows: (0..grid.rows()).map(row).collect(),
        selection: read
            .sel_spans
            .iter()
            .map(|s| Span {
                row: s.row,
                col: s.col,
                width: s.width,
            })
            .collect(),
        block: read.sel_block,
    }
}

/// The caret's cell in the view, which shows `offset` rows of history; `None` once it is scrolled out.
fn caret_cell(held: CaretPos, offset: usize, (cols, rows): (usize, usize)) -> Option<Pos> {
    let line = usize::try_from(held.line.max(0)).ok()?;
    let row = line.checked_add(offset).filter(|row| *row < rows)?;
    let col = usize::try_from(held.x.max(0)).ok()?;
    Some(Pos {
        row,
        col: col.min(cols.saturating_sub(1)),
    })
}

/// What the element is told: the cells in the window's client area, physical pixels. The columns are the renderer's
/// own places, since `cell_w` times the column drifts away from them when the advance is not whole.
fn frame(
    source: u64,
    keys: bool,
    caret: Option<Pos>,
    selection: u64,
    (cols, rows): (usize, usize),
    m: &CellMetrics,
    origin: (i32, i32),
) -> UiaFrame {
    let columns: Vec<i32> = (0..=cols)
        .map(|col| origin.0 + cell_origin(col, 0, m).0)
        .collect();
    let (left, top) = cell_origin(0, 0, m);
    let (right, bottom) = cell_origin(cols, rows, m);
    UiaFrame {
        source,
        keys,
        caret,
        selection,
        grid: Rect {
            x: origin.0 + left,
            y: origin.1 + top,
            w: right - left,
            h: bottom - top,
        },
        cell_h: m.cell_h as i32,
        columns,
    }
}

/// The terminal the element shows, and what it was told last.
struct Shown {
    handle: Weak<TermHandle>,
    frame: UiaFrame,
    /// The window that was told; `None` while there is none to tell.
    hwnd: Option<isize>,
}

/// The UI thread's memory between frames.
#[derive(Default)]
struct Glue {
    shown: Option<Shown>,
    /// The terminal numbered last. Held weakly, so its address is not given to another one meanwhile.
    numbered: Weak<TermHandle>,
    number: u64,
}

fn is(weak: &Weak<TermHandle>, handle: &Arc<TermHandle>) -> bool {
    std::ptr::eq(weak.as_ptr(), Arc::as_ptr(handle))
}

impl Glue {
    /// A number for the terminal, new each time another one comes to the front: the element reads a new source then.
    fn source(&mut self, handle: &Arc<TermHandle>) -> u64 {
        if !is(&self.numbered, handle) {
            self.numbered = Arc::downgrade(handle);
            self.number += 1;
        }
        self.number
    }

    fn place(&mut self, handle: &Arc<TermHandle>, frame: UiaFrame, hwnd: Option<isize>) {
        if self
            .shown
            .as_ref()
            .is_some_and(|s| s.hwnd == hwnd && s.frame == frame)
        {
            return;
        }
        self.leave(hwnd);
        if let Some(hwnd) = hwnd {
            uia_terminal::update(hwnd, frame.clone(), || source_of(handle));
        }
        self.shown = Some(Shown {
            handle: Arc::downgrade(handle),
            frame,
            hwnd,
        });
    }

    /// Who holds the keyboard now. A terminal whose grid is not drawn yet has no frame, so the element waits for it.
    fn keys(&mut self, handle: Option<&Arc<TermHandle>>, hwnd: Option<isize>, keys: bool) {
        let shown = self.shown.as_ref();
        let Some((handle, shown)) = handle.zip(shown).filter(|(h, s)| is(&s.handle, h)) else {
            self.clear();
            return;
        };
        if shown.hwnd != hwnd || shown.frame.keys != keys {
            let frame = UiaFrame {
                keys,
                ..shown.frame.clone()
            };
            self.place(handle, frame, hwnd);
        }
    }

    /// The second shell the element shows; None while it shows the tab's own terminal, `front`, or nothing. The first
    /// drawn grid of the drawer brings it in (`place`), so nothing else has to tell which one it is.
    fn second(&self, front: Option<&Arc<TermHandle>>) -> Option<Arc<TermHandle>> {
        let shown = self.shown.as_ref()?.handle.upgrade()?;
        front
            .is_none_or(|front| !Arc::ptr_eq(front, &shown))
            .then_some(shown)
    }

    /// Takes the element from the window it was in, when that is not `hwnd`.
    fn leave(&self, hwnd: Option<isize>) {
        let old = self.shown.as_ref().and_then(|s| s.hwnd);
        if let Some(old) = old.filter(|old| Some(*old) != hwnd) {
            uia_terminal::clear(old);
        }
    }

    fn clear(&mut self) {
        self.leave(None);
        self.shown = None;
    }

    fn lose_keys(&mut self) {
        if let Some(shown) = &mut self.shown {
            shown.frame.keys = false;
            if let Some(hwnd) = shown.hwnd {
                uia_terminal::lose_keys(hwnd);
            }
        }
    }
}

thread_local! {
    static GLUE: RefCell<Glue> = RefCell::default();
}

/// The window has the keyboard, and nothing inside it took it from the terminal.
fn holds_keys(app: &AppWindow, hwnd: Option<isize>) -> bool {
    hwnd.is_some_and(flare_win::system_caret::has_focus) && terminal_has_keys(app)
}

/// After a drawn grid: `held` is the cell the IME was given, `offset` the rows the view is scrolled back, `selection`
/// the selection's generation and `origin` the grid's place in the window. Never with the emulator's lock held.
pub fn place(
    app: &AppWindow,
    handle: &Arc<TermHandle>,
    held: CaretPos,
    (offset, selection): (usize, u64),
    host: &GridHost,
    origin: (i32, i32),
) {
    let hwnd = hwnd_of(app);
    let keys = holds_keys(app, hwnd);
    let dims = host.dims();
    let caret = caret_cell(held, offset, dims);
    GLUE.with_borrow_mut(|g| {
        let source = g.source(handle);
        let frame = frame(
            source,
            keys,
            caret,
            selection,
            dims,
            &host.metrics(),
            origin,
        );
        g.place(handle, frame, hwnd);
    });
}

/// At every frame: tells who has the keyboard, and takes the element away with no terminal in front, or with a second
/// shell that has the keyboard out of sight. While the second shell has the keyboard the tab's own terminal, `front`, is
/// not the element's any more.
pub fn keys(app: &AppWindow, front: &FrontCell) {
    let hwnd = hwnd_of(app);
    let keys = holds_keys(app, hwnd);
    let front = front.borrow();
    let typing = typing_now(app);
    GLUE.with_borrow_mut(|g| {
        let second = g.second(front.as_ref());
        let handle = match typing {
            Typing::Main => front.as_ref(),
            Typing::Second => second.as_ref(),
            Typing::Nobody => None,
        };
        g.keys(handle, hwnd, keys);
    });
}

/// No terminal is in front.
pub fn clear() {
    GLUE.with_borrow_mut(Glue::clear);
}

/// The window lost the focus: the terminal gives the keyboard up before the next frame. A gained focus waits for that
/// frame, so it is told after the window's own focus event.
pub fn lose_keys() {
    GLUE.with_borrow_mut(Glue::lose_keys);
}

/// The terminal the element shows, by name.
#[cfg(test)]
pub fn shown_id() -> Option<String> {
    GLUE.with_borrow(|g| {
        let shown = g.shown.as_ref()?.handle.upgrade()?;
        Some(shown.id().to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_term::fake::{FakeShells, FakeSpawner};
    use flare_term::session::{SessionManager, SessionOptions};
    use flare_win::uia_text::{document, text};

    /// No window has this handle. The element only keeps it as a key.
    const HWND: Option<isize> = Some(0x7FFF_0001);

    const M: CellMetrics = CellMetrics {
        cell_w: 9,
        cell_h: 18,
        baseline: 14,
        underline_y: 16,
        underline_h: 1,
        padding: 4,
        advance: 8.4,
    };

    /// A terminal with no program, its emulator fed by hand.
    fn term(cols: usize, rows: usize, bytes: &str) -> Arc<TermHandle> {
        let mgr = SessionManager::new(
            FakeSpawner::new(),
            FakeShells::new(),
            SessionOptions::default(),
        );
        let h = TermHandle::new("a", mgr, cols, rows);
        h.with_emu(|e| {
            e.feed(bytes.as_bytes());
        });
        h
    }

    fn screen(h: &TermHandle) -> Screen {
        source_of(h).read().expect("the terminal is open")
    }

    fn at(line: i64, x: i64) -> CaretPos {
        CaretPos { line, x }
    }

    fn frame_of(source: u64, keys: bool) -> UiaFrame {
        let caret = Some(Pos { row: 1, col: 2 });
        frame(source, keys, caret, 7, (80, 24), &M, (100, 50))
    }

    fn told(g: &Glue) -> Option<(u64, bool)> {
        g.shown.as_ref().map(|s| (s.frame.source, s.frame.keys))
    }

    #[test]
    fn wide_and_combining_cells_keep_their_columns() {
        let s = screen(&term(8, 2, "a中e\u{301}x"));
        let row = &s.rows[0];
        assert_eq!(row.text, "a中e\u{301}x   ");
        // a, the two cells of the wide one, e with its mark, x, three blanks and the end.
        assert_eq!(row.offsets, [0, 1, 4, 4, 7, 8, 9, 10, 11]);
        assert!(s.rows.iter().all(|r| r.offsets.len() == s.cols + 1));
    }

    #[test]
    fn a_tab_character_is_read_as_blanks() {
        let s = screen(&term(12, 1, "a\tb"));
        assert_eq!(s.rows[0].text, "a       b   ");
    }

    #[test]
    fn a_soft_wrap_and_the_selection_come_along() {
        let h = term(4, 2, "abcdef");
        h.with_emu(|e| e.sel_all());
        let s = screen(&h);
        assert!(!s.rows[0].wrapped && s.rows[1].wrapped);
        assert_eq!(s.selection.first().map(|s| (s.row, s.col)), Some((0, 0)));
        assert!(!s.block);
        assert_eq!(text(&s, document(&s), -1), "abcdef");
    }

    #[test]
    fn concealed_text_never_reaches_the_screen_text() {
        let s = screen(&term(
            24,
            2,
            "key \x1b[8mhunter2 中e\u{301}\x1b[0m end\r\n\x1b[8mpin",
        ));
        let all = text(&s, document(&s), -1);
        assert!(all.starts_with("key ") && all.contains(" end"), "{all:?}");
        for hidden in ["hunter2", "中", "\u{301}", "pin"] {
            assert!(!all.contains(hidden), "{hidden:?} in {all:?}");
        }
    }

    #[test]
    fn a_closed_terminal_reads_nothing() {
        let h = term(8, 2, "a");
        let source = source_of(&h);
        assert!(source.read().is_some());
        drop(h);
        assert!(source.read().is_none());
    }

    #[test]
    fn the_columns_follow_fractional_cells() {
        let f = frame_of(1, true);
        assert_eq!(f.columns.len(), 81);
        for (col, x) in f.columns.iter().enumerate() {
            assert_eq!(*x, 100 + cell_origin(col, 0, &M).0, "column {col}");
        }
        assert_ne!(
            f.columns[80],
            100 + 4 + 80 * M.cell_w as i32,
            "cell_w times the column is not where the renderer draws"
        );
        assert_eq!((f.grid.x, f.grid.y), (104, 54), "inside the padding");
        assert_eq!(f.grid.x + f.grid.w, f.columns[80], "the right edge");
        assert_eq!((f.grid.h, f.cell_h), (24 * 18, 18));
    }

    #[test]
    fn a_caret_scrolled_out_of_view_is_none() {
        let dims = (80, 24);
        assert_eq!(
            caret_cell(at(20, 5), 0, dims),
            Some(Pos { row: 20, col: 5 })
        );
        assert_eq!(
            caret_cell(at(20, 5), 3, dims),
            Some(Pos { row: 23, col: 5 }),
            "it goes down with the view"
        );
        assert_eq!(caret_cell(at(20, 5), 4, dims), None);
        assert_eq!(caret_cell(at(20, 5), usize::MAX, dims), None);
        assert_eq!(
            caret_cell(at(-1, 90), 0, dims),
            Some(Pos { row: 0, col: 79 }),
            "always a cell of the grid"
        );
        assert_eq!(caret_cell(at(0, 0), 0, (0, 0)), None);
    }

    #[test]
    fn the_frame_is_equal_when_nothing_moved() {
        assert_eq!(frame_of(1, true), frame_of(1, true));
        assert_ne!(frame_of(1, true), frame_of(1, false));
    }

    #[test]
    fn another_terminal_gets_a_new_number_and_the_same_one_keeps_it() {
        let mut g = Glue::default();
        let (a, b) = (term(8, 2, ""), term(8, 2, ""));
        let first = g.source(&a);
        assert_eq!(g.source(&a), first);
        let second = g.source(&b);
        assert_ne!(second, first);
        drop(b);
        // A new terminal may get the memory of a closed one, never its number.
        let c = term(8, 2, "");
        assert!(![first, second].contains(&g.source(&c)));
    }

    #[test]
    fn the_keyboard_is_told_without_a_new_grid() {
        let mut g = Glue::default();
        let a = term(8, 2, "");
        g.keys(Some(&a), HWND, true);
        assert_eq!(told(&g), None, "nothing is drawn yet");
        g.place(&a, frame_of(1, true), HWND);
        g.keys(Some(&a), HWND, false);
        assert_eq!(told(&g), Some((1, false)), "a menu opened");
        g.keys(Some(&a), HWND, true);
        assert_eq!(told(&g), Some((1, true)));
        g.lose_keys();
        assert_eq!(told(&g), Some((1, false)), "the window lost the focus");
        g.keys(Some(&a), HWND, true);
        assert_eq!(told(&g), Some((1, true)), "and has it again");
    }

    #[test]
    fn no_terminal_or_another_one_in_front_takes_the_element_away() {
        let mut g = Glue::default();
        let (a, b) = (term(8, 2, ""), term(8, 2, ""));
        g.place(&a, frame_of(1, true), HWND);
        g.keys(None, HWND, false);
        assert_eq!(told(&g), None);
        g.place(&a, frame_of(1, true), HWND);
        g.keys(Some(&b), HWND, true);
        assert_eq!(told(&g), None, "the old tab's text is not the new tab's");
    }

    #[test]
    fn the_second_shell_is_any_shown_terminal_but_the_tabs_own() {
        let mut g = Glue::default();
        let (tab, shell) = (term(8, 2, ""), term(8, 2, ""));
        assert!(g.second(Some(&tab)).is_none(), "nothing is shown");
        g.place(&tab, frame_of(1, true), HWND);
        assert!(g.second(Some(&tab)).is_none());
        g.place(&shell, frame_of(2, true), HWND);
        assert!(
            g.second(Some(&tab))
                .is_some_and(|s| Arc::ptr_eq(&s, &shell))
        );
        drop(shell);
        assert!(g.second(Some(&tab)).is_none(), "it ended");
    }

    #[test]
    fn a_window_that_comes_later_is_told_what_is_shown() {
        let mut g = Glue::default();
        let a = term(8, 2, "");
        g.place(&a, frame_of(1, false), None);
        g.keys(Some(&a), HWND, false);
        assert_eq!(g.shown.as_ref().and_then(|s| s.hwnd), HWND);
    }
}
