//! M9 Task 8: the install gate.
//!
//! What an install may do (regression rule 3: the app installs only what it offered).
//!
//! - WHAT IS ON OFFER decides, never what the caller sent. While the offer is a preview (a mock),
//!   nothing is downloaded, whatever token is handed in: the preview runs its own fake and answers
//!   false, "nothing was installed".
//! - WHAT WAS OFFERED is installed, and only when the caller names that offer's token. No offer, or
//!   any other token, answers false and touches nothing.
//! - ONE AT A TIME. `cancel` aborts whatever run is current. A run's slot is cleared when the run
//!   ends, also when it panics, so the gate is usable again.
//! - TWO STEPS (issue #502): `download` ends with the file on the disk and nothing else; `restart` hands it to the
//!   updater. The close question is pre-answered at that hand-off, not before.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::types::{Fail, Offer, Outcome};

/// A cancellation flag shared by one install run and whoever may cancel it.
#[derive(Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// What the gate asks of the outside world. The real one is the engine; tests use a fake.
pub trait GateDeps: Send + Sync {
    /// The offer currently on the table, if any.
    fn offer(&self) -> Option<Offer>;
    /// Run the preview (a mock offer): downloads nothing; `cancelled` says when to stop.
    fn preview(&self, cancelled: &dyn Fn() -> bool) -> Outcome;
    /// Download and check the offer `token`.
    fn download(&self, token: u64, cancel: &CancelToken) -> Outcome;
    /// Hand the downloaded offer `token` to the updater; `agree` is called when it has it. `None`: the app quits now.
    fn restart(&self, token: u64, agree: &dyn Fn()) -> Option<Fail>;
}

/// The install gate: one run at a time, every decision made from the offer on the table.
pub struct Gate {
    deps: Arc<dyn GateDeps>,
    run: Mutex<Option<CancelToken>>,
}

impl Gate {
    pub fn new(deps: Arc<dyn GateDeps>) -> Self {
        Self {
            deps,
            run: Mutex::new(None),
        }
    }

    /// Download the offer named by `token`. Refused when a run is already current, when there is no offer and when the
    /// token is not the offer's. A preview (a mock offer) downloads nothing.
    pub fn download(&self, token: Option<u64>) -> Outcome {
        let mine = CancelToken::default();
        if !self.claim(&mine) {
            return Outcome::Failed(Fail::Busy);
        }
        // Cleared on every exit from here, a panic included.
        let _clear = ClearRun(&self.run);
        match self.deps.offer() {
            Some(offer) if offer.mock => self.deps.preview(&|| mine.is_cancelled()),
            Some(offer) if token == Some(offer.token) => self.deps.download(offer.token, &mine),
            _ => Outcome::Failed(Fail::Download),
        }
    }

    /// Restart into the downloaded offer named by `token`. `None`: the updater has it and the app quits.
    pub fn restart(&self, token: Option<u64>, agree: &dyn Fn()) -> Option<Fail> {
        let mine = CancelToken::default();
        if !self.claim(&mine) {
            return Some(Fail::Install);
        }
        let _clear = ClearRun(&self.run);
        match self.deps.offer() {
            Some(offer) if offer.mock => Some(Fail::Preview),
            Some(offer) if token == Some(offer.token) => self.deps.restart(offer.token, agree),
            _ => Some(Fail::Install),
        }
    }

    /// Abort the current run, if there is one.
    pub fn cancel(&self) {
        let current = lock(&self.run).clone();
        if let Some(token) = current {
            token.cancel();
        }
    }

    /// Is a run current?
    pub fn is_running(&self) -> bool {
        lock(&self.run).is_some()
    }

    /// Make `mine` the current run; false when one is already current.
    fn claim(&self, mine: &CancelToken) -> bool {
        let mut run = lock(&self.run);
        if run.is_some() {
            return false;
        }
        *run = Some(mine.clone());
        true
    }
}

/// Locks the run slot. Poisoning is ignored: the slot holds no invariant a panic could break.
fn lock(run: &Mutex<Option<CancelToken>>) -> MutexGuard<'_, Option<CancelToken>> {
    run.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Empties the run slot when dropped.
struct ClearRun<'a>(&'a Mutex<Option<CancelToken>>);

impl Drop for ClearRun<'_> {
    fn drop(&mut self) {
        *lock(self.0) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::thread;
    use std::time::Duration;

    fn offer(token: u64, mock: bool) -> Offer {
        Offer {
            version: "1.2.3".to_string(),
            mock,
            token,
            ..Offer::default()
        }
    }

    /// A fake the tests script: an offer, a record of every call, and switches that make install
    /// hold until cancelled or panic.
    #[derive(Default)]
    struct Fake {
        offer: Mutex<Option<Offer>>,
        installs: Mutex<Vec<u64>>,
        previews: AtomicUsize,
        started: AtomicBool,
        hold: AtomicBool,
        panic_next: AtomicBool,
    }

    impl Fake {
        fn with_offer(o: Option<Offer>) -> Arc<Self> {
            Arc::new(Self {
                offer: Mutex::new(o),
                ..Self::default()
            })
        }
    }

    impl GateDeps for Fake {
        fn offer(&self) -> Option<Offer> {
            self.offer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        fn preview(&self, _cancelled: &dyn Fn() -> bool) -> Outcome {
            self.previews.fetch_add(1, Ordering::SeqCst);
            Outcome::Ready
        }

        fn download(&self, token: u64, cancel: &CancelToken) -> Outcome {
            self.installs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(token);
            if self.panic_next.swap(false, Ordering::SeqCst) {
                panic!("the download fell over");
            }
            self.started.store(true, Ordering::SeqCst);
            if self.hold.load(Ordering::SeqCst) {
                while !cancel.is_cancelled() {
                    thread::sleep(Duration::from_millis(5));
                }
                return Outcome::Cancelled;
            }
            Outcome::Ready
        }

        fn restart(&self, _token: u64, agree: &dyn Fn()) -> Option<Fail> {
            agree();
            None
        }
    }

    #[test]
    fn downloads_the_offer_it_made_and_agrees_to_the_close_at_the_restart_only() {
        let fake = Fake::with_offer(Some(offer(7, false)));
        let gate = Gate::new(fake.clone());
        let agreed = AtomicUsize::new(0);
        assert_eq!(gate.download(Some(7)), Outcome::Ready);
        assert_eq!(*fake.installs.lock().unwrap(), vec![7]);
        assert_eq!(
            gate.restart(Some(7), &|| {
                agreed.fetch_add(1, Ordering::SeqCst);
            }),
            None
        );
        assert_eq!(agreed.load(Ordering::SeqCst), 1);
        assert!(!gate.is_running());
        // Another token, none, or a preview never reaches the updater.
        assert_eq!(gate.restart(Some(8), &|| {}), Some(Fail::Install));
        assert_eq!(gate.restart(None, &|| {}), Some(Fail::Install));
        let mock = Gate::new(Fake::with_offer(Some(offer(0, true))));
        assert_eq!(mock.restart(Some(0), &|| {}), Some(Fail::Preview));
    }

    #[test]
    fn refuses_any_other_token_a_none_and_everything_with_no_offer() {
        let fake = Fake::with_offer(Some(offer(7, false)));
        let gate = Gate::new(fake.clone());
        assert_ne!(gate.download(Some(8)), Outcome::Ready);
        assert_ne!(gate.download(None), Outcome::Ready);
        assert!(fake.installs.lock().unwrap().is_empty());

        let empty = Fake::with_offer(None);
        let gate = Gate::new(empty.clone());
        assert_ne!(gate.download(Some(7)), Outcome::Ready);
        assert_ne!(gate.download(None), Outcome::Ready);
        assert!(empty.installs.lock().unwrap().is_empty());
    }

    #[test]
    fn a_preview_downloads_nothing_whatever_token_it_is_handed() {
        let fake = Fake::with_offer(Some(offer(0, true)));
        let gate = Gate::new(fake.clone());
        assert_eq!(gate.download(Some(999)), Outcome::Ready);
        assert_eq!(fake.previews.load(Ordering::SeqCst), 1);
        assert!(fake.installs.lock().unwrap().is_empty());
    }

    #[test]
    fn runs_one_at_a_time_and_cancel_aborts_the_one_running() {
        let fake = Fake::with_offer(Some(offer(7, false)));
        fake.hold.store(true, Ordering::SeqCst);
        let gate = Gate::new(fake.clone());
        thread::scope(|s| {
            let first = s.spawn(|| gate.download(Some(7)));
            while !fake.started.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(1));
            }
            assert!(gate.is_running());
            // A second install while one blocks is refused and reaches nothing.
            assert_ne!(gate.download(Some(7)), Outcome::Ready);
            assert_eq!(fake.installs.lock().unwrap().len(), 1);
            gate.cancel();
            assert_eq!(first.join().unwrap(), Outcome::Cancelled);
        });
        assert!(!gate.is_running());
        // After the cancelled run ends, a new install is allowed.
        fake.hold.store(false, Ordering::SeqCst);
        assert_eq!(gate.download(Some(7)), Outcome::Ready);
    }

    #[test]
    fn a_panic_in_a_download_clears_the_run() {
        let fake = Fake::with_offer(Some(offer(7, false)));
        fake.panic_next.store(true, Ordering::SeqCst);
        let gate = Gate::new(fake.clone());
        let caught =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| gate.download(Some(7))));
        assert!(caught.is_err());
        assert!(!gate.is_running());
        assert_eq!(gate.download(Some(7)), Outcome::Ready);
    }
}
