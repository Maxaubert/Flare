//! Which of the terminal's two screens a remote tab shows, and whether its main one can be trusted (rule 2234).
//!
//! A full-screen program (Claude, vim) draws on the alternate screen, and its last words, "back to the main screen",
//! bring back what was there before it. A tab that attaches while such a program runs gets the host's screen as text,
//! so this machine never saw the main screen: when the program leaves, the host's screen has to be drawn anew.

use flare_term::dev_server::ClearWatch;

/// What this tab's own main screen holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Main {
    /// The host's: every byte since came through here.
    Fresh,
    /// Not the host's: the last snapshot was read while the program was on the alternate screen.
    Stale,
    /// An older host's snapshot did not say which screen it read.
    Unknown,
}

pub struct RemoteScreen {
    watch: ClearWatch,
    main: Main,
    redraw: bool,
}

impl Default for RemoteScreen {
    fn default() -> Self {
        Self {
            watch: ClearWatch::new(),
            main: Main::Fresh,
            redraw: false,
        }
    }
}

impl RemoteScreen {
    /// The host's output, live or caught up, as it goes to the tab's terminal.
    pub fn output(&mut self, bytes: &[u8]) {
        let Self {
            watch,
            main,
            redraw,
        } = self;
        watch.feed_screens(bytes, |alt| match (alt, *main) {
            // A program that goes to the alternate screen now was on the main one, which the snapshot then showed.
            (true, Main::Unknown) => *main = Main::Fresh,
            (false, Main::Stale | Main::Unknown) => *redraw = true,
            _ => {}
        });
    }

    /// A snapshot came, with the screen it named (None: an older host). The bytes that put the tab's terminal on that
    /// screen, to go before the snapshot's text; built here from the yes or no, never the host's bytes (rule 289).
    pub fn snapshot(&mut self, alt: Option<bool>) -> &'static [u8] {
        self.redraw = false;
        let (main, bytes): (Main, &[u8]) = match alt {
            Some(true) => (Main::Stale, b"\x1b[?1049h"),
            Some(false) => (Main::Fresh, b"\x1b[?1049l"),
            None => (Main::Unknown, b""),
        };
        self.main = main;
        bytes
    }

    /// The program left the alternate screen and this tab's main screen is not the host's: a snapshot is wanted.
    pub fn wants_snapshot(&self) -> bool {
        self.redraw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(alt: Option<bool>, out: &[&[u8]]) -> bool {
        let mut s = RemoteScreen::default();
        s.snapshot(alt);
        for o in out {
            s.output(o);
        }
        s.wants_snapshot()
    }

    #[test]
    fn leaving_a_screen_this_tab_never_saw_wants_a_snapshot() {
        assert!(after(Some(true), &[b"\x1b[?1049l"]));
        assert!(after(Some(true), &[b"\x1b[?10", b"49;25lPS>"]), "split");
        assert!(after(None, &[b"\x1b[?1049l"]), "an older host");
        assert!(
            after(Some(true), &[b"\x1b[?1049h\x1b[?1049l"]),
            "on it already"
        );
    }

    #[test]
    fn a_program_this_tab_saw_start_wants_none() {
        let vim: &[u8] = b"\x1b[?1049hvim\x1b[?1049l";
        assert!(!after(Some(false), &[vim]));
        assert!(!after(None, &[vim]));
        assert!(!after(Some(false), &[b"\x1b[?1049l"]), "on main already");
        assert!(!after(Some(true), &[b"\x1b]0;\x1b[?1049h\x07text"]));
    }

    #[test]
    fn a_snapshot_settles_it() {
        let mut s = RemoteScreen::default();
        s.snapshot(Some(true));
        s.output(b"\x1b[?1049l");
        assert!(s.wants_snapshot());
        s.snapshot(Some(false));
        assert!(!s.wants_snapshot());
        s.output(b"\x1b[?1049h\x1b[?1049l");
        assert!(!s.wants_snapshot());
    }
}
