//! Waking a paused Flare from its serve process (rules 1610 and 1611).
//!
//! macOS can pause a whole process when memory runs out: it uses no CPU time and answers nothing, yet its socket still
//! takes connections, which the kernel makes on its own. The serve process (`flare --serve-remote`) runs fresh for each
//! link, so it can see that and help: when the running Flare gave it no answer for [`SILENT_AFTER`], and that process
//! used no CPU time at all meanwhile, it sends SIGCONT, which lets a paused process run on and means nothing to one that
//! runs. Nothing here ever ends, quits or starts a Flare: its sessions are the person's.
//!
//! The viewer drops a link that brings nothing after 10 to 15 s, so the serve process stays after its link closed until
//! it has seen the silence out (about 35 s at most), headless and with its stdio gone.
//!
//! The decision ([`outage`]) is pure over a [`Host`] (a test fakes one, its clock too). The real one is macOS only:
//! Windows resumes nothing, and Flare has no control channel on other systems.

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Instant;

/// Whether the running Flare owes the serve process an answer, and since when.
#[derive(Default)]
pub struct Heard {
    st: Mutex<HeardState>,
    changed: Condvar,
}

#[derive(Default)]
struct HeardState {
    /// The first thing asked since the last answer.
    waiting_since: Option<Instant>,
    /// The link closed: nothing more is asked.
    closed: bool,
}

impl Heard {
    fn lk(&self) -> MutexGuard<'_, HeardState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The running Flare is asked something now.
    pub fn asked(&self) {
        let mut st = self.lk();
        if st.waiting_since.is_none() {
            st.waiting_since = Some(Instant::now());
            drop(st);
            self.changed.notify_all();
        }
    }

    /// It answered (anything), or it is not running at all: no silence to see out.
    pub fn answered(&self) {
        self.lk().waiting_since = None;
        self.changed.notify_all();
    }

    /// The link closed.
    pub fn close(&self) {
        self.lk().closed = true;
        self.changed.notify_all();
    }

    #[cfg(test)]
    pub fn waits(&self) -> bool {
        self.lk().waiting_since.is_some()
    }
}

#[cfg(any(target_os = "macos", test))]
pub use watch::*;

#[cfg(any(target_os = "macos", test))]
mod watch {
    use super::*;
    use std::io::{Read, Seek, Write};
    use std::path::Path;
    use std::time::Duration;

    /// How long the running Flare may owe an answer before it is looked at.
    pub const LOOK_AFTER: Duration = Duration::from_secs(5);
    /// How long it must have answered nothing before it is woken.
    pub const SILENT_AFTER: Duration = Duration::from_secs(30);
    /// The least time between the two readings of its CPU time.
    pub const READ_GAP: Duration = Duration::from_secs(5);
    /// The least time between two wakes of one Flare, whichever serve process sends them.
    pub const WAKE_GAP: Duration = Duration::from_secs(60);

    /// The waits of a watch (the tests shorten them).
    #[derive(Clone, Copy, Debug)]
    pub struct Times {
        pub look_after: Duration,
        pub silent_after: Duration,
        pub read_gap: Duration,
    }

    impl Default for Times {
        fn default() -> Self {
            Self {
                look_after: LOOK_AFTER,
                silent_after: SILENT_AFTER,
                read_gap: READ_GAP,
            }
        }
    }

    /// The process that serves the channel, and the CPU time it has used. The start time names one process for good.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Reading {
        pub pid: u32,
        pub start_us: u64,
        pub cpu: u64,
    }

    /// What a question of its own came to.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Answer {
        Answered,
        Silent,
        /// Nobody serves the channel.
        Gone,
    }

    /// The running Flare as the serve process can see it. BLOCKING: the watch's own thread.
    pub trait Host {
        /// Asks it something on a connection of its own and waits `wait` at most.
        fn answers(&self, wait: Duration) -> Answer;
        /// The process of this user at the other end of the channel; None when that cannot be told.
        fn reading(&self) -> Option<Reading>;
        /// Takes the one wake a minute may have, for every serve process of this Flare together.
        fn take_turn(&self) -> bool;
        /// SIGCONT to that process, checked once more to be the same one.
        fn resume(&self, r: &Reading) -> bool;
        fn sleep(&self, d: Duration); // sync-ok: the watch's own thread
    }

    /// How a silence ended.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Outcome {
        /// It answered after all.
        Answered,
        /// Nobody serves the channel any more.
        Gone,
        /// Who serves it could not be told, or changed meanwhile: nothing was sent.
        Unknown,
        /// Its CPU time moved: it runs and is only busy.
        Busy,
        /// It was woken less than a minute ago.
        TooSoon,
        /// SIGCONT was sent.
        Resumed,
        /// SIGCONT could not be sent.
        Refused,
    }

    impl Outcome {
        /// The word of the diagnostics line.
        #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
        pub fn word(self) -> &'static str {
            match self {
                Outcome::Answered => "answered",
                Outcome::Gone => "gone",
                Outcome::Unknown => "unknown",
                Outcome::Busy => "busy",
                Outcome::TooSoon => "too-soon",
                Outcome::Resumed => "resumed",
                Outcome::Refused => "refused",
            }
        }
    }

    /// Sees a silence out that has lasted `silent` so far: one more question, held open until the silence is long enough
    /// (a Flare that answers it, even late, is left alone), between two readings of the process. Only the same process
    /// whose CPU time did not move at all is woken, and only when no one woke it in the last minute.
    pub fn outage(host: &dyn Host, silent: Duration, t: &Times) -> Outcome {
        let first = host.reading();
        match host.answers(t.silent_after.saturating_sub(silent).max(t.read_gap)) {
            Answer::Answered => return Outcome::Answered,
            Answer::Gone => return Outcome::Gone,
            Answer::Silent => {}
        }
        let (Some(a), Some(b)) = (first, host.reading()) else {
            return Outcome::Unknown;
        };
        if (a.pid, a.start_us) != (b.pid, b.start_us) {
            return Outcome::Unknown;
        }
        if a.cpu != b.cpu {
            return Outcome::Busy;
        }
        if !host.take_turn() {
            return Outcome::TooSoon;
        }
        if host.resume(&b) {
            Outcome::Resumed
        } else {
            Outcome::Refused
        }
    }

    /// The watch of one serve process, until its link closed and no silence is left to see out. `said` hears each
    /// outcome and how long the silence had lasted.
    pub fn watch(heard: &Heard, host: &dyn Host, t: &Times, said: &dyn Fn(Outcome, Duration)) {
        loop {
            let since = {
                let mut st = heard.lk();
                loop {
                    let wait = match (st.waiting_since, st.closed) {
                        (None, true) => return,
                        (Some(s), true) => break s,
                        (Some(s), false) => {
                            let left = t.look_after.saturating_sub(s.elapsed());
                            if left.is_zero() {
                                break s;
                            }
                            left
                        }
                        (None, false) => Duration::from_secs(3600),
                    };
                    st = heard
                        .changed
                        .wait_timeout(st, wait) // sync-ok: the serve process's watch thread
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
            };
            let outcome = outage(host, since.elapsed(), t);
            said(outcome, since.elapsed());
            let mut st = heard.lk();
            if st.closed {
                return;
            }
            match outcome {
                Outcome::Answered | Outcome::Gone => st.waiting_since = None,
                // Still silent, as far as is known: a new silence from now, seen out in turn.
                _ => st.waiting_since = Some(Instant::now()),
            }
            drop(st);
            if outcome == Outcome::Unknown {
                host.sleep(t.read_gap); // sync-ok: the watch's own thread
            }
        }
    }

    /// Takes the wake of this minute in the file `path` (epoch seconds of the last one), under its lock: of several
    /// serve processes (one for each remote tab) one gets it. A time in the future (the clock was set back) is no wake.
    pub fn take_turn_in(path: &Path, now_s: u64) -> bool {
        let mut o = std::fs::OpenOptions::new(); // sync-ok: the watch's own thread
        o.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        // sync-ok: the serve process's watch thread, a few bytes of a local file
        let Ok(mut f) = o.open(path) else {
            return false;
        };
        if f.try_lock().is_err() {
            return false;
        }
        let mut text = String::new();
        let _ = (&mut f).take(32).read_to_string(&mut text); // sync-ok: the watch's own thread
        if let Ok(last) = text.trim().parse::<u64>()
            && last <= now_s
            && now_s - last < WAKE_GAP.as_secs()
        {
            return false;
        }
        f.set_len(0)
            .and_then(|()| f.rewind())
            .and_then(|()| f.write_all(now_s.to_string().as_bytes()))
            .is_ok()
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    /// The Flare that serves the control socket `pipe`.
    pub struct SocketHost {
        pub pipe: String,
    }

    /// The process `by` names, if it is this user's and the one that was meant.
    fn read(by: flare_ctl::pipe::ServedBy) -> Option<Reading> {
        let st = flare_proc::stat(by.pid)?;
        let start_us = st.start_us?;
        let same = st.uid == flare_proc::own_uid()
            && by.pid != std::process::id()
            && by.by_us.is_none_or(|at| start_us <= at);
        if !same {
            return None;
        }
        Some(Reading {
            pid: by.pid,
            start_us,
            cpu: flare_proc::cpu_ticks(by.pid)?,
        })
    }

    impl Host for SocketHost {
        fn answers(&self, wait: Duration) -> Answer {
            use flare_ctl::{ClientError, HelloParams};
            let t = Instant::now();
            let mut c = match flare_ctl::connect(&self.pipe, wait) {
                Ok(c) => c,
                // Its backlog is full and stayed so: as silent as one that takes the connection and says nothing.
                Err(ClientError::Timeout) => return Answer::Silent,
                Err(_) => return Answer::Gone,
            };
            let asked = c.hello(
                &HelloParams {
                    client: crate::serve_remote::BRIDGE_CLIENT.into(),
                    version: crate::app_facts::version().into(),
                    no_events: true,
                    ..HelloParams::default()
                },
                wait.saturating_sub(t.elapsed()),
            );
            match asked {
                Ok(_) | Err(ClientError::Remote(_)) => Answer::Answered,
                Err(ClientError::Timeout) => Answer::Silent,
                Err(_) => Answer::Gone,
            }
        }

        fn reading(&self) -> Option<Reading> {
            read(flare_ctl::pipe::served_by(&self.pipe)?)
        }

        fn take_turn(&self) -> bool {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            take_turn_in(Path::new(&format!("{}.wake", self.pipe)), now)
        }

        fn resume(&self, r: &Reading) -> bool {
            let same = flare_proc::stat(r.pid)
                .is_some_and(|s| s.start_us == Some(r.start_us) && s.uid == flare_proc::own_uid());
            same && flare_proc::signal(r.pid, flare_proc::Signal::Cont)
        }

        fn sleep(&self, d: Duration) {
            std::thread::sleep(d); // sync-ok: the serve process's watch thread
        }
    }

    /// One line in the profile's diagnostics log. This process never rotates the file: the running Flare does.
    fn log_outcome(profile: &Path, o: Outcome, silent: Duration) {
        log::info!(
            "serve-remote: the Flare here was silent for {} s: {}",
            silent.as_secs(),
            o.word()
        );
        if o == Outcome::Answered {
            return;
        }
        let dir = crate::startup::logs_dir_of(profile);
        if !dir.is_dir() {
            return;
        }
        let mut opts = flare_diag::writer::DiagLogOptions::new(dir);
        opts.max_bytes = u64::MAX / 4;
        let log = flare_diag::writer::DiagLog::start(opts);
        let mut f = serde_json::Map::new();
        f.insert("what".into(), o.word().into());
        f.insert("silentMs".into(), (silent.as_millis() as u64).into());
        log.write("app", "host-wake", f);
        log.close();
    }

    /// Starts the watch of this serve process. None when its thread could not be started: the link serves as before.
    pub fn start(
        heard: std::sync::Arc<Heard>,
        pipe: String,
        profile: PathBuf,
    ) -> Option<std::thread::JoinHandle<()>> {
        std::thread::Builder::new()
            .name("flare-host-wake".into())
            .spawn(move || {
                watch(
                    &heard,
                    &SocketHost { pipe },
                    &Times::default(),
                    &|o, silent| log_outcome(&profile, o, silent),
                );
            })
            .ok()
    }
}

#[cfg(target_os = "macos")]
pub use mac::start;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    /// A host whose clock moves only by waiting.
    struct Fake {
        clock: Cell<Duration>,
        /// When it answers a question, if ever.
        answers_at: Option<Duration>,
        gone: bool,
        readings: RefCell<Vec<Option<Reading>>>,
        turn: bool,
        resumed: RefCell<Vec<u32>>,
    }

    fn r(pid: u32, start_us: u64, cpu: u64) -> Option<Reading> {
        Some(Reading { pid, start_us, cpu })
    }

    fn fake(first: Option<Reading>, second: Option<Reading>) -> Fake {
        Fake {
            clock: Cell::new(Duration::ZERO),
            answers_at: None,
            gone: false,
            readings: RefCell::new(vec![second, first]),
            turn: true,
            resumed: RefCell::default(),
        }
    }

    impl Host for Fake {
        fn answers(&self, wait: Duration) -> Answer {
            if self.gone {
                return Answer::Gone;
            }
            let end = self.clock.get() + wait;
            if let Some(at) = self.answers_at.filter(|at| *at <= end) {
                self.clock.set(at);
                return Answer::Answered;
            }
            self.clock.set(end);
            Answer::Silent
        }
        fn reading(&self) -> Option<Reading> {
            self.readings.borrow_mut().pop().flatten()
        }
        fn take_turn(&self) -> bool {
            self.turn
        }
        fn resume(&self, r: &Reading) -> bool {
            self.resumed.borrow_mut().push(r.pid);
            true
        }
        fn sleep(&self, d: Duration) {
            self.clock.set(self.clock.get() + d);
        }
    }

    const SO_FAR: Duration = Duration::from_secs(5);

    /// Rule 1610: thirty silent seconds and not one tick of CPU time: SIGCONT, once, and not before.
    #[test]
    fn a_host_silent_for_thirty_seconds_that_used_no_cpu_time_is_resumed() {
        let h = fake(r(7, 1, 500), r(7, 1, 500));
        assert_eq!(outage(&h, SO_FAR, &Times::default()), Outcome::Resumed);
        assert_eq!(*h.resumed.borrow(), [7]);
        assert_eq!(h.clock.get() + SO_FAR, SILENT_AFTER);
        // A silence that was long already still gets two readings some seconds apart.
        let h = fake(r(7, 1, 500), r(7, 1, 500));
        assert_eq!(
            outage(&h, Duration::from_secs(90), &Times::default()),
            Outcome::Resumed
        );
        assert_eq!(h.clock.get(), READ_GAP);
    }

    /// Rule 1610: one that answers late, runs (its CPU time moves) or is gone is left alone.
    #[test]
    fn a_host_that_answers_late_or_is_only_busy_gets_no_signal() {
        let mut h = fake(r(7, 1, 500), r(7, 1, 500));
        h.answers_at = Some(Duration::from_secs(24));
        assert_eq!(outage(&h, SO_FAR, &Times::default()), Outcome::Answered);
        assert!(h.resumed.borrow().is_empty());
        let h = fake(r(7, 1, 500), r(7, 1, 501));
        assert_eq!(outage(&h, SO_FAR, &Times::default()), Outcome::Busy);
        assert!(h.resumed.borrow().is_empty());
        let mut h = fake(r(7, 1, 500), r(7, 1, 500));
        h.gone = true;
        assert_eq!(outage(&h, SO_FAR, &Times::default()), Outcome::Gone);
        assert!(h.resumed.borrow().is_empty());
    }

    /// Rule 1611: a process that cannot be told, or is another one by the second reading (a pid used again), gets no
    /// signal; nor does one that was woken in the last minute.
    #[test]
    fn only_the_same_known_process_is_resumed_and_once_a_minute() {
        for (a, b) in [
            (None, r(7, 1, 5)),
            (r(7, 1, 5), None),
            (r(7, 1, 5), r(8, 1, 5)),
            (r(7, 1, 5), r(7, 2, 5)),
        ] {
            let h = fake(a, b);
            assert_eq!(outage(&h, SO_FAR, &Times::default()), Outcome::Unknown);
            assert!(h.resumed.borrow().is_empty());
        }
        let mut h = fake(r(7, 1, 5), r(7, 1, 5));
        h.turn = false;
        assert_eq!(outage(&h, SO_FAR, &Times::default()), Outcome::TooSoon);
        assert!(h.resumed.borrow().is_empty());
    }

    #[test]
    fn the_wake_of_a_minute_goes_to_one_serve_process() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.sock.wake");
        assert!(take_turn_in(&p, 1000));
        assert!(!take_turn_in(&p, 1000));
        assert!(!take_turn_in(&p, 1059));
        assert!(take_turn_in(&p, 1060));
        assert!(take_turn_in(&p, 500), "the clock was set back");
        // Another serve process is at it now.
        let held = std::fs::File::open(&p).unwrap();
        held.lock().unwrap();
        assert!(!take_turn_in(&p, 9000));
        drop(held);
        // Damaged: as no wake yet.
        std::fs::write(&p, "x").unwrap();
        assert!(take_turn_in(&p, 9000));
    }

    /// The watch ends with the link when nothing is owed, and sees a silence out after the link closed.
    #[test]
    fn the_watch_outlives_its_link_only_to_see_a_silence_out() {
        let said: RefCell<Vec<Outcome>> = RefCell::default();
        let note = |o: Outcome, _: Duration| said.borrow_mut().push(o);
        let heard = Heard::default();
        heard.asked();
        heard.answered();
        heard.close();
        let h = fake(r(7, 1, 5), r(7, 1, 5));
        watch(&heard, &h, &Times::default(), &note);
        assert!(said.borrow().is_empty());
        let heard = Heard::default();
        heard.asked();
        heard.close();
        watch(&heard, &h, &Times::default(), &note);
        assert_eq!(*said.borrow(), [Outcome::Resumed]);
    }

    /// The wake on a real paused process: a child of this test serves a control socket of its own and is stopped with
    /// SIGSTOP. The socket still takes the connection (the kernel's doing), the peer's pid is the child's, and the watch
    /// resumes it; then once more with the backlog full, where only the lock file names the process.
    #[cfg(target_os = "macos")]
    mod real {
        use super::super::mac::SocketHost;
        use super::*;
        use std::os::unix::net::UnixStream;

        const CHILD: &str = "FLARE_TEST_WAKE_SOCKET";

        /// The child's side: serves the socket the parent named until it is killed. No test on its own.
        #[test]
        fn serve_child() {
            let Ok(name) = std::env::var(CHILD) else {
                return;
            };
            let d = crate::serve_remote::BridgeDispatcher::<flare_ctl::PipeEnd>::new(
                Box::new(|| Err(flare_ctl::ClientError::Closed)),
                Box::new(|| None),
            );
            let _s = flare_ctl::Server::start(
                &name,
                flare_ctl::ServerConfig::default(),
                std::sync::Arc::new(d),
            )
            .unwrap();
            std::thread::sleep(Duration::from_secs(120));
        }

        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        fn quick() -> Times {
            Times {
                look_after: Duration::from_millis(100),
                silent_after: Duration::from_secs(2),
                read_gap: Duration::from_secs(1),
            }
        }

        fn stop(c: &Child, host: &SocketHost) {
            let pid = libc::pid_t::try_from(c.0.id()).unwrap();
            // SAFETY: a signal to this test's own child.
            assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
            // A loaded runner may take a while to stop it: it is stopped once its CPU time holds still.
            let cpu = || host.reading().map(|r| r.cpu);
            let t = Instant::now();
            let mut last = cpu();
            loop {
                std::thread::sleep(Duration::from_millis(200));
                let now = cpu();
                if now.is_some() && now == last {
                    return;
                }
                assert!(t.elapsed() < Duration::from_secs(10), "the child stops");
                last = now;
            }
        }

        #[test]
        fn a_stopped_child_is_found_by_its_socket_and_resumed_even_with_a_full_backlog() {
            let dir = tempfile::tempdir().unwrap();
            // A folder the server makes itself: a temp folder is open to others (0755), and it takes none of those.
            let name = dir.path().join("s").join("w.sock");
            let name = name.to_string_lossy().into_owned();
            let child = Child(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "host_wake::tests::real::serve_child",
                        "--nocapture",
                    ])
                    .env(CHILD, &name)
                    .stdout(std::process::Stdio::null())
                    .spawn()
                    .unwrap(),
            );
            let host = SocketHost { pipe: name.clone() };
            let t = Instant::now();
            while host.answers(Duration::from_secs(1)) != Answer::Answered {
                assert!(t.elapsed() < Duration::from_secs(20), "the child serves");
                std::thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(outage(&host, Duration::ZERO, &quick()), Outcome::Answered);

            stop(&child, &host);
            assert_eq!(host.reading().map(|r| r.pid), Some(child.0.id()));
            assert_eq!(outage(&host, Duration::ZERO, &quick()), Outcome::Resumed);
            assert_eq!(
                host.answers(Duration::from_secs(10)),
                Answer::Answered,
                "it runs on"
            );

            // Stopped again, and its backlog filled until a connect is refused: there is no peer to ask.
            stop(&child, &host);
            let mut queued = Vec::new();
            while let Ok(s) = UnixStream::connect(&name) {
                queued.push(s);
                assert!(queued.len() < 5000, "the backlog never filled");
            }
            assert_eq!(host.reading().map(|r| r.pid), Some(child.0.id()));
            let starter = crate::hidden_start::SystemStarter {
                pipe: Some(name.clone()),
                user_data_dir: None,
                e2e: true,
                hidden: true,
            };
            assert!(
                crate::hidden_start::Starter::running(&starter),
                "rule 1612: a Flare that takes no connection is still running"
            );
            // Woken a moment ago: not again this minute.
            assert_eq!(outage(&host, Duration::ZERO, &quick()), Outcome::TooSoon);
            std::fs::remove_file(format!("{name}.wake")).unwrap();
            assert_eq!(outage(&host, Duration::ZERO, &quick()), Outcome::Resumed);
            drop(queued);
            assert_eq!(host.answers(Duration::from_secs(10)), Answer::Answered);
        }
    }
}
