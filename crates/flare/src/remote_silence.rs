//! A remote machine that stopped answering (rules 1613 to 1615).
//!
//! Every remote tab has a link worker of its own, and each one may be stuck in a call or a connect for up to a minute
//! and a half, so none of them can say in time that its host went silent. One watch does it for all of them: a thread
//! that looks once a second while any remote tab has a link, and ends with the last one. It counts the answers of each
//! machine's Flare (all its tabs together) and knows three moments ([`News`]): no answer for [`SILENT_AFTER`], still
//! none after [`TELL_AFTER`], and the first answer after a silence.
//!
//! An answer is the host's Flare's own ([`is_answer`]). Its serve process answers the link's hello by itself and says
//! `unavailable` or `timeout` for a Flare that gives it nothing, so those are no answers: that is how a paused host looks.
//!
//! The count ([`Silence`]) is pure over a clock. It adds up the time this machine was awake and running: a look that
//! comes long after the last one (a sleep, a stalled PC) starts the count over, with a minute's time for the links to
//! come back.

use flare_ctl::code;
use flare_term::remote_pty::{RemoteIo, RemoteLive};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::remote_link::{LinkError, Wake};

/// No answer for this long: the machine is not responding.
pub const SILENT_AFTER: Duration = Duration::from_secs(30);
/// No answer for this long: one notification.
pub const TELL_AFTER: Duration = Duration::from_secs(5 * 60);
/// Between two looks.
pub const LOOK_EVERY: Duration = Duration::from_secs(1);
/// Two looks further apart than this: the PC slept or stood still.
const SLEPT: Duration = Duration::from_secs(5);
/// More time before the count starts after that: the links find out that they broke, and the network comes back.
const AFTER_SLEEP: Duration = Duration::from_secs(30);

/// The times of a watch (the tests shorten them).
#[derive(Clone, Copy, Debug)]
pub struct Times {
    pub look_every: Duration,
    pub silent_after: Duration,
    pub tell_after: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            look_every: LOOK_EVERY,
            silent_after: SILENT_AFTER,
            tell_after: TELL_AFTER,
        }
    }
}

/// The host's Flare itself says `unavailable` with these words (an older one too): it answers, so it is not silent. Any
/// other `unavailable` is its serve process's, for a Flare that gives it nothing.
pub const NO_SHELL: &str = "that tab's shell is not running";
pub const RESTORING: &str = "this Flare is still restoring its tabs";

/// Pure: whether a call's outcome is an answer of the host's Flare itself, and not of its serve process.
pub fn is_answer(r: &Result<Value, LinkError>) -> bool {
    match r {
        Ok(_) => true,
        Err(LinkError::Refused(e)) => match e.code.as_str() {
            code::UNAVAILABLE => [NO_SHELL, RESTORING].contains(&e.message.as_str()),
            code::TIMEOUT | code::HOST_NOT_READY => false,
            _ => true,
        },
        Err(LinkError::Down(_)) => false,
    }
}

/// What a look found out about a machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    Silent,
    /// Still silent after a longer time: worth one notification.
    Tell,
    Back,
}

/// One machine's silence.
#[derive(Debug, Default)]
struct Machine {
    /// The number of its answers at the last look.
    answers: u64,
    /// How long it has been silent.
    quiet: Duration,
    /// More silence to let pass first (after a sleep).
    grace: Duration,
    silent: bool,
    told: bool,
}

/// The silences of all machines.
#[derive(Debug, Default)]
pub struct Silence {
    /// The last look: the monotonic clock and the wall clock (one of the two stands still in a sleep on some systems).
    last: Option<(Duration, Duration)>,
    machines: HashMap<String, Machine>,
}

impl Silence {
    /// One look at `now` (monotonic) and `wall`, with each machine's number of answers so far. A machine no longer named
    /// is forgotten.
    pub fn look(
        &mut self,
        now: Duration,
        wall: Duration,
        answers: &[(String, u64)],
        t: &Times,
    ) -> Vec<(String, News)> {
        let since = self.last.map_or(Duration::ZERO, |(n, w)| {
            now.saturating_sub(n).max(wall.saturating_sub(w))
        });
        self.last = Some((now, wall));
        let slept = since > SLEPT.max(t.look_every * 4);
        self.machines
            .retain(|m, _| answers.iter().any(|(a, _)| a == m));
        let mut out = Vec::new();
        for (name, count) in answers {
            let Some(m) = self.machines.get_mut(name) else {
                // A machine looked at for the first time: its count starts now.
                let m = Machine {
                    answers: *count,
                    ..Machine::default()
                };
                self.machines.insert(name.clone(), m);
                continue;
            };
            if m.answers != *count {
                let was = m.silent;
                *m = Machine {
                    answers: *count,
                    ..Machine::default()
                };
                if was {
                    out.push((name.clone(), News::Back));
                }
                continue;
            }
            if slept {
                if !m.silent {
                    m.quiet = Duration::ZERO;
                    m.grace = AFTER_SLEEP;
                }
                continue;
            }
            let passed = since.min(t.look_every * 2);
            let waited = passed.min(m.grace);
            m.grace -= waited;
            m.quiet += passed - waited;
            if !m.silent && m.quiet >= t.silent_after {
                m.silent = true;
                out.push((name.clone(), News::Silent));
            }
            // Only a machine that answered in this run: one that was off when Flare started is no news.
            if m.silent && !m.told && m.quiet >= t.tell_after {
                m.told = true;
                if m.answers > 0 {
                    out.push((name.clone(), News::Tell));
                }
            }
        }
        out
    }
}

/// The line a remote tab shows while its machine does not answer (rule 1613).
pub fn silent_line(machine: &str) -> String {
    format!("{machine} is not responding. This tab goes on when it answers.")
}

/// One remote tab in the watch.
struct Tab {
    id: u64,
    machine: String,
    live: RemoteLive,
    io: Arc<RemoteIo>,
}

#[derive(Default)]
struct Board {
    tabs: Vec<Tab>,
    /// Each machine's answers, counted by its tabs' links.
    answers: HashMap<String, Arc<AtomicU64>>,
    next: u64,
    /// The watch's thread runs.
    running: bool,
}

/// The watch over every remote tab of this Flare.
pub struct Watch {
    board: Mutex<Board>,
    times: Times,
    wake: Option<Wake>,
}

/// A remote tab's place in the watch, taken back when its link worker ends.
pub struct Seat {
    watch: Arc<Watch>,
    id: u64,
    answers: Arc<AtomicU64>,
}

impl Seat {
    /// Where the tab's link counts the answers it gets.
    pub fn answers(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.answers)
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.watch.lk().tabs.retain(|t| t.id != self.id);
    }
}

impl Watch {
    pub fn new(times: Times, wake: Option<Wake>) -> Arc<Self> {
        Arc::new(Self {
            board: Mutex::default(),
            times,
            wake,
        })
    }

    fn lk(&self) -> MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A remote tab's link starts: the watch runs from now at the latest.
    pub fn join(self: &Arc<Self>, machine: &str, live: &RemoteLive, io: &Arc<RemoteIo>) -> Seat {
        let mut b = self.lk();
        b.next += 1;
        let id = b.next;
        b.tabs.push(Tab {
            id,
            machine: machine.to_string(),
            live: live.clone(),
            io: Arc::clone(io),
        });
        let answers = Arc::clone(b.answers.entry(machine.to_string()).or_default());
        if !b.running {
            let w = Arc::clone(self);
            let spawned = std::thread::Builder::new()
                .name("flare-remote-silence".into())
                .spawn(move || w.run());
            match spawned {
                Ok(_) => b.running = true,
                Err(e) => log::warn!("could not watch the remote machines: {e}"),
            }
        }
        drop(b);
        Seat {
            watch: Arc::clone(self),
            id,
            answers,
        }
    }

    fn run(&self) {
        let start = Instant::now();
        let mut silence = Silence::default();
        loop {
            std::thread::sleep(self.times.look_every); // sync-ok: the watch's own thread
            let wall = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            if !self.look(&mut silence, start.elapsed(), wall) {
                return;
            }
        }
    }

    /// One look, and what it found handed to the tabs. False when no tab is left: the watch ends.
    fn look(&self, silence: &mut Silence, now: Duration, wall: Duration) -> bool {
        let mut b = self.lk();
        if b.tabs.is_empty() {
            b.running = false;
            return false;
        }
        let answers: Vec<(String, u64)> = b
            .answers
            .iter()
            .filter(|(m, _)| b.tabs.iter().any(|t| &t.machine == *m))
            .map(|(m, n)| (m.clone(), n.load(Ordering::SeqCst)))
            .collect();
        let news = silence.look(now, wall, &answers, &self.times);
        for (m, n) in &news {
            log::info!("remote machine {m}: {n:?}");
            if *n == News::Tell
                && let Some(t) = b.tabs.iter().find(|t| &t.machine == m)
            {
                t.live.tell_silence();
            }
        }
        // Every tab of the machine, one opened in the middle of the silence too.
        let mut changed = !news.is_empty();
        for t in &b.tabs {
            let silent = silence.machines.get(&t.machine).is_some_and(|m| m.silent);
            if t.live.set_silent(silent) {
                changed = true;
                if silent {
                    // The flag first: the window takes the old marks down before it hears of this output.
                    t.io.try_push_output(
                        format!("\r\n\x1b[31m{}\x1b[0m\r\n", silent_line(&t.machine)).as_bytes(),
                    );
                    t.live.want_redraw();
                }
            }
        }
        drop(b);
        if changed && let Some(w) = &self.wake {
            w();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_ctl::CtlError;

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    /// A clock of whole seconds and one machine's answers.
    struct Run {
        silence: Silence,
        now: u64,
        answers: u64,
    }

    impl Run {
        fn new() -> Run {
            let mut r = Run {
                silence: Silence::default(),
                now: 1000,
                answers: 1,
            };
            assert!(r.step(0).is_empty());
            r
        }

        /// A look `after` seconds on.
        fn step(&mut self, after: u64) -> Vec<News> {
            self.now += after;
            let a = [("mac".to_string(), self.answers)];
            self.silence
                .look(s(self.now), s(self.now), &a, &Times::default())
                .into_iter()
                .map(|(_, n)| n)
                .collect()
        }

        /// A look each second for `secs` seconds: the news with the second it came at.
        fn pass(&mut self, secs: u64) -> Vec<(u64, News)> {
            (1..=secs)
                .flat_map(|i| self.step(1).into_iter().map(move |n| (i, n)))
                .collect()
        }
    }

    /// Rules 1613 to 1615: silent at 30 s, one notification at five minutes however long it lasts, back at the first
    /// answer, and the next outage is a new one.
    #[test]
    fn a_silence_is_said_at_thirty_seconds_told_once_and_ends_with_an_answer() {
        let mut r = Run::new();
        assert_eq!(r.pass(3600), [(30, News::Silent), (300, News::Tell)]);
        r.answers += 1;
        assert_eq!(r.pass(5), [(1, News::Back)]);
        assert_eq!(r.pass(400), [(26, News::Silent), (296, News::Tell)]);
    }

    /// Rule 1613: a hiccup, a reconnect or a few of them in a row are no silence.
    #[test]
    fn an_answer_now_and_then_is_no_silence() {
        let mut r = Run::new();
        for _ in 0..20 {
            assert!(r.pass(28).is_empty());
            r.answers += 1;
        }
    }

    /// Rule 1613: this PC slept or stood still. The time it was away does not count, and the links get time to come back.
    #[test]
    fn a_sleeping_or_stalled_pc_flashes_nothing() {
        let mut r = Run::new();
        assert!(r.pass(29).is_empty());
        assert!(r.step(8 * 3600).is_empty(), "the look after a night");
        assert!(r.pass(59).is_empty());
        assert_eq!(r.pass(1), [(1, News::Silent)], "still silent: said then");
        // Standing still again and again (a PC under heavy load) counts nothing.
        let mut r = Run::new();
        for _ in 0..50 {
            assert!(r.step(9).is_empty());
        }
        // A look that is a little late counts for two at most.
        let mut r = Run::new();
        for _ in 0..14 {
            assert!(r.step(4).is_empty());
        }
        // A sleep only the wall clock saw (a Mac's monotonic clock stands still in it).
        let mut silence = Silence::default();
        let a = [("mac".to_string(), 1)];
        let t = Times::default();
        silence.look(s(1), s(1), &a, &t);
        for i in 2..30 {
            assert!(silence.look(s(i), s(i), &a, &t).is_empty());
        }
        for i in 30..80 {
            assert!(silence.look(s(i), s(i + 9000), &a, &t).is_empty(), "{i}");
        }
    }

    /// A sleep in the middle of a silence ends nothing and tells nothing twice.
    #[test]
    fn a_silence_goes_on_over_a_sleep() {
        let mut r = Run::new();
        assert_eq!(r.pass(60), [(30, News::Silent)]);
        assert!(r.step(5000).is_empty());
        assert_eq!(r.pass(600), [(240, News::Tell)]);
    }

    /// Rule 1614: a machine that never answered in this run is said in its tabs, never notified.
    #[test]
    fn a_machine_that_never_answered_gets_no_notification() {
        let mut r = Run::new();
        r.answers = 0;
        r.silence = Silence::default();
        r.step(0);
        assert_eq!(r.pass(900), [(30, News::Silent)]);
    }

    /// Two machines are two outages; one whose tabs are gone is forgotten.
    #[test]
    fn each_machine_has_its_own_silence() {
        let mut sl = Silence::default();
        let t = Times::default();
        let two = |a: u64, b: u64| [("a".to_string(), a), ("b".to_string(), b)];
        let mut got = Vec::new();
        for i in 0..40 {
            got.extend(sl.look(s(i), s(i), &two(1, i), &t));
        }
        assert_eq!(got, [("a".to_string(), News::Silent)]);
        assert!(
            sl.look(s(40), s(40), &[("b".to_string(), 99)], &t)
                .is_empty()
        );
        assert!(
            sl.look(s(41), s(41), &two(1, 100), &t).is_empty(),
            "a starts over"
        );
    }

    /// Rule 1613: the serve process's own words are no answer of the host's Flare; its refusals are.
    #[test]
    fn only_the_hosts_flare_itself_answers() {
        let refused = |c: &str| Err(LinkError::Refused(CtlError::new(c, "x")));
        assert!(is_answer(&Ok(Value::Null)));
        for c in [
            code::NO_TAB,
            code::BAD_PARAMS,
            code::UNKNOWN_METHOD,
            code::RATE_LIMITED,
        ] {
            assert!(is_answer(&refused(c)), "{c}");
        }
        for c in [code::UNAVAILABLE, code::TIMEOUT, code::HOST_NOT_READY] {
            assert!(!is_answer(&refused(c)), "{c}");
        }
        assert!(!is_answer(&Err(LinkError::Down("ssh ended".into()))));
        // A Flare that has no shell for the tab yet, or still restores its tabs, says so itself.
        for words in [NO_SHELL, RESTORING] {
            let r = Err(LinkError::Refused(CtlError::new(code::UNAVAILABLE, words)));
            assert!(is_answer(&r), "{words}");
        }
    }

    /// Every tab of a silent machine says so once, one of them carries the notification, a tab opened meanwhile says it
    /// too, and the watch ends with the last tab.
    #[test]
    fn every_tab_of_a_silent_machine_is_marked_and_one_is_told() {
        let woken = Arc::new(AtomicU64::new(0));
        let n = Arc::clone(&woken);
        // The looks are this test's own: no thread is started.
        let watch = Arc::new(Watch {
            board: Mutex::new(Board {
                running: true,
                ..Board::default()
            }),
            times: Times::default(),
            wake: Some(Arc::new(move || {
                n.fetch_add(1, Ordering::SeqCst);
            })),
        });
        let tab = || (RemoteLive::default(), RemoteIo::new());
        let (a, b, c) = (tab(), tab(), tab());
        let sa = watch.join("mac", &a.0, &a.1);
        let sb = watch.join("mac", &b.0, &b.1);
        sa.answers().fetch_add(1, Ordering::SeqCst);
        let mut silence = Silence::default();
        let mut at = 0;
        let mut pass = |secs: u64| {
            for _ in 0..secs {
                at += 1;
                assert!(watch.look(&mut silence, s(at), s(at)));
            }
        };
        pass(30);
        assert!(!a.0.take_silence().news && woken.load(Ordering::SeqCst) == 0);
        pass(1);
        assert!(a.0.take_silence().news && b.0.take_silence().news);
        assert_eq!(woken.load(Ordering::SeqCst), 1);
        let sc = watch.join("mac", &c.0, &c.1);
        pass(1);
        assert!(c.0.take_silence().news);
        assert!(!a.0.take_silence().news, "said once");
        pass(600);
        let told = [&a, &b, &c]
            .iter()
            .filter(|t| t.0.take_silence().tell)
            .count();
        assert_eq!(told, 1);
        sb.answers().fetch_add(1, Ordering::SeqCst);
        pass(1);
        for t in [&a, &b, &c] {
            assert!(!t.0.silent());
            assert!(t.0.take_redraw(), "the line is drawn over");
        }
        assert!(!a.0.take_redraw());
        drop((sa, sb, sc));
        assert!(!watch.look(&mut silence, s(9000), s(9000)));
    }
}
