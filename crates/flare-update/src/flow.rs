//! The update flow: what the button and the window show, as one pure reducer.
//!
//! `reduce` takes the state and one action and returns the next state; nothing else. It began as the port of the
//! earlier app's `updateFlow.ts` (M9 Task 7). Since issue #502 it follows Wind's panel: the download ends in "ready", and
//! the restart is a press of its own (rule 2029).

use crate::types::{Fail, Offer, Outcome, Phase};

/// The version that this start runs for the first time, and what is new in it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct News {
    pub version: String,
    pub notes: String,
}

/// What the button and the window show. `info: None` means no button. `pct` is 0 to 100, whole, and only ever rising
/// within one download.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Flow {
    pub info: Option<Offer>,
    pub phase: Phase,
    pub pct: u8,
    pub open: bool,
    pub aborting: bool,
    /// After an update: the toast ("Flare is now 0.3.0") while `news_toast`, its window while `news_open`.
    pub news: Option<News>,
    pub news_toast: bool,
    pub news_open: bool,
    /// The version a restart was to bring and did not.
    pub missed: Option<String>,
}

impl Flow {
    /// Some window of the update is up.
    pub fn window_up(&self) -> bool {
        self.open || self.news_open
    }

    /// A download runs: the engine has a worker on it.
    pub fn loading(&self) -> bool {
        matches!(self.phase, Phase::Downloading | Phase::Checking)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Available(Offer),
    /// The button was pressed.
    Open,
    /// Later, Close, Escape or a press outside: the window goes. A download goes on without it.
    Close,
    Download,
    Progress(f64),
    Abort,
    Downloaded(Outcome),
    Restart,
    /// The restart did not happen.
    NotRestarted(Fail),
    /// This start is the first of a new version.
    Updated(News),
    /// The restart was to bring this version, and the old one still runs.
    Missed(String),
    /// "What's new" in the toast.
    ShowNews,
    /// The toast's time is over.
    ToastOver,
}

/// JS `Math.round`: halves go up (toward +infinity). Exact for every finite double.
fn js_round(n: f64) -> f64 {
    let floor = n.floor();
    if n - floor >= 0.5 { floor + 1.0 } else { floor }
}

/// `Number.isFinite(n) ? clamp(round(n), 0, 100) : 0`: a NaN or an infinity reads as 0.
fn whole(n: f64) -> u8 {
    if !n.is_finite() {
        return 0;
    }
    // Clamped to 0..=100 first, so the cast cannot truncate.
    js_round(n).clamp(0.0, 100.0) as u8
}

/// The next state. Pure: the same input always gives the same output and `s` is not changed.
pub fn reduce(s: &Flow, a: &Action) -> Flow {
    let mut n = s.clone();
    match a {
        Action::Available(offer) => {
            // An offer that arrives in the middle of an update is not swapped in under it. A preview that sits at
            // "ready" is no update: a real offer takes its place.
            let preview = s.phase == Phase::Ready && s.info.as_ref().is_some_and(|i| i.mock);
            if matches!(s.phase, Phase::Idle | Phase::Failed(_)) || (preview && !offer.mock) {
                n.info = Some(offer.clone());
                n.phase = Phase::Idle;
                n.pct = 0;
            }
        }
        Action::Open => {
            if s.info.is_some() {
                n.open = true;
                n.news_open = false;
            }
        }
        Action::Close => {
            n.open = false;
            if s.news_open {
                n.news_open = false;
                n.news = None;
            }
        }
        Action::Download => {
            if s.info.is_some() && matches!(s.phase, Phase::Idle | Phase::Failed(_)) {
                n.open = true;
                n.phase = Phase::Downloading;
                n.pct = 0;
                n.aborting = false;
            }
        }
        Action::Progress(p) => {
            if s.loading() {
                n.pct = s.pct.max(whole(*p));
                if n.pct >= 100 {
                    n.phase = Phase::Checking;
                }
            }
        }
        Action::Abort => n.aborting = s.aborting || s.loading(),
        Action::Downloaded(end) => {
            if s.loading() {
                n.aborting = false;
                n.pct = 0;
                n.phase = match end {
                    Outcome::Ready => {
                        n.pct = 100;
                        Phase::Ready
                    }
                    // A cancel is not a failure: the offer stands, as before the press.
                    Outcome::Cancelled => Phase::Idle,
                    Outcome::Failed(_) if s.aborting => Phase::Idle,
                    Outcome::Failed(f) => Phase::Failed(*f),
                };
            }
        }
        Action::Restart => {
            if s.phase == Phase::Ready {
                n.open = true;
                n.phase = Phase::Restarting;
            }
        }
        Action::NotRestarted(f) => {
            if s.phase == Phase::Restarting {
                n.phase = Phase::Failed(*f);
                n.pct = 0;
            }
        }
        Action::Updated(news) => {
            n.news = Some(news.clone());
            n.news_toast = true;
        }
        Action::Missed(v) => n.missed = Some(v.clone()),
        Action::ShowNews => {
            if s.news.is_some() {
                n.news_open = true;
                n.news_toast = false;
                n.open = false;
            }
        }
        Action::ToastOver => {
            n.news_toast = false;
            n.missed = None;
            if !s.news_open {
                n.news = None;
            }
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(version: &str) -> Offer {
        Offer {
            version: version.into(),
            notes: "* x".into(),
            token: 1,
            ..Offer::default()
        }
    }

    fn run(from: &Flow, actions: &[Action]) -> Flow {
        actions.iter().fold(from.clone(), |s, a| reduce(&s, a))
    }

    fn offered() -> Flow {
        run(&Flow::default(), &[Action::Available(offer("0.5.0"))])
    }

    fn loading() -> Flow {
        run(&offered(), &[Action::Open, Action::Download])
    }

    fn ready() -> Flow {
        run(
            &loading(),
            &[Action::Progress(100.0), Action::Downloaded(Outcome::Ready)],
        )
    }

    #[test]
    fn an_offer_shows_the_button_and_opens_nothing_by_itself() {
        let s = offered();
        assert_eq!(s.info, Some(offer("0.5.0")));
        assert!(!s.open);
        assert_eq!(run(&Flow::default(), &[Action::Open]), Flow::default());
        assert_eq!(run(&Flow::default(), &[Action::Download]), Flow::default());
    }

    #[test]
    fn a_click_opens_the_window_and_later_closes_it_and_changes_nothing_else() {
        let open = run(&offered(), &[Action::Open]);
        assert!(open.open);
        assert_eq!(run(&open, &[Action::Close]), offered());
    }

    #[test]
    fn a_newer_offer_is_taken_while_nothing_runs_and_after_a_failure_only() {
        let newer = Action::Available(offer("0.6.0"));
        assert_eq!(
            run(&offered(), std::slice::from_ref(&newer)).info,
            Some(offer("0.6.0"))
        );
        for s in [loading(), ready(), run(&ready(), &[Action::Restart])] {
            assert_eq!(run(&s, std::slice::from_ref(&newer)), s);
        }
        let failed = run(
            &loading(),
            &[Action::Downloaded(Outcome::Failed(Fail::Offline)), newer],
        );
        assert_eq!(
            (failed.phase, failed.info),
            (Phase::Idle, Some(offer("0.6.0")))
        );
    }

    #[test]
    fn a_real_offer_takes_the_place_of_a_preview_at_ready() {
        let mock = |version: &str| Offer {
            mock: true,
            ..offer(version)
        };
        let mut s = ready();
        s.info = Some(mock("9.9.9"));
        assert_eq!(run(&s, &[Action::Available(mock("9.9.8"))]), s);
        let n = run(&s, &[Action::Available(offer("0.6.0"))]);
        assert_eq!((n.phase, n.info), (Phase::Idle, Some(offer("0.6.0"))));
    }

    /// Rule 2029: the download ends in "ready" and stays there: only a press goes on to the restart.
    #[test]
    fn a_download_ends_in_ready_and_only_a_press_restarts() {
        let s = loading();
        assert_eq!((s.phase, s.pct, s.open), (Phase::Downloading, 0, true));
        let checking = run(&s, &[Action::Progress(42.0), Action::Progress(100.0)]);
        assert_eq!((checking.phase, checking.pct), (Phase::Checking, 100));
        let r = run(&checking, &[Action::Downloaded(Outcome::Ready)]);
        assert_eq!(r.phase, Phase::Ready);
        for a in [
            Action::Close,
            Action::Open,
            Action::Download,
            Action::Abort,
            Action::Progress(3.0),
            Action::Downloaded(Outcome::Failed(Fail::Offline)),
        ] {
            assert_eq!(run(&r, &[a]).phase, Phase::Ready);
        }
        assert_eq!(run(&r, &[Action::Restart]).phase, Phase::Restarting);
        for s in [offered(), loading(), checking] {
            assert_eq!(run(&s, &[Action::Restart]), s, "no restart before ready");
        }
    }

    #[test]
    fn the_window_can_go_while_it_downloads_and_comes_back_with_the_progress() {
        let s = run(&loading(), &[Action::Progress(10.0), Action::Close]);
        assert_eq!((s.open, s.phase, s.pct), (false, Phase::Downloading, 10));
        let back = run(&s, &[Action::Progress(40.0), Action::Open]);
        assert_eq!((back.open, back.pct), (true, 40));
        // It ends behind the closed window without opening it.
        let done = run(&s, &[Action::Downloaded(Outcome::Ready)]);
        assert_eq!((done.open, done.phase), (false, Phase::Ready));
    }

    #[test]
    fn reads_a_percentage_defensively_and_never_runs_backwards() {
        let at = |p: &[f64]| {
            p.iter()
                .fold(loading(), |s, p| reduce(&s, &Action::Progress(*p)))
                .pct
        };
        assert_eq!(at(&[250.0]), 100);
        assert_eq!(at(&[-5.0]), 0);
        assert_eq!(at(&[f64::NAN]), 0);
        assert_eq!(at(&[f64::INFINITY]), 0);
        assert_eq!(at(&[41.6]), 42);
        assert_eq!(at(&[60.0, 30.0]), 60);
        assert_eq!(run(&offered(), &[Action::Progress(50.0)]), offered());
    }

    #[test]
    fn a_cancel_is_not_a_failure_the_offer_stands() {
        for from in [loading(), run(&loading(), &[Action::Progress(100.0)])] {
            let s = run(&from, &[Action::Abort]);
            assert!(s.aborting);
            assert_eq!(s.phase, from.phase);
            // Whatever the worker says after a cancel, nothing failed.
            for end in [Outcome::Cancelled, Outcome::Failed(Fail::Offline)] {
                let back = run(&s, &[Action::Downloaded(end)]);
                assert_eq!(
                    (back.phase, back.pct, back.aborting),
                    (Phase::Idle, 0, false)
                );
                assert!(back.open, "the window goes back to what is new");
            }
        }
        assert_eq!(run(&offered(), &[Action::Abort]), offered());
        assert_eq!(run(&ready(), &[Action::Abort]), ready());
    }

    #[test]
    fn a_failure_says_why_stays_on_the_button_and_can_be_tried_again() {
        let s = run(
            &loading(),
            &[
                Action::Progress(30.0),
                Action::Downloaded(Outcome::Failed(Fail::Damaged)),
            ],
        );
        assert_eq!(
            (s.phase, s.pct, s.open),
            (Phase::Failed(Fail::Damaged), 0, true)
        );
        let shut = run(&s, &[Action::Close]);
        assert_eq!(shut.phase, Phase::Failed(Fail::Damaged));
        assert_eq!(run(&shut, &[Action::Open]), s);
        assert_eq!(run(&s, &[Action::Download]).phase, Phase::Downloading);
        let not = run(
            &ready(),
            &[Action::Restart, Action::NotRestarted(Fail::Install)],
        );
        assert_eq!(not.phase, Phase::Failed(Fail::Install));
        assert_eq!(
            run(&ready(), &[Action::NotRestarted(Fail::Install)]),
            ready()
        );
    }

    #[test]
    fn a_new_version_says_so_once_and_shows_what_is_new_on_a_press() {
        let news = News {
            version: "0.5.0".into(),
            notes: "- New: x".into(),
        };
        let s = run(&Flow::default(), &[Action::Updated(news.clone())]);
        assert!(s.news_toast && !s.window_up());
        assert_eq!(run(&s, &[Action::ToastOver]), Flow::default());
        let shown = run(&s, &[Action::ShowNews]);
        assert!(shown.window_up() && !shown.news_toast);
        // The toast's timer may still end after the press.
        assert_eq!(run(&shown, &[Action::ToastOver]).news, Some(news));
        assert_eq!(run(&shown, &[Action::Close]), Flow::default());
        assert_eq!(run(&Flow::default(), &[Action::ShowNews]), Flow::default());
        let missed = run(&Flow::default(), &[Action::Missed("0.5.0".into())]);
        assert_eq!(missed.missed.as_deref(), Some("0.5.0"));
        assert!(!missed.window_up());
        assert_eq!(run(&missed, &[Action::ToastOver]), Flow::default());
    }
}
