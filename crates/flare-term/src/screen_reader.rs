//! The visible screen for a reader outside the UI thread (issue #70, part 2): the text a screen reader is given.
//!
//! It is read from the emulator's own viewport copy, the one the renderer draws, so a reader sees what the person sees:
//! a scrolled view, a full screen program and a remote tab alike, and concealed text (SGR 8) as blanks.
//! `Emulator::row_text` is not used here: it holds the concealed characters.

use crate::emulator::Emulator;
use alacritty_terminal::sync::FairMutex;
use flare_render::decor::RowSpan;
use flare_render::grid::Grid;
use std::sync::{Arc, Weak};

/// The visible screen at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenRead {
    pub grid: Grid,
    /// For each row of the view: it continues the row above it (a soft wrap). Row 0 may continue a row above the view.
    pub wrapped: Vec<bool>,
    /// The selected cells on the rows of the view.
    pub sel_spans: Vec<RowSpan>,
    /// The selection is a rectangle.
    pub sel_block: bool,
}

/// Reads one terminal's screen from any thread. It holds the emulator weakly, so it keeps no closed tab alive.
#[derive(Clone)]
pub struct ScreenReader {
    emu: Weak<FairMutex<Emulator>>,
}

impl ScreenReader {
    pub(crate) fn new(emu: &Arc<FairMutex<Emulator>>) -> Self {
        Self {
            emu: Arc::downgrade(emu),
        }
    }

    /// The screen now, or `None` once the terminal is gone. One hold of the emulator lock for one copy of the viewport;
    /// no wake and no change to the dirty flag, so the frame the UI is about to draw is still drawn.
    pub fn read(&self) -> Option<ScreenRead> {
        let emu = self.emu.upgrade()?;
        let e = emu.lock();
        Some(ScreenRead {
            grid: e.snapshot(),
            wrapped: e.view_wraps(),
            sel_spans: e.sel_spans(),
            sel_block: e.sel_bounds().is_some_and(|(_, _, block)| block),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakeShells, FakeSpawner};
    use crate::handle::TermHandle;
    use crate::sel_machine::{Anchor, SelOut, SelSpec};
    use crate::session::{SessionManager, SessionOptions};
    use flare_render::grid::CellFlags;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A terminal with no program, its emulator fed by hand.
    fn term(cols: usize, rows: usize, text: &str) -> Arc<TermHandle> {
        let mgr = SessionManager::new(
            FakeSpawner::new(),
            FakeShells::new(),
            SessionOptions::default(),
        );
        let h = TermHandle::new("a", mgr, cols, rows);
        feed(&h, text);
        h
    }

    fn feed(h: &TermHandle, text: &str) {
        h.with_emu(|e| {
            e.feed(text.as_bytes());
        });
    }

    fn read(h: &TermHandle) -> ScreenRead {
        h.screen_reader().read().expect("the terminal is open")
    }

    /// Each row's characters and marks, the blanks at its end cut.
    fn rows(s: &ScreenRead) -> Vec<String> {
        (0..s.grid.rows())
            .map(|r| {
                (0..s.grid.cols())
                    .map(|c| s.grid.cell(c, r))
                    .filter(|c| !c.flags.contains(CellFlags::WIDE_SPACER))
                    .map(|c| c.cluster())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    fn select(h: &TermHandle, block: bool, start: (usize, usize), end: (usize, usize)) {
        let at = |(row, b)| Anchor { row, b };
        h.with_emu(|e| {
            e.sel_apply(SelOut::Set(SelSpec {
                block,
                start: at(start),
                end: at(end),
            }));
        });
    }

    fn span(row: usize, col: usize, width: usize) -> RowSpan {
        RowSpan { row, col, width }
    }

    #[test]
    fn a_read_is_the_visible_screen() {
        fn shared<T: Clone + Send + Sync>(_: &T) {}
        let h = term(10, 3, "one\r\n中e\u{301}x");
        let reader = h.screen_reader();
        shared(&reader);
        // A tool asks from its own thread.
        let s = std::thread::spawn(move || reader.read())
            .join()
            .expect("the reading thread")
            .expect("the terminal is open");
        assert_eq!((s.grid.cols(), s.grid.rows()), (10, 3));
        assert_eq!(rows(&s), ["one", "中e\u{301}x", ""]);
        assert_eq!(s.grid, h.snapshot(), "the copy the renderer draws");
    }

    #[test]
    fn concealed_text_is_blank() {
        let h = term(
            20,
            2,
            "a\x1b[8msecret\x1b[0mb\r\nc\x1b[8m中e\u{301}\x1b[0md",
        );
        assert_eq!(rows(&read(&h)), ["a      b", "c  d"]);
    }

    #[test]
    fn a_scrolled_view_reads_what_it_shows() {
        let h = term(5, 2, "1\r\n2\r\n3\r\n4");
        assert_eq!(rows(&read(&h)), ["3", "4"]);
        h.scroll_view(1);
        assert_eq!(rows(&read(&h)), ["2", "3"]);
    }

    #[test]
    fn the_alternate_screen_is_read() {
        let h = term(10, 2, "shell\x1b[?1049h\x1b[Hprogram");
        assert_eq!(rows(&read(&h)), ["program", ""]);
        feed(&h, "\x1b[?1049l");
        assert_eq!(rows(&read(&h)), ["shell", ""]);
    }

    #[test]
    fn a_wrapped_row_is_marked() {
        let h = term(5, 3, "x\r\nabcdefg");
        assert_eq!(read(&h).wrapped, [false, false, true]);
        // The line starts above the view.
        let h = term(5, 2, "abcdefghijk");
        assert_eq!(read(&h).wrapped, [true, true]);
        h.scroll_view(1);
        assert_eq!(read(&h).wrapped, [false, true]);
    }

    #[test]
    fn the_selection_comes_as_view_spans() {
        let h = term(10, 2, "1\r\n2\r\n3\r\n4");
        let s = read(&h);
        assert_eq!((s.sel_spans, s.sel_block), (vec![], false));
        // Absolute rows: two rows of history stand above the view.
        select(&h, false, (2, 2), (3, 3));
        let s = read(&h);
        assert_eq!(s.sel_spans, [span(0, 2, 8), span(1, 0, 3)]);
        assert!(!s.sel_block);
        select(&h, true, (2, 1), (3, 3));
        let s = read(&h);
        assert_eq!(s.sel_spans, [span(0, 1, 2), span(1, 1, 2)]);
        assert!(s.sel_block);
        // The spans go with the view.
        h.scroll_view(1);
        assert_eq!(read(&h).sel_spans, [span(1, 1, 2)]);
    }

    #[test]
    fn a_read_marks_nothing_dirty() {
        let h = term(10, 2, "a");
        let wakes = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&wakes);
        h.set_waker(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        // A frame that is due stays due.
        assert!(h.is_dirty());
        read(&h);
        assert!(h.is_dirty());
        // And none is asked for.
        h.snapshot();
        read(&h);
        assert!(!h.is_dirty());
        assert_eq!(wakes.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_closed_terminal_reads_nothing() {
        let h = term(10, 2, "a");
        let reader = h.screen_reader();
        assert!(reader.read().is_some());
        drop(h);
        assert!(reader.read().is_none(), "the reader keeps no tab alive");
    }
}
