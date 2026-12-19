//! The browsers' lives past the host that made them (rule 1788). A browser (one WebView2 environment, one user data
//! folder) is never made again on its folder while the last one there is still closing: Flare waits for the browser's
//! own word that its processes ended, or [`EXIT_WAIT`] at most. The web panel's browser is kept [`KEEP_IDLE`] after
//! its last view closes, so closing the panel and opening a page at once uses the same browser instead of starting a
//! new one on a folder that is still being let go.
//!
//! The window drops its whole web host with its last view, so this book is kept apart from any host: the Windows host
//! holds one per UI thread (`host::sweep_engines`). It is plain bookkeeping over a handle `E` (the environment on
//! Windows, a number in the tests), with the time handed in, so it is tested everywhere.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The longest wait for a closing browser's processes to end before its folder is used again.
pub const EXIT_WAIT: Duration = Duration::from_secs(5);

/// The longest a browser, or one view in it, may take to be made: past it the view fails with words that say so,
/// instead of saying "not ready" for ever.
pub const START_LIMIT: Duration = Duration::from_secs(20);

/// How long the web panel's browser is kept after its last view closed.
pub const KEEP_IDLE: Duration = Duration::from_secs(30);

struct Closing<E> {
    id: u64,
    dir: PathBuf,
    since: Instant,
    /// Held until the browser says it ended: its word comes through this handle.
    held: Option<E>,
}

struct Spare<E> {
    id: u64,
    dir: PathBuf,
    until: Instant,
    env: E,
    /// Its processes ended while it was kept (WebView2 ends them with the last view): past its time it is let go at
    /// once, with no wait for an end it already said.
    ended: bool,
}

/// What [`Engines::sweep`] let go: the handles to release (outside any borrow of the book), and the browsers a kept
/// one became closing for.
pub struct Swept<E> {
    pub released: Vec<E>,
    pub closing: Vec<u64>,
}

/// The browsers that are closing and the one kept for reuse, by folder.
pub struct Engines<E> {
    seq: u64,
    closing: Vec<Closing<E>>,
    spares: Vec<Spare<E>>,
    /// Handles freed by a browser's word that it ended: released at the next [`Engines::sweep`], never inside the
    /// browser's own event (that may be the last reference to the environment raising it).
    parked: Vec<E>,
}

impl<E> Default for Engines<E> {
    fn default() -> Self {
        Self {
            seq: 0,
            closing: Vec::new(),
            spares: Vec::new(),
            parked: Vec::new(),
        }
    }
}

impl<E> Engines<E> {
    /// A number for a browser being made: its events name it, so a late one never touches the next browser.
    pub fn next_id(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// Keeps an idle browser for reuse on `dir` until [`KEEP_IDLE`] from `now`. One that is kept already for the
    /// folder is let go (returned).
    pub fn keep(&mut self, id: u64, dir: &Path, env: E, now: Instant) -> Option<E> {
        let old = self
            .spares
            .iter()
            .position(|s| s.dir == dir)
            .map(|i| self.spares.remove(i));
        self.spares.push(Spare {
            id,
            dir: dir.to_path_buf(),
            until: now + KEEP_IDLE,
            env,
            ended: false,
        });
        old.map(|s| {
            self.closing.push(Closing {
                id: s.id,
                dir: s.dir,
                since: now,
                held: None,
            });
            s.env
        })
    }

    /// The browser kept for `dir`, to be used again. Its processes may have ended meanwhile (WebView2 ends them with
    /// the last view): the same environment starts them again for the next view, and knows itself whether the old ones
    /// are still on their way out, which a new environment on the folder does not.
    pub fn take(&mut self, dir: &Path) -> Option<(u64, E)> {
        let i = self.spares.iter().position(|s| s.dir == dir)?;
        let s = self.spares.remove(i);
        Some((s.id, s.env))
    }

    /// The browser `id` on `dir` is let go: its folder is closing until its processes end, or [`EXIT_WAIT`]. An end
    /// it said before this (a browser used again says one each time its processes stop) is not taken for this one.
    pub fn retire(&mut self, id: u64, dir: &Path, env: Option<E>, now: Instant) {
        self.closing.push(Closing {
            id,
            dir: dir.to_path_buf(),
            since: now,
            held: env,
        });
    }

    /// The browser `id` said its processes ended: if it was closing, its folder is free now and the handle held for
    /// it is parked, to be released by the next [`Engines::sweep`]. A kept one stays kept (its environment starts new
    /// processes for the next view) and is marked ended, so its expiry needs no wait; one a host still uses is not
    /// touched: a browser that fails under its views says so itself (`ProcessFailed`), and an end said while a view
    /// is being made on it belongs to its last processes.
    pub fn exited(&mut self, id: u64) {
        let (done, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.closing)
            .into_iter()
            .partition(|c| c.id == id);
        self.closing = keep;
        self.parked.extend(done.into_iter().filter_map(|c| c.held));
        for s in self.spares.iter_mut().filter(|s| s.id == id) {
            s.ended = true;
        }
    }

    /// How long a new browser on `dir` still has to wait for the last one there to close (None: it may be made).
    pub fn wait_left(&self, dir: &Path, now: Instant) -> Option<Duration> {
        self.closing
            .iter()
            .filter(|c| c.dir == dir)
            .map(|c| (c.since + EXIT_WAIT).saturating_duration_since(now))
            .filter(|d| !d.is_zero())
            .max()
    }

    /// Lets go what has had its time: a kept browser past [`KEEP_IDLE`] starts closing, a closing one past
    /// [`EXIT_WAIT`] is forgotten.
    pub fn sweep(&mut self, now: Instant) -> Swept<E> {
        let mut swept = Swept {
            released: Vec::new(),
            closing: Vec::new(),
        };
        let (old, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.spares)
            .into_iter()
            .partition(|s| s.until <= now);
        self.spares = keep;
        swept.released.append(&mut self.parked);
        for s in old {
            if s.ended {
                // Its processes are gone already: nothing to wait for on its folder.
                swept.released.push(s.env);
                continue;
            }
            swept.closing.push(s.id);
            self.closing.push(Closing {
                id: s.id,
                dir: s.dir,
                since: now,
                held: Some(s.env),
            });
        }
        let (done, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.closing)
            .into_iter()
            .partition(|c| c.since + EXIT_WAIT <= now);
        self.closing = keep;
        swept
            .released
            .extend(done.into_iter().filter_map(|c| c.held));
        swept
    }

    /// When the next sweep has something to do.
    pub fn next_due(&self) -> Option<Instant> {
        let spares = self.spares.iter().map(|s| s.until);
        let closing = self.closing.iter().map(|c| c.since + EXIT_WAIT);
        spares.chain(closing).min()
    }

    /// The window is ending: every handle is let go now.
    pub fn drain(&mut self) -> Vec<E> {
        let mut out: Vec<E> = std::mem::take(&mut self.spares)
            .into_iter()
            .map(|s| s.env)
            .collect();
        out.extend(
            std::mem::take(&mut self.closing)
                .into_iter()
                .filter_map(|c| c.held),
        );
        out.append(&mut self.parked);
        out
    }

    /// Is a browser kept for `dir`?
    pub fn has_spare(&self, dir: &Path) -> bool {
        self.spares.iter().any(|s| s.dir == dir)
    }
}

/// Has a start that began at `since` run past [`START_LIMIT`] at `now`?
pub fn start_overdue(since: Instant, now: Instant) -> bool {
    now.saturating_duration_since(since) >= START_LIMIT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        PathBuf::from("C:\\data\\WebView2")
    }

    /// Repro D's cause (report 2026-12-19): a browser let go and one made at once on the same folder. The new one
    /// waits until the old one says it ended, or five seconds at most.
    #[test]
    fn a_folder_whose_browser_is_closing_waits_for_its_end_or_five_seconds() {
        let mut e: Engines<u32> = Engines::default();
        let t0 = Instant::now();
        let id = e.next_id();
        e.retire(id, &dir(), Some(7), t0);
        assert_eq!(e.wait_left(&dir(), t0), Some(EXIT_WAIT));
        assert!(e.wait_left(Path::new("C:\\other"), t0).is_none());
        // Its end frees the folder at once, and the handle held for it is let go at the next sweep (not inside the
        // browser's own event).
        e.exited(id);
        assert!(e.wait_left(&dir(), t0).is_none());
        assert_eq!(e.sweep(t0).released, vec![7]);
        // With no word, five seconds do.
        let id2 = e.next_id();
        e.retire(id2, &dir(), None, t0);
        let t1 = t0 + Duration::from_secs(2);
        assert_eq!(e.wait_left(&dir(), t1), Some(Duration::from_secs(3)));
        assert!(e.wait_left(&dir(), t0 + EXIT_WAIT).is_none());
        assert_eq!(e.next_due(), Some(t0 + EXIT_WAIT));
        let _ = e.sweep(t0 + EXIT_WAIT);
        assert!(e.next_due().is_none());
    }

    #[test]
    fn the_panels_browser_is_kept_thirty_seconds_and_used_again() {
        let mut e: Engines<u32> = Engines::default();
        let t0 = Instant::now();
        let id = e.next_id();
        assert!(e.keep(id, &dir(), 1, t0).is_none());
        assert!(e.has_spare(&dir()));
        // A page opened at once takes it: no new browser, no wait.
        assert_eq!(e.take(&dir()), Some((id, 1)));
        assert!(e.wait_left(&dir(), t0).is_none());
        // Kept again, past its time it starts closing, and the folder waits for it.
        e.keep(id, &dir(), 1, t0);
        assert_eq!(e.next_due(), Some(t0 + KEEP_IDLE));
        let s = e.sweep(t0 + KEEP_IDLE);
        assert_eq!(s.closing, vec![id]);
        assert!(s.released.is_empty(), "held until it ends");
        assert!(e.take(&dir()).is_none());
        assert!(e.wait_left(&dir(), t0 + KEEP_IDLE).is_some());
        e.exited(id);
        assert_eq!(e.sweep(t0 + KEEP_IDLE).released, vec![1]);
        assert!(e.take(&dir()).is_none(), "let go");
        assert!(e.wait_left(&dir(), t0 + KEEP_IDLE).is_none());
    }

    /// WebView2 ends a browser's processes with its last view: the kept environment says so within a second, and is
    /// still used again (it starts new processes), never swapped for a new environment on the folder. An end it said
    /// while kept is not taken for the end of its next use.
    #[test]
    fn a_kept_browser_whose_processes_ended_is_still_used_again() {
        let mut e: Engines<u32> = Engines::default();
        let t0 = Instant::now();
        let id = e.next_id();
        e.keep(id, &dir(), 3, t0);
        e.exited(id);
        assert!(e.sweep(t0).released.is_empty(), "a kept one is not let go");
        assert_eq!(e.take(&dir()), Some((id, 3)));
        e.retire(id, &dir(), Some(3), t0);
        assert_eq!(e.wait_left(&dir(), t0), Some(EXIT_WAIT));
        e.exited(id);
        assert_eq!(e.sweep(t0).released, vec![3]);
    }

    /// A kept browser whose processes ended while it was kept is let go at once when its time is up: a page opened
    /// just after does not wait five seconds for an end that was said already.
    #[test]
    fn a_kept_browser_that_already_ended_is_let_go_without_a_wait() {
        let mut e: Engines<u32> = Engines::default();
        let t0 = Instant::now();
        let id = e.next_id();
        e.keep(id, &dir(), 4, t0);
        e.exited(id);
        let s = e.sweep(t0 + KEEP_IDLE);
        assert_eq!(s.released, vec![4]);
        assert!(s.closing.is_empty());
        assert!(e.wait_left(&dir(), t0 + KEEP_IDLE).is_none());
        assert!(e.next_due().is_none());
    }

    #[test]
    fn every_browser_gets_its_own_number_and_the_window_ending_lets_all_go() {
        let mut e: Engines<u32> = Engines::default();
        let (a, b) = (e.next_id(), e.next_id());
        assert_ne!(a, b);
        let t0 = Instant::now();
        e.keep(a, &dir(), 1, t0);
        e.retire(b, Path::new("C:\\p"), Some(2), t0);
        let mut all = e.drain();
        all.sort_unstable();
        assert_eq!(all, vec![1, 2]);
        assert!(e.next_due().is_none());
    }

    #[test]
    fn a_start_is_overdue_after_twenty_seconds() {
        let t0 = Instant::now();
        assert!(!start_overdue(t0, t0 + Duration::from_secs(19)));
        assert!(start_overdue(t0, t0 + START_LIMIT));
    }
}
