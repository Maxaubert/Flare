//! SessionManager, SessionSink.
//!
//! Every shell is a `Session`: the process, a reader thread, a pump thread (batches output every
//! 8 ms) and a writer thread. A session is born either for a tab or as a warm spare that keeps its
//! banner until a tab adopts it. Nothing here waits on the caller's thread except `spawn` and
//! `prewarm`, which say so.

use crate::batcher::{
    BATCH_MAX_BYTES, BATCH_WINDOW, OutputBatcher, READ_MIN, REDRAW_SETTLE, ReadSizer,
};
use crate::exit_poll::{ExitPoller, PollStep};
use crate::pty::{PtyProcess, PtySpawner, SpawnSpec};
use crate::spare_opening::{OPENING_CURSOR_REPLY, Opening, scan_opening};
use flare_shells::cwd::cd_command;
use flare_shells::env::{CtlEnv, PluginEnv, plugin_key, pty_env};
use flare_shells::first::{FirstStart, with_first};
use flare_shells::list::{ShellDef, shell_by_id};
use flare_shells::resume::{Launch, with_fork, with_resume_switch};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Where a session's output and its exit go. `data` runs under the session's deliver lock, so it
/// must not call back into `flush_output`.
pub trait SessionSink: Send + Sync {
    fn data(&self, id: &str, bytes: Vec<u8>);
    fn exit(&self, id: &str, code: Option<u32>);
}

/// The shells a tab can start. May block (a cold detection): only ever called from a spawn worker.
pub trait ShellSource: Send + Sync {
    fn shells(&self) -> Vec<ShellDef>;
}

/// This process's environment as text. `std::env::vars` panics on a name or value that is not valid Unicode, which one
/// odd variable of the user's is enough for: here only its bad part is replaced, and the variable (PATH may be the
/// one) stays.
pub fn process_env() -> Vec<(String, String)> {
    text_env(std::env::vars_os())
}

fn text_env(vars: impl IntoIterator<Item = (OsString, OsString)>) -> Vec<(String, String)> {
    let text = |s: OsString| s.to_string_lossy().into_owned();
    vars.into_iter().map(|(k, v)| (text(k), text(v))).collect()
}

pub struct RealShells;

impl ShellSource for RealShells {
    fn shells(&self) -> Vec<ShellDef> {
        flare_shells::detect::cached_shells().to_vec()
    }
}

/// Is this plugin folder OUR Claude plugin? The default reads the folder's `plugin.json`, so
/// EVERY manager drops an inherited copy of ours without its caller remembering (rule 109).
#[derive(Clone)]
pub struct IsOurs(pub Arc<dyn Fn(&str) -> bool + Send + Sync>);

impl Default for IsOurs {
    fn default() -> Self {
        IsOurs(Arc::new(flare_agent::plugin::is_our_plugin))
    }
}

impl std::fmt::Debug for IsOurs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IsOurs")
    }
}

#[derive(Clone, Debug)]
pub struct SessionOptions {
    pub resize_retry_delay: Duration,
    pub resize_retries: u32,
    pub batch_window: Duration,
    /// How long a lone chunk that leaves a line half drawn waits for the pty to go quiet (rule 1189).
    pub redraw_settle: Duration,
    pub warm_max: usize,
    pub warm_banner_cap: usize,
    pub exit_grace: Duration,
    pub backlog_max: usize,
    pub is_ours: IsOurs,
    /// The environment a shell inherits; None = the process environment (a test seam).
    pub base_env: Option<Vec<(String, String)>>,
    /// The control channel of this Flare instance: every shell gets its own secret token plus the
    /// pipe name (and the MCP server's path) in its environment. None: no channel (tests, headless).
    pub ctl: Option<CtlInstance>,
    /// Whether the control channel is really serving. None: always (tests, headless). Some: a shell is
    /// told about the channel only while this reads true, so a server that failed to start (the name is
    /// taken by another process) leaves no tab holding a secret that anyone else could be listening for.
    pub ctl_up: Option<Arc<AtomicBool>>,
    /// Leaves the public tab id (`FLARE_TAB_ID`) out of every shell's environment. False for the tabs' own shells; true
    /// for a tab's second shell, which must not pass for the tab.
    pub hide_tab_id: bool,
}

/// What every shell of one Flare instance shares about the control channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CtlInstance {
    /// `\.\pipelare-ctl-...`, per user and profile.
    pub pipe: String,
    /// The process id of this Flare, the one that serves the pipe.
    pub pid: u32,
    /// `flare-mcp.exe` beside `flare.exe`, when present.
    pub mcp_exe: Option<String>,
}

/// What [`SessionManager::agent_env`] gives. It holds the tab's secret, so it has no `Debug`.
pub struct AgentEnv {
    /// All that a shell inherits.
    pub base: Vec<(String, String)>,
    pub is_ours: IsOurs,
    /// The public id of the tab.
    pub tab: String,
    pub ctl: Option<CtlEnv>,
}

/// A fresh secret for a tab: two random UUIDs (the OS random generator), 64 hex digits, well over 128
/// bits. Not derived from anything about the tab, so seeing a tab's id, its folder or its process id
/// tells nothing about it.
pub fn new_ctl_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// The two values every new shell is given: the public id of its tab (`FLARE_TAB_ID`, in hook lines
/// and to Sonara) and the control channel secret (`FLARE_TAB_TOKEN`). Different, independent values.
struct ShellTokens {
    tab_id: String,
    ctl: String,
}

impl ShellTokens {
    fn fresh() -> Self {
        Self {
            tab_id: uuid::Uuid::new_v4().simple().to_string(),
            ctl: new_ctl_token(),
        }
    }
}

/// Compares two secrets without stopping at the first difference.
fn same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            resize_retry_delay: Duration::from_millis(300),
            resize_retries: 5,
            batch_window: BATCH_WINDOW,
            redraw_settle: REDRAW_SETTLE,
            warm_max: 2,
            warm_banner_cap: 65_536,
            exit_grace: Duration::from_millis(100),
            backlog_max: 4 * 1024 * 1024,
            is_ours: IsOurs::default(),
            base_env: None,
            ctl: None,
            ctl_up: None,
            hide_tab_id: false,
        }
    }
}

/// `FLARE_TRACE_KEY=1` logs each hop a key takes (M10 Task 68), one line per hop with microseconds
/// since the first line: key, write, read, deliver, wake. Off: one cached branch.
pub fn trace_key(hop: &str) {
    static ON: std::sync::OnceLock<Option<Instant>> = std::sync::OnceLock::new();
    let on = ON.get_or_init(|| {
        std::env::var("FLARE_TRACE_KEY")
            .ok()
            .filter(|v| v == "1")
            .map(|_| Instant::now())
    });
    if let Some(t0) = on {
        log::info!(target: "flare_key", "{hop} t={}us", t0.elapsed().as_micros());
    }
}

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Where a session's batches go right now.
enum Dest {
    /// A warm spare: the banner is kept (capped) for the tab that adopts it.
    Buffer(Vec<u8>),
    Sink {
        id: String,
        sink: Arc<dyn SessionSink>,
    },
}

struct IoState {
    batcher: OutputBatcher,
    stop: bool,
    last_read: Instant,
}

#[derive(Default)]
struct Threads {
    reader: Option<JoinHandle<()>>,
    pump: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
}

struct Session {
    token: u64,
    tab_token: String,
    /// The secret of the control channel, in this shell's environment as `FLARE_TAB_TOKEN`.
    ctl_token: String,
    def_id: String,
    plugin_key: String,
    pid: u32,
    warm_key: Option<String>,
    banner_cap: usize,
    /// A warm spare that has not yet been asked where its cursor is (rule 231).
    opening: AtomicBool,
    /// Outside Windows, a warm spare's own grid, fed what it prints, so its cursor questions are answered at once as
    /// a tab's would be (rule 1120). None for a tab's shell, for an adopted spare and on Windows.
    grid: Mutex<Option<crate::emulator::Emulator>>,
    killed: AtomicBool,
    exited: AtomicBool,
    proc: Mutex<Option<Box<dyn PtyProcess>>>,
    state: Mutex<IoState>,
    pump_cv: Condvar,
    space_cv: Condvar,
    /// Held while a batch is taken AND handed over, so batches never reorder.
    dest: Mutex<Dest>,
    /// Set (under the manager's `st` lock) once the finisher reported the exit to a sink, so a
    /// spawn that loses the race with a shell dying at birth never registers it.
    reported: AtomicBool,
    /// Set (under `dest`) when the session ended while it was still a warm spare.
    finished: Mutex<Option<Option<u32>>>,
    writer_tx: Mutex<Option<Sender<Vec<u8>>>>,
    /// Bytes sent to the writer thread and not yet written (bounds the queue).
    queued: Arc<AtomicUsize>,
    threads: Mutex<Threads>,
    /// The output tail a remote viewer polls (remote sessions PR 2): set by the first `subscribe_tail`, then fed every
    /// batch after the sink, under `dest` (rule 281). None until someone follows the session.
    tail: Mutex<Option<crate::tail::TailHandle>>,
    /// A remote tab's session (remote sessions PR 3): its pty is a `RemotePty`, its pid is no process of this machine,
    /// and the answers its emulator makes stay here (the host's emulator answers the program).
    remote: bool,
}

/// The most bytes queued for a child that has stopped reading; past it a write is dropped.
pub const WRITE_BACKLOG_MAX: usize = 4 << 20;

/// The most typing kept for a tab whose session is still starting; what comes past it is dropped.
pub const EARLY_TYPING_MAX: usize = 256 * 1024;

/// What the person typed into a tab before its session was there, one entry per write, oldest first. The writes stay
/// apart because a remote tab's pty reads each one as a key, a text or a paste.
#[derive(Default)]
struct EarlyTyping {
    writes: Vec<Vec<u8>>,
    bytes: usize,
    /// Over the cap: everything typed after is dropped too, so what is handed over has no hole in it.
    full: bool,
}

impl EarlyTyping {
    /// Whether `data` was kept.
    fn keep(&mut self, data: &[u8]) -> bool {
        if self.full || self.bytes + data.len() > EARLY_TYPING_MAX {
            if !self.full {
                log::warn!("typing dropped: over the cap for a tab that is still starting");
            }
            self.full = true;
            return false;
        }
        self.bytes += data.len();
        self.writes.push(data.to_vec());
        true
    }
}

/// The longest `drop_warm_under` waits for the shells it ends.
const WARM_GONE_WAIT: Duration = Duration::from_secs(3);

fn append_capped(buf: &mut Vec<u8>, bytes: &[u8], cap: usize) {
    let room = cap.saturating_sub(buf.len());
    buf.extend_from_slice(&bytes[..room.min(bytes.len())]);
}

impl Session {
    /// Takes what the batcher holds (all of it when `force`, else only when due) and hands it over.
    fn deliver(&self, force: bool) {
        let mut dest = lk(&self.dest);
        if self.killed.load(Ordering::SeqCst) {
            return;
        }
        let chunk = {
            let mut st = lk(&self.state);
            if force {
                st.batcher.flush()
            } else {
                st.batcher.take_due(Instant::now())
            }
        };
        self.space_cv.notify_all();
        if let Some(bytes) = chunk {
            trace_key("deliver");
            match &mut *dest {
                Dest::Buffer(buf) => {
                    append_capped(buf, &bytes, self.banner_cap);
                    if cfg!(windows) {
                        self.answer_opening(buf);
                    } else {
                        self.answer_from_grid(&bytes);
                    }
                }
                Dest::Sink { id, sink } => {
                    // The tail is fed after the sink, still under `dest`: the tab sees each batch first and in order,
                    // and the ring's own lock is the only thing the push waits on (rule 281).
                    let tail = lk(&self.tail).clone();
                    match tail {
                        Some(t) => {
                            let copy = bytes.clone();
                            sink.data(id, bytes);
                            t.push(&copy);
                        }
                        None => sink.data(id, bytes),
                    }
                }
            }
        }
    }

    /// A warm spare answers ConPTY's opening cursor question now, and takes it out of the banner so the tab that
    /// adopts the spare does not answer it again (rule 231).
    fn answer_opening(&self, banner: &mut Vec<u8>) {
        if !self.opening.load(Ordering::SeqCst) {
            return;
        }
        match scan_opening(banner) {
            Opening::Wait => {}
            Opening::Over => self.opening.store(false, Ordering::SeqCst),
            Opening::Asked(question) => {
                self.opening.store(false, Ordering::SeqCst);
                banner.drain(question);
                if let Some(tx) = lk(&self.writer_tx).as_ref() {
                    self.queued
                        .fetch_add(OPENING_CURSOR_REPLY.len(), Ordering::SeqCst);
                    if tx.send(OPENING_CURSOR_REPLY.to_vec()).is_err() {
                        self.queued
                            .fetch_sub(OPENING_CURSOR_REPLY.len(), Ordering::SeqCst);
                    }
                }
            }
        }
    }

    /// Outside Windows (rule 1120): a warm spare answers every cursor question it asks at once, from its own grid,
    /// as the tab's would. pwsh asks where its cursor is after drawing its prompt and waits for the answer: left
    /// unanswered until a tab adopts the spare, the typing that came next was read as the answer and garbled (the
    /// Mac E2E's helpPanel), and answered only at adoption, a late answer is read as typing. The opening question
    /// (rule 231) is one of these, answered at the top left as before. Only cursor reports are sent: what else the
    /// grid would answer is taken out of the banner at adoption, as before.
    fn answer_from_grid(&self, bytes: &[u8]) {
        let replies: Vec<Vec<u8>> = {
            let mut grid = lk(&self.grid);
            let Some(g) = grid.as_mut() else { return };
            g.feed(bytes)
                .into_iter()
                .filter_map(|e| match e {
                    crate::emulator::TermEvent::Reply(r) if is_cursor_report(&r) => Some(r),
                    _ => None,
                })
                .collect()
        };
        if replies.is_empty() {
            return;
        }
        if let Some(tx) = lk(&self.writer_tx).as_ref() {
            for r in replies {
                let n = r.len();
                self.queued.fetch_add(n, Ordering::SeqCst);
                if tx.send(r).is_err() {
                    self.queued.fetch_sub(n, Ordering::SeqCst);
                }
            }
        }
    }

    /// Hands input to the writer thread; never blocks.
    fn send_input(&self, data: &[u8]) {
        if let Some(tx) = lk(&self.writer_tx).as_ref() {
            // A child that stopped reading must not make the queue grow without end: past the
            // cap a write is dropped (the first one into an empty queue always goes, so a big
            // paste is not refused).
            let pending = self.queued.load(Ordering::SeqCst);
            if pending > 0 && pending + data.len() > WRITE_BACKLOG_MAX {
                log::warn!("pty {}: write dropped, the child is not reading", self.pid);
                if let Some(hook) = WRITE_DROP_HOOK.get() {
                    hook(self.pid, data.len());
                }
                return;
            }
            self.queued.fetch_add(data.len(), Ordering::SeqCst);
            if tx.send(data.to_vec()).is_err() {
                self.queued.fetch_sub(data.len(), Ordering::SeqCst);
            }
        }
    }

    fn stop_io(&self) {
        lk(&self.state).stop = true;
        self.pump_cv.notify_all();
        self.space_cv.notify_all();
    }

    fn join_threads(&self, which: fn(&mut Threads) -> Option<JoinHandle<()>>) {
        let h = which(&mut lk(&self.threads));
        if let Some(h) = h {
            let _ = h.join(); // sync-ok: a worker thread of the session, ended by closing its pty or channel
        }
    }
}

struct State {
    sessions: HashMap<String, Arc<Session>>,
    pending: HashSet<String>,
    /// Spawns still in flight that were ended before they registered, and how: `true` lets go the quit's way
    /// (`PtyProcess::leave`, a remote tab detaches), `false` kills (a remote tab closes). The first way asked wins, as
    /// in `RemoteIo::leave`.
    killed_pending: HashMap<String, bool>,
    /// The typing of tabs whose start is under way (`keep_typing`). An entry goes with its start: into the session that
    /// start made, or away with a failed or ended one, so a later session never gets it.
    early: HashMap<String, EarlyTyping>,
    desired: HashMap<String, (usize, usize)>,
    /// Oldest first; the key is the lower-cased root.
    warm: Vec<(String, Arc<Session>)>,
}

impl State {
    /// Makes `s` the tab's session and hands it what was typed while it started, before any later write can reach it
    /// (the caller holds the state lock).
    fn register(&mut self, id: &str, s: &Arc<Session>) {
        self.sessions.insert(id.to_string(), Arc::clone(s));
        for data in self.early.remove(id).unwrap_or_default().writes {
            if let Some(tap) = WRITE_TAP.get() {
                tap(id, &data);
            }
            s.send_input(&data);
        }
    }
}

struct Shared {
    spawner: Arc<dyn PtySpawner>,
    shells: Arc<dyn ShellSource>,
    opts: SessionOptions,
    st: Mutex<State>,
    /// Killed shells not yet gone, and spawns or prewarms still in flight.
    dying: Mutex<Counts>,
    dying_cv: Condvar,
    /// Bumped by `kill_all`: a prewarm that started before it must not keep its spare.
    quit_gen: AtomicU64,
    ticks: AtomicU64,
    next_token: AtomicU64,
}

#[derive(Default)]
struct Counts {
    dying: usize,
    starting: usize,
}

pub struct SessionManager {
    sh: Arc<Shared>,
}

/// The agent a new shell starts by itself.
#[derive(Clone, Copy)]
enum AgentStart<'a> {
    None,
    /// A session id or a marker `valid_resume` took.
    Resume(&'a str),
    First(&'a FirstStart),
    /// The session a fork copies; `with_fork` checks it.
    Fork(&'a str),
}

/// Counts a spawn or prewarm in flight, so the quit wait also covers a shell that is still being
/// started when the window closes (it is then killed by the `killed_pending` or `quit_gen` check).
struct StartGuard<'a>(&'a Shared);

impl<'a> StartGuard<'a> {
    fn new(sh: &'a Shared) -> Self {
        lk(&sh.dying).starting += 1;
        Self(sh)
    }
}

impl Drop for StartGuard<'_> {
    fn drop(&mut self) {
        lk(&self.0.dying).starting -= 1;
        self.0.dying_cv.notify_all();
    }
}

/// Removes the id from `pending`, `killed_pending` and `early` on every way out of `spawn`.
struct PendingGuard<'a> {
    sh: &'a Shared,
    id: &'a str,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        let mut st = lk(&self.sh.st);
        st.pending.remove(self.id);
        st.killed_pending.remove(self.id);
        st.early.remove(self.id);
    }
}

fn reader_loop(
    sh: Arc<Shared>,
    s: Arc<Session>,
    mut reader: Box<dyn Read + Send>,
    backlog_max: usize,
) {
    let mut buf = vec![0u8; READ_MIN];
    let mut sizer = ReadSizer::new();
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        sh.ticks.fetch_add(1, Ordering::SeqCst);
        trace_key("read");
        let mut st = lk(&s.state);
        while st.batcher.len() >= backlog_max && !st.stop {
            st = s.space_cv.wait(st).unwrap_or_else(|p| p.into_inner()); // sync-ok: the reader thread throttles a flooding shell
        }
        if st.stop {
            break;
        }
        let was_empty = st.batcher.is_empty();
        let now = Instant::now();
        st.batcher.push(&buf[..n], now);
        st.last_read = now;
        let big = st.batcher.len() >= BATCH_MAX_BYTES;
        // A held lone chunk may be due now that the rest of its redraw came (rule 1189).
        let held = st.batcher.holds_a_half_drawn_line();
        drop(st);
        if was_empty || big || held {
            s.pump_cv.notify_one();
        }
        // Sustained output reads bigger pieces (up to 1 MiB); a short read goes back to 64 KiB. The
        // bytes just read are already in the batcher, so the buffer may change size now.
        sizer.after_read(n);
        if sizer.cap() != buf.len() {
            buf.resize(sizer.cap(), 0);
            if buf.len() == READ_MIN {
                buf.shrink_to_fit();
            }
        }
    }
}

fn pump_loop(s: Arc<Session>) {
    loop {
        {
            let mut st = lk(&s.state);
            loop {
                if st.stop {
                    return;
                }
                match st.batcher.due_in(Instant::now()) {
                    Some(d) if d.is_zero() => break,
                    Some(d) => {
                        st = s
                            .pump_cv
                            .wait_timeout(st, d)
                            .unwrap_or_else(|p| p.into_inner())
                            .0; // sync-ok: the pump thread
                    }
                    None => {
                        st = s.pump_cv.wait(st).unwrap_or_else(|p| p.into_inner()); // sync-ok: the pump thread
                    }
                }
            }
        }
        s.deliver(false);
    }
}

/// Pure (rule 1120): what a tab adopting a warm spare is handed of the spare's kept output. Outside Windows its
/// questions to the terminal are taken out: the spare's own grid answered its cursor questions when they were asked
/// (`answer_from_grid`, the opening one of rule 231 among them), and any other answer given now would come late and
/// be read as typing. Windows hands it over as it was, once the spare has answered the opening question itself
/// (`answer_opening`): ConPTY stands between the shell and Flare there, and the Windows E2E never showed it.
pub(crate) fn banner_for_tab(banner: Vec<u8>) -> Vec<u8> {
    if cfg!(windows) {
        banner
    } else {
        crate::term_query::without_questions(&banner)
    }
}

/// Pure: whether `r` is a cursor position report (`ESC [ row ; col R`).
fn is_cursor_report(r: &[u8]) -> bool {
    let Some(body) = r.strip_prefix(b"\x1b[").and_then(|b| b.strip_suffix(b"R")) else {
        return false;
    };
    let mut parts = body.split(|b| *b == b';');
    let num =
        |p: Option<&[u8]>| p.is_some_and(|p| !p.is_empty() && p.iter().all(u8::is_ascii_digit));
    num(parts.next()) && num(parts.next()) && parts.next().is_none()
}

/// A copy of every write to a shell, for the e2e's evidence (the Mac E2E, rule 1120): set once, under
/// `--e2e` only; the app without it pays one atomic load per write.
pub type WriteTap = fn(&str, &[u8]);
static WRITE_TAP: std::sync::OnceLock<WriteTap> = std::sync::OnceLock::new();

/// Sets the write tap (the first call wins). The tap sees every key typed into a shell: only the e2e glue
/// may set it, under `--e2e`, never a person's app.
pub fn set_write_tap(tap: WriteTap) {
    let _ = WRITE_TAP.set(tap);
}

fn writer_loop(
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    mut w: Box<dyn std::io::Write + Send>,
    queued: Arc<AtomicUsize>,
) {
    // sync-ok: the writer thread of a session, ended by dropping the sender
    while let Ok(bytes) = rx.recv() {
        trace_key("write");
        // The chunk leaves the queue once the pty took it, so a stalled child keeps it counted.
        let n = bytes.len();
        let ok = w.write_all(&bytes).is_ok();
        queued.fetch_sub(n, Ordering::SeqCst);
        if !ok {
            break;
        }
        let _ = w.flush();
    }
}

struct Fresh<'a> {
    spec: &'a SpawnSpec,
    def_id: &'a str,
    plugin_key: String,
    tab_token: String,
    ctl_token: String,
    warm_key: Option<String>,
    dest: Dest,
}

/// The shell id a remote tab's session reports: no shell of this machine.
pub const REMOTE_SHELL_ID: &str = "remote";

/// Starts the process and its three threads. Holds no manager lock while it spawns.
fn launch(sh: &Arc<Shared>, f: Fresh<'_>) -> Result<Arc<Session>, String> {
    let mut proc = sh.spawner.spawn(f.spec)?;
    let pid = proc.pid();
    let reader = proc.take_reader().ok_or("the pty has no reader")?;
    let writer = proc.take_writer().ok_or("the pty has no writer")?;
    let (tx, rx) = channel::<Vec<u8>>();
    let queued = Arc::new(AtomicUsize::new(0));
    let s = Arc::new(Session {
        token: sh.next_token.fetch_add(1, Ordering::SeqCst),
        tab_token: f.tab_token,
        ctl_token: f.ctl_token,
        def_id: f.def_id.to_string(),
        plugin_key: f.plugin_key,
        pid,
        opening: AtomicBool::new(f.warm_key.is_some()),
        grid: Mutex::new((f.warm_key.is_some() && !cfg!(windows)).then(|| {
            crate::emulator::Emulator::new(
                usize::from(f.spec.cols.max(1)),
                usize::from(f.spec.rows.max(1)),
            )
        })),
        warm_key: f.warm_key,
        banner_cap: sh.opts.warm_banner_cap,
        killed: AtomicBool::new(false),
        exited: AtomicBool::new(false),
        reported: AtomicBool::new(false),
        proc: Mutex::new(Some(proc)),
        state: Mutex::new(IoState {
            batcher: OutputBatcher::new(sh.opts.batch_window, BATCH_MAX_BYTES)
                .with_settle(sh.opts.redraw_settle),
            stop: false,
            last_read: Instant::now(),
        }),
        pump_cv: Condvar::new(),
        space_cv: Condvar::new(),
        dest: Mutex::new(f.dest),
        finished: Mutex::new(None),
        writer_tx: Mutex::new(Some(tx)),
        queued: Arc::clone(&queued),
        threads: Mutex::new(Threads::default()),
        tail: Mutex::new(None),
        remote: f.spec.remote.is_some(),
    });
    let spawn_err = |e: std::io::Error| {
        s.stop_io();
        lk(&s.proc).take();
        e.to_string()
    };
    let backlog = sh.opts.backlog_max;
    let (sh2, s2) = (Arc::clone(sh), Arc::clone(&s));
    let reader_h = std::thread::Builder::new()
        .name("flare-pty-read".into())
        .spawn(move || reader_loop(sh2, s2, reader, backlog))
        .map_err(spawn_err)?;
    let s2 = Arc::clone(&s);
    let pump_h = std::thread::Builder::new()
        .name("flare-pty-pump".into())
        .spawn(move || pump_loop(s2))
        .map_err(spawn_err)?;
    let writer_h = std::thread::Builder::new()
        .name("flare-pty-write".into())
        .spawn(move || writer_loop(rx, writer, queued))
        .map_err(spawn_err)?;
    *lk(&s.threads) = Threads {
        reader: Some(reader_h),
        pump: Some(pump_h),
        writer: Some(writer_h),
    };
    let (sh3, s3) = (Arc::clone(sh), Arc::clone(&s));
    let cb: Box<dyn FnOnce(Option<u32>) + Send> = Box::new(move |code| {
        s3.exited.store(true, Ordering::SeqCst);
        let (sh4, s4) = (sh3, Arc::clone(&s3));
        let r = std::thread::Builder::new()
            .name("flare-pty-finish".into())
            .spawn(move || finish(&sh4, &s4, code));
        if let Err(e) = r {
            log::warn!("could not start the finisher thread: {e}");
        }
    });
    if let Some(p) = lk(&s.proc).as_mut() {
        p.on_exit(cb);
    }
    Ok(s)
}

/// The shell exited by itself. ConPTY sends no end-of-file, so wait until the output has been quiet
/// for a moment, close the pty (which ends the reader), flush, and only then report the exit.
fn finish(sh: &Arc<Shared>, s: &Arc<Session>, code: Option<u32>) {
    if let Some(key) = &s.warm_key {
        let mut st = lk(&sh.st);
        if let Some(i) = st
            .warm
            .iter()
            .position(|(k, w)| k == key && w.token == s.token)
        {
            st.warm.remove(i);
        }
    }
    if s.killed.load(Ordering::SeqCst) {
        return;
    }
    let started = Instant::now();
    loop {
        let idle = lk(&s.state).last_read.elapsed();
        if idle >= sh.opts.exit_grace || started.elapsed() >= Duration::from_secs(1) {
            break;
        }
        std::thread::sleep((sh.opts.exit_grace - idle).min(Duration::from_millis(20))); // sync-ok: the finisher thread
    }
    // Take it out first: the guard of a temporary lives to the end of the statement, and closing a
    // pseudo console can linger, so a resize must not wait on the proc lock meanwhile.
    let closing = lk(&s.proc).take();
    drop(closing);
    s.join_threads(|t| t.reader.take());
    s.stop_io();
    s.join_threads(|t| t.pump.take());
    {
        let mut dest = lk(&s.dest);
        if !s.killed.load(Ordering::SeqCst) {
            let rest = lk(&s.state).batcher.flush();
            match &mut *dest {
                Dest::Buffer(buf) => {
                    if let Some(b) = rest {
                        append_capped(buf, &b, s.banner_cap);
                    }
                    *lk(&s.finished) = Some(code);
                }
                Dest::Sink { id, sink } => {
                    if let Some(b) = rest {
                        let tail = lk(&s.tail).clone();
                        let copy = tail.as_ref().map(|_| b.clone());
                        sink.data(id, b);
                        if let (Some(t), Some(c)) = (tail, copy) {
                            t.push(&c);
                        }
                    }
                    sink.exit(id, code);
                    let (id, tok) = (id.clone(), s.token);
                    let mut st = lk(&sh.st);
                    s.reported.store(true, Ordering::SeqCst);
                    if st.sessions.get(&id).is_some_and(|x| x.token == tok) {
                        st.sessions.remove(&id);
                        st.desired.remove(&id);
                    }
                }
            }
        }
    }
    *lk(&s.writer_tx) = None;
    s.join_threads(|t| t.writer.take());
}

/// Told once per stuck kill with the shell's pid and how long the kill had waited, in ms. The host sets
/// it (the diagnostics log's `kill-stuck` crumb); this crate does not know the log.
pub static KILL_STUCK_HOOK: std::sync::OnceLock<fn(u32, u64)> = std::sync::OnceLock::new();

/// Told when a write to a shell is dropped (its child stopped reading) with the shell's pid and the write's
/// length in bytes, never its bytes. The host sets it (the diagnostics log's `pty-write-dropped` crumb).
pub static WRITE_DROP_HOOK: std::sync::OnceLock<fn(u32, usize)> = std::sync::OnceLock::new();

/// Ends a session for good (the death is ours: no flush, no sink calls). Counted in `dying` until
/// the process is gone and its threads are joined.
fn kill_pty(sh: &Arc<Shared>, s: Arc<Session>) {
    end_pty(sh, s, false);
}

/// `kill_pty`, or with `leave` the quit's way: the pty lets go (`PtyProcess::leave`), which for a local shell is the
/// same kill and for a remote tab a detach that leaves the host's session running (rule 288).
fn end_pty(sh: &Arc<Shared>, s: Arc<Session>, leave: bool) {
    if s.killed.swap(true, Ordering::SeqCst) {
        return;
    }
    lk(&sh.dying).dying += 1;
    let sh2 = Arc::clone(sh);
    let s2 = Arc::clone(&s);
    let r = std::thread::Builder::new()
        .name("flare-pty-kill".into())
        .spawn(move || {
            s2.stop_io();
            // ConPTY asks for the cursor (ESC[6n) and the device attributes (ESC[c) at startup and
            // waits for both answers, on close too: a shell killed before they were answered makes
            // the pseudo console linger 1.5 to 3 s, so the quit wait runs out. The shell is dying,
            // so answer both ourselves (measured 2026-10-17: close 3 s -> under 10 ms). Windows only: a
            // macOS pty asks nothing, and the bytes would reach a program that ignores SIGHUP as input.
            // Never for a remote tab: its writer would read the answers as keys, and no pseudo console is waiting.
            #[cfg(windows)]
            if let Some(tx) = lk(&s2.writer_tx).take()
                && !s2.remote
            {
                let _ = tx.send(b"\x1b[1;1R\x1b[?1;2c".to_vec());
            }
            #[cfg(not(windows))]
            drop(lk(&s2.writer_tx).take());
            let proc = lk(&s2.proc).take();
            if let Some(mut p) = proc {
                if leave {
                    p.leave();
                } else {
                    p.kill();
                }
                let t0 = Instant::now();
                let mut poller = ExitPoller::new();
                let mut told = false;
                loop {
                    match poller.step(t0.elapsed(), p.exit_code().is_some()) {
                        PollStep::Done => break,
                        PollStep::Wait(d) => std::thread::sleep(d), // sync-ok: the killer thread
                        PollStep::Stuck(d) => {
                            log::warn!("kill-stuck: pid {} has not exited", s2.pid);
                            if !std::mem::replace(&mut told, true)
                                && let Some(hook) = KILL_STUCK_HOOK.get()
                            {
                                hook(s2.pid, t0.elapsed().as_millis() as u64);
                            }
                            std::thread::sleep(d); // sync-ok: the killer thread
                        }
                    }
                }
                drop(p);
            }
            s2.join_threads(|t| t.reader.take());
            s2.join_threads(|t| t.pump.take());
            s2.join_threads(|t| t.writer.take());
            lk(&sh2.dying).dying -= 1;
            sh2.dying_cv.notify_all();
        });
    if let Err(e) = r {
        log::warn!("could not start the killer thread: {e}");
        lk(&sh.dying).dying -= 1;
        sh.dying_cv.notify_all();
    }
}

impl SessionManager {
    pub fn new(
        spawner: Arc<dyn PtySpawner>,
        shells: Arc<dyn ShellSource>,
        opts: SessionOptions,
    ) -> Arc<Self> {
        Arc::new(Self {
            sh: Arc::new(Shared {
                spawner,
                shells,
                opts,
                st: Mutex::new(State {
                    sessions: HashMap::new(),
                    pending: HashSet::new(),
                    killed_pending: HashMap::new(),
                    early: HashMap::new(),
                    desired: HashMap::new(),
                    warm: Vec::new(),
                }),
                dying: Mutex::new(Counts::default()),
                dying_cv: Condvar::new(),
                ticks: AtomicU64::new(0),
                next_token: AtomicU64::new(1),
                quit_gen: AtomicU64::new(0),
            }),
        })
    }

    fn spec_for(
        &self,
        def: &ShellDef,
        root: &str,
        size: (usize, usize),
        start: AgentStart<'_>,
        plugin: Option<&PluginEnv>,
        tokens: &ShellTokens,
    ) -> Option<SpawnSpec> {
        let (exe, args, vars) = match start {
            AgentStart::First(first) => {
                let l = with_first(def, first)?;
                (def.exe.clone(), l.args, l.env)
            }
            AgentStart::Fork(id) => {
                let Launch { exe, args, env } =
                    with_fork(def, id, plugin.is_some_and(|p| p.account_switch))?;
                (exe, args, env.into_iter().collect())
            }
            AgentStart::Resume(r) => {
                let Launch { exe, args, env } =
                    with_resume_switch(def, r, plugin.is_some_and(|p| p.account_switch));
                (exe, args, env.into_iter().collect())
            }
            AgentStart::None => (def.exe.clone(), def.args.clone(), Vec::new()),
        };
        let from: Vec<(String, String)> = match &self.sh.opts.base_env {
            Some(b) => b.clone(),
            None => process_env(),
        };
        let ctl = self.ctl_env(&tokens.ctl);
        let mut env = pty_env(
            &from,
            Some(def.id.as_str()),
            plugin,
            Some(&*self.sh.opts.is_ours.0),
            (!self.sh.opts.hide_tab_id).then_some(tokens.tab_id.as_str()),
            ctl.as_ref(),
        );
        env.extend(vars);
        // Rule 2218: a tab stopped early must not cost the person Claude's full screen, and the mouse with it.
        env.extend(flare_agent::claude_screen::keep_fullscreen(&env));
        Some(SpawnSpec {
            exe,
            args,
            cwd: root.to_string(),
            env,
            cols: size.0.min(u16::MAX as usize) as u16,
            rows: size.1.min(u16::MAX as usize) as u16,
            remote: None,
        })
    }

    /// What a program with the secret `token` is told about the control channel, while that is served.
    fn ctl_env(&self, token: &str) -> Option<CtlEnv> {
        let o = &self.sh.opts;
        let up = o.ctl_up.as_ref();
        let up = up.is_none_or(|flag| flag.load(Ordering::Acquire));
        o.ctl.as_ref().filter(|_| up).map(|c| CtlEnv {
            tab_token: token.to_string(),
            pipe: c.pipe.clone(),
            pid: c.pid,
            mcp_exe: c.mcp_exe.clone(),
        })
    }

    /// The parts of the environment of the shell that runs in tab `id`, for an agent that Flare starts beside it. None: no
    /// shell runs there yet, so nothing could name the tab. The control channel is that of now, as for a new shell. Any
    /// thread.
    pub fn agent_env(&self, id: &str) -> Option<AgentEnv> {
        let (tab, token) = {
            let st = lk(&self.sh.st);
            let s = st.sessions.get(id).filter(|s| !s.remote)?;
            (s.tab_token.clone(), s.ctl_token.clone())
        };
        Some(AgentEnv {
            base: match &self.sh.opts.base_env {
                Some(b) => b.clone(),
                None => process_env(),
            },
            is_ours: self.sh.opts.is_ours.clone(),
            tab,
            ctl: self.ctl_env(&token),
        })
    }

    fn size_for(st: &State, id: &str) -> (usize, usize) {
        st.desired
            .get(id)
            .or_else(|| st.desired.get(""))
            .copied()
            .unwrap_or((80, 24))
    }

    /// Claims `id` for a spawn that a worker thread will run (`spawn_reserved`): from now a `kill` of the
    /// id is remembered, so a tab closed before the worker gets going starts no hidden shell (review
    /// #32). False when a shell or another spawn already holds the id.
    pub fn reserve(&self, id: &str) -> bool {
        let mut st = lk(&self.sh.st);
        if st.sessions.contains_key(id) || st.pending.contains(id) {
            return false;
        }
        st.pending.insert(id.to_string());
        true
    }

    /// Gives a reservation back when no worker will ever run it.
    pub fn release(&self, id: &str) {
        let mut st = lk(&self.sh.st);
        st.pending.remove(id);
        st.killed_pending.remove(id);
        st.early.remove(id);
    }

    /// Keeps what the person types into `id` (`write_typed`) until the start `reserve` claimed it for has made its
    /// session. Nothing for an id with no start under way. Not for a tab that starts an agent: see `TermHandle::start`.
    pub fn keep_typing(&self, id: &str) {
        let mut st = lk(&self.sh.st);
        if st.pending.contains(id) && !st.killed_pending.contains_key(id) {
            st.early.entry(id.to_string()).or_default();
        }
    }

    /// BLOCKING (reads the shell list, spawns): call it from a worker thread, never the UI thread.
    /// Returns whether a shell now runs for `id`.
    pub fn spawn(
        &self,
        id: &str,
        root: &str,
        shell_id: Option<&str>,
        sink: Arc<dyn SessionSink>,
        resume: Option<&str>,
        plugin: Option<&PluginEnv>,
    ) -> bool {
        if !self.reserve(id) {
            return false;
        }
        self.spawn_reserved(id, root, shell_id, sink, resume, plugin)
    }

    /// `spawn` for an id `reserve` already claimed (on the thread that asked for the start).
    pub fn spawn_reserved(
        &self,
        id: &str,
        root: &str,
        shell_id: Option<&str>,
        sink: Arc<dyn SessionSink>,
        resume: Option<&str>,
        plugin: Option<&PluginEnv>,
    ) -> bool {
        // An invalid id is no resume at all (the length only is logged, never the text).
        let valid = flare_agent::resume::valid_resume(resume);
        if resume.is_some() && valid.is_none() {
            log::warn!(
                "a resume id of {} chars is not a session id; starting a plain shell",
                resume.map_or(0, str::len)
            );
        }
        let start = valid.map_or(AgentStart::None, AgentStart::Resume);
        self.spawn_started(id, root, shell_id, sink, start, plugin)
    }

    /// `spawn_reserved` for a new Claude with a first message (rule 1827). False, and no shell, when the shell is one
    /// that cannot take it (`pick_shell` never names one).
    pub fn spawn_first_reserved(
        &self,
        id: &str,
        root: &str,
        shell_id: Option<&str>,
        sink: Arc<dyn SessionSink>,
        first: &FirstStart,
        plugin: Option<&PluginEnv>,
    ) -> bool {
        let start = AgentStart::First(first);
        self.spawn_started(id, root, shell_id, sink, start, plugin)
    }

    /// `spawn_reserved` for a new Claude that starts as a fork of the session `fork`. False, and no shell, when that is
    /// no session id or the shell has no fork line: never a plain resume, which would put two Claudes on one session.
    pub fn spawn_fork_reserved(
        &self,
        id: &str,
        root: &str,
        shell_id: Option<&str>,
        sink: Arc<dyn SessionSink>,
        fork: &str,
        plugin: Option<&PluginEnv>,
    ) -> bool {
        let start = AgentStart::Fork(fork);
        self.spawn_started(id, root, shell_id, sink, start, plugin)
    }

    fn spawn_started(
        &self,
        id: &str,
        root: &str,
        shell_id: Option<&str>,
        sink: Arc<dyn SessionSink>,
        start: AgentStart<'_>,
        plugin: Option<&PluginEnv>,
    ) -> bool {
        let _guard = PendingGuard { sh: &self.sh, id };
        // Declared after the pending guard, so it drops first: a kill made below is counted in
        // `dying` before this spawn stops counting as `starting`.
        let _starting = StartGuard::new(&self.sh);
        let list = self.sh.shells.shells();
        let Some(def) = shell_by_id(shell_id, &list).cloned() else {
            return false;
        };
        let key = root.to_lowercase();
        let pk = plugin_key(plugin);
        // Adopt a warm spare, or launch.
        let size;
        {
            let mut st = lk(&self.sh.st);
            if st.killed_pending.contains_key(id) {
                return false;
            }
            if matches!(start, AgentStart::None)
                && let Some(i) = st.warm.iter().position(|(k, w)| {
                    *k == key
                        && !w.exited.load(Ordering::SeqCst)
                        && w.def_id == def.id
                        && w.plugin_key == pk
                })
            {
                let (_, w) = st.warm.remove(i);
                st.register(id, &w);
                let want = st.desired.get(id).copied();
                drop(st);
                self.adopt(&w, id, sink);
                if let Some((c, r)) = want {
                    self.apply_resize(&w, id, c, r);
                }
                return true;
            }
            size = Self::size_for(&st, id);
        }
        let tokens = ShellTokens::fresh();
        let Some(spec) = self.spec_for(&def, root, size, start, plugin, &tokens) else {
            log::warn!(
                "{} cannot start this new Claude (a first message or a fork)",
                def.name
            );
            return false;
        };
        let fresh = Fresh {
            spec: &spec,
            def_id: &def.id,
            plugin_key: pk,
            tab_token: tokens.tab_id,
            ctl_token: tokens.ctl,
            warm_key: None,
            dest: Dest::Sink {
                id: id.to_string(),
                sink,
            },
        };
        let s = match launch(&self.sh, fresh) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("could not start {}: {e}", def.exe);
                return false;
            }
        };
        self.register_launched(id, s, size)
    }

    /// The end of a start: the launched session is the tab's, at the size asked for meanwhile, unless the tab was ended
    /// while it started. Returns whether the tab now has a session.
    fn register_launched(&self, id: &str, s: Arc<Session>, size: (usize, usize)) -> bool {
        let mut st = lk(&self.sh.st);
        if let Some(&leave) = st.killed_pending.get(id) {
            // Ended while it started: the quit (or "Hide here only") lets a remote tab go and leaves its host session
            // running (rule 288); only a close closes it.
            drop(st);
            end_pty(&self.sh, s, leave);
            return false;
        }
        if s.reported.load(Ordering::SeqCst) {
            // The shell already ended and its exit went to the sink: nothing to register.
            return true;
        }
        st.register(id, &s);
        let want = st.desired.get(id).copied().filter(|w| *w != size);
        drop(st);
        if let Some((c, r)) = want {
            self.apply_resize(&s, id, c, r);
        }
        true
    }

    /// `spawn_reserved` for a remote tab (remote sessions PR 3): the session owns a `RemotePty` the spawner's remote
    /// side makes (rule 287). No shell list, no warm spare (rule 291), no tab id or control secret and no environment
    /// (rules 290, 291): the host starts its own shell with its own. The spawner only starts the link's worker, so this
    /// does not wait on the other machine. Returns whether the tab now has a session.
    pub fn spawn_remote_reserved(
        &self,
        id: &str,
        remote: crate::remote_pty::RemoteSpec,
        sink: Arc<dyn SessionSink>,
    ) -> bool {
        let _guard = PendingGuard { sh: &self.sh, id };
        let _starting = StartGuard::new(&self.sh);
        let size = {
            let st = lk(&self.sh.st);
            if st.killed_pending.contains_key(id) {
                return false;
            }
            Self::size_for(&st, id)
        };
        let spec = SpawnSpec {
            exe: String::new(),
            args: Vec::new(),
            cwd: remote.folder.clone(),
            env: Vec::new(),
            cols: size.0.min(u16::MAX as usize) as u16,
            rows: size.1.min(u16::MAX as usize) as u16,
            remote: Some(remote),
        };
        let fresh = Fresh {
            spec: &spec,
            def_id: REMOTE_SHELL_ID,
            plugin_key: String::new(),
            tab_token: String::new(),
            ctl_token: String::new(),
            warm_key: None,
            dest: Dest::Sink {
                id: id.to_string(),
                sink,
            },
        };
        let s = match launch(&self.sh, fresh) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("could not start the remote tab: {e}");
                return false;
            }
        };
        self.register_launched(id, s, size)
    }

    /// Hands a warm spare to a tab: its banner first, then the live output.
    fn adopt(&self, w: &Arc<Session>, id: &str, sink: Arc<dyn SessionSink>) {
        let mut dest = lk(&w.dest);
        let mut banner = match std::mem::replace(&mut *dest, Dest::Buffer(Vec::new())) {
            Dest::Buffer(b) => b,
            Dest::Sink { .. } => Vec::new(),
        };
        if let Some(rest) = lk(&w.state).batcher.flush() {
            append_capped(&mut banner, &rest, w.banner_cap);
        }
        w.space_cv.notify_all();
        // The tab's own grid takes over from here.
        *lk(&w.grid) = None;
        let banner = banner_for_tab(banner);
        if !banner.is_empty() {
            sink.data(id, banner);
        }
        let finished = *lk(&w.finished);
        if let Some(code) = finished {
            // The spare ended before the tab took it: the exit is still owed.
            sink.exit(id, code);
            let mut st = lk(&self.sh.st);
            if st.sessions.get(id).is_some_and(|x| x.token == w.token) {
                st.sessions.remove(id);
                st.desired.remove(id);
            }
        }
        *dest = Dest::Sink {
            id: id.to_string(),
            sink,
        };
    }

    /// BLOCKING on the first look at this machine: the shells a tab can open in.
    pub fn shells(&self) -> Vec<ShellDef> {
        self.sh.shells.shells()
    }

    /// BLOCKING, best effort, never panics: keeps a started shell ready for the next tab in `root`.
    pub fn prewarm(&self, root: &str, shell_id: Option<&str>, plugin: Option<&PluginEnv>) {
        let _starting = StartGuard::new(&self.sh);
        let gen0 = self.sh.quit_gen.load(Ordering::SeqCst);
        let list = self.sh.shells.shells();
        let Some(def) = shell_by_id(shell_id, &list).cloned() else {
            return;
        };
        let key = root.to_lowercase();
        let pk = plugin_key(plugin);
        let mut victims: Vec<Arc<Session>> = Vec::new();
        let size;
        {
            let mut st = lk(&self.sh.st);
            if let Some(i) = st.warm.iter().position(|(k, _)| *k == key) {
                let w = &st.warm[i].1;
                if w.plugin_key == pk && w.def_id == def.id && !w.exited.load(Ordering::SeqCst) {
                    return;
                }
                victims.push(st.warm.remove(i).1);
            }
            while st.warm.len() >= self.sh.opts.warm_max.max(1) {
                victims.push(st.warm.remove(0).1);
            }
            size = st.desired.get("").copied().unwrap_or((80, 24));
        }
        for v in victims {
            self.dispose(v);
        }
        let tokens = ShellTokens::fresh();
        let Some(spec) = self.spec_for(&def, root, size, AgentStart::None, plugin, &tokens) else {
            return;
        };
        let fresh = Fresh {
            spec: &spec,
            def_id: &def.id,
            plugin_key: pk,
            tab_token: tokens.tab_id,
            ctl_token: tokens.ctl,
            warm_key: Some(key.clone()),
            dest: Dest::Buffer(Vec::new()),
        };
        let Ok(s) = launch(&self.sh, fresh) else {
            return;
        };
        let mut old = None;
        {
            let mut st = lk(&self.sh.st);
            if self.sh.quit_gen.load(Ordering::SeqCst) != gen0 {
                // Everything was killed while this spare started: it must not outlive the quit.
                drop(st);
                self.dispose(s);
                return;
            }
            if let Some(i) = st.warm.iter().position(|(k, _)| *k == key) {
                old = Some(st.warm.remove(i).1);
            }
            st.warm.push((key, Arc::clone(&s)));
        }
        if let Some(o) = old {
            self.dispose(o);
        }
        // A spare that already exited must not keep a slot.
        if s.exited.load(Ordering::SeqCst) {
            let mut st = lk(&self.sh.st);
            st.warm.retain(|(_, w)| w.token != s.token);
        }
    }

    /// Removes nothing from the maps (the caller did); kills the process unless it already exited.
    fn dispose(&self, s: Arc<Session>) {
        if !s.exited.load(Ordering::SeqCst) {
            kill_pty(&self.sh, s);
        }
    }

    pub fn write(&self, id: &str, data: &[u8]) {
        if let Some(tap) = WRITE_TAP.get() {
            tap(id, data);
        }
        let s = lk(&self.sh.st).sessions.get(id).cloned();
        if let Some(s) = s {
            s.send_input(data);
        }
    }

    /// `write` for what the person typed or pasted: while the tab's session is still starting it is kept and handed over
    /// in order (`keep_typing`). Flare's own writes and the emulator's answers use `write`, which never waits.
    /// True when it was kept.
    pub fn write_typed(&self, id: &str, data: &[u8]) -> bool {
        if let Some(early) = lk(&self.sh.st).early.get_mut(id) {
            return early.keep(data);
        }
        self.write(id, data);
        false
    }

    /// Whether typing into `id` reaches a session: one that is there, or one that is starting and will get it.
    pub fn takes_typing(&self, id: &str) -> bool {
        let st = lk(&self.sh.st);
        st.sessions.contains_key(id) || st.early.contains_key(id)
    }

    /// Whether what is typed into `id` is being kept for a session that is still starting.
    pub fn keeps_typing(&self, id: &str) -> bool {
        lk(&self.sh.st).early.contains_key(id)
    }

    /// The bytes written to the tab that its pty has not taken yet; 0 when all are through or there is no session.
    pub fn queued_bytes(&self, id: &str) -> usize {
        lk(&self.sh.st)
            .sessions
            .get(id)
            .map_or(0, |s| s.queued.load(Ordering::SeqCst))
    }

    /// The emulator's answer to a question the program asked (a cursor report, the device attributes, a colour): written
    /// as `write` does, except to a remote tab, whose host emulator answers its program itself. A remote tab's answers
    /// would reach the host late and as keys.
    pub fn write_reply(&self, id: &str, data: &[u8]) {
        let remote = lk(&self.sh.st).sessions.get(id).is_some_and(|s| s.remote);
        if !remote {
            self.write(id, data);
        }
    }

    /// Whether the tab's session is a remote tab's.
    pub fn is_remote(&self, id: &str) -> bool {
        lk(&self.sh.st).sessions.get(id).is_some_and(|s| s.remote)
    }

    /// The id of the shell definition the running session was spawned with.
    pub fn shell_of(&self, id: &str) -> Option<String> {
        lk(&self.sh.st).sessions.get(id).map(|s| s.def_id.clone())
    }

    /// Delivers what the batcher holds NOW, on the caller's thread.
    pub fn flush_output(&self, id: &str) {
        let s = lk(&self.sh.st).sessions.get(id).cloned();
        if let Some(s) = s {
            s.deliver(true);
        }
    }

    /// Writes the cd line for that session's shell. Never counts as typing (decision O1).
    pub fn cd(&self, id: &str, path: &str) -> bool {
        let s = lk(&self.sh.st).sessions.get(id).cloned();
        let Some(s) = s.filter(|s| !s.remote) else {
            return false;
        };
        let Some(line) = cd_command(Some(&s.def_id), path) else {
            return false;
        };
        self.write(id, line.as_bytes());
        true
    }

    pub fn resize(&self, id: &str, cols: usize, rows: usize) {
        if cols < 2 || rows < 1 {
            return;
        }
        let s = {
            let mut st = lk(&self.sh.st);
            st.desired.insert(id.to_string(), (cols, rows));
            st.sessions.get(id).cloned()
        };
        if let Some(s) = s {
            self.apply_resize(&s, id, cols, rows);
        }
    }

    /// The flush of what is already read (parsed at the old size, before the pty answers at the new
    /// one) and ResizePseudoConsole both wait on a flooding shell, so neither runs on the caller (the
    /// UI thread, rule 34): a helper thread flushes, tries now, then retries while that size is still
    /// the wanted one. The wish is checked under the proc lock,
    /// so an older helper can never land after a newer size.
    fn apply_resize(&self, s: &Arc<Session>, id: &str, cols: usize, rows: usize) {
        let (sh, s, id) = (Arc::clone(&self.sh), Arc::clone(s), id.to_string());
        let r = std::thread::Builder::new()
            .name("flare-pty-resize".into())
            .spawn(move || {
                // Output already read is parsed first, so ConPTY's answer lands after it.
                s.deliver(true);
                for attempt in 0..=sh.opts.resize_retries {
                    if attempt > 0 {
                        std::thread::sleep(sh.opts.resize_retry_delay); // sync-ok: a helper thread, never the caller's
                    }
                    if s.killed.load(Ordering::SeqCst) {
                        return;
                    }
                    let wanted = || {
                        let st = lk(&sh.st);
                        st.desired.get(&id) == Some(&(cols, rows))
                            && st.sessions.get(&id).is_some_and(|x| x.token == s.token)
                    };
                    if try_resize(&s, cols, rows, &wanted) {
                        return;
                    }
                }
            });
        if let Err(e) = r {
            log::warn!("could not start the resize helper: {e}");
        }
    }

    pub fn kill(&self, id: &str) {
        let s = {
            let mut st = lk(&self.sh.st);
            if st.pending.contains(id) {
                st.killed_pending.entry(id.to_string()).or_insert(false);
            }
            st.early.remove(id);
            st.desired.remove(id);
            st.sessions.remove(id)
        };
        if let Some(s) = s {
            kill_pty(&self.sh, s);
        }
    }

    /// One session lets go the quit's way (remote sessions PR 7, "Hide here only"): a remote tab detaches and its host
    /// session goes on (rule 288); a local shell is killed as by [`SessionManager::kill`].
    pub fn leave(&self, id: &str) {
        let s = {
            let mut st = lk(&self.sh.st);
            if st.pending.contains(id) {
                st.killed_pending.entry(id.to_string()).or_insert(true);
            }
            st.early.remove(id);
            st.desired.remove(id);
            st.sessions.remove(id)
        };
        if let Some(s) = s {
            end_pty(&self.sh, s, true);
        }
    }

    /// Every session and every warm spare: the quit. A remote tab lets go of its host session and leaves it running
    /// (rule 288); every local shell is killed.
    pub fn kill_all(&self) {
        let all: Vec<Arc<Session>> = {
            let mut st = lk(&self.sh.st);
            self.sh.quit_gen.fetch_add(1, Ordering::SeqCst);
            let pending: Vec<String> = st.pending.iter().cloned().collect();
            for id in pending {
                st.killed_pending.entry(id).or_insert(true);
            }
            st.early.clear();
            st.desired.retain(|k, _| k.is_empty());
            let mut v: Vec<Arc<Session>> = st.sessions.drain().map(|(_, s)| s).collect();
            v.extend(st.warm.drain(..).map(|(_, s)| s));
            v
        };
        for s in all {
            end_pty(&self.sh, s, true);
        }
    }

    /// Kills the spare for `root`, or every spare.
    pub fn kill_warm(&self, root: Option<&str>) {
        let gone: Vec<Arc<Session>> = {
            let mut st = lk(&self.sh.st);
            match root {
                None => st.warm.drain(..).map(|(_, s)| s).collect(),
                Some(r) => {
                    let key = r.to_lowercase();
                    let (out, keep): (Vec<_>, Vec<_>) =
                        st.warm.drain(..).partition(|(k, _)| *k == key);
                    st.warm = keep;
                    out.into_iter().map(|(_, s)| s).collect()
                }
            }
        };
        for s in gone {
            self.dispose(s);
        }
    }

    /// BLOCKING, at most [`WARM_GONE_WAIT`]: ends every spare whose folder (as `prewarm` was given it, in lower case)
    /// `in_folder` takes, and waits until its shell is gone. On Windows a running shell holds the folder it is in, so
    /// that folder could not be deleted. False when the time ran out; the shell of a tab closed just before counts too.
    pub fn drop_warm_under(&self, in_folder: &dyn Fn(&str) -> bool) -> bool {
        let gone: Vec<Arc<Session>> = {
            let mut st = lk(&self.sh.st);
            let (out, keep): (Vec<_>, Vec<_>) = st.warm.drain(..).partition(|(k, _)| in_folder(k));
            st.warm = keep;
            out.into_iter().map(|(_, s)| s).collect()
        };
        if gone.is_empty() {
            return true;
        }
        for s in gone {
            self.dispose(s);
        }
        let dying = lk(&self.sh.dying);
        let (left, _) = self
            .sh
            .dying_cv
            .wait_timeout_while(dying, WARM_GONE_WAIT, |n| n.dying > 0) // sync-ok: a worker about to delete the folder, with a cap
            .unwrap_or_else(|p| p.into_inner());
        left.dying == 0
    }

    /// The leader of the job in the tab's terminal foreground: the shell itself while it waits at
    /// its prompt, the program it runs otherwise ("is a program running in this tab"). None when the
    /// tab is gone, and on Windows, where ConPTY cannot say.
    pub fn foreground_pid(&self, id: &str) -> Option<u32> {
        let s = lk(&self.sh.st).sessions.get(id).cloned()?;
        lk(&s.proc).as_ref()?.foreground_pid()
    }

    /// Each tab's shell process. A remote tab has none on this machine and is left out, so nothing here (the agent poll,
    /// the memory watch) ever reads a process of this machine as a remote tab's.
    pub fn live_pids(&self) -> Vec<(String, u32)> {
        let st = lk(&self.sh.st);
        st.sessions
            .iter()
            .filter(|(_, s)| !s.remote)
            .map(|(id, s)| (id.clone(), s.pid))
            .collect()
    }

    pub fn tab_token(&self, id: &str) -> Option<String> {
        lk(&self.sh.st)
            .sessions
            .get(id)
            .map(|s| s.tab_token.clone())
    }

    /// The tab whose shell was started with this control channel secret. A warm spare no tab has
    /// adopted yet, a tab that was closed and an invented token all answer None. Any thread.
    pub fn tab_for_ctl_token(&self, token: &str) -> Option<String> {
        if token.is_empty() {
            return None;
        }
        let st = lk(&self.sh.st);
        // No early exit: the time does not say which tab was close.
        let mut found = None;
        for (id, s) in &st.sessions {
            if same_secret(&s.ctl_token, token) {
                found = Some(id.clone());
            }
        }
        found
    }

    /// The control channel secret of the tab's shell. Only the e2e probe reads this, to play the shell's
    /// part (a real client is handed the token through the shell's environment, never by the app).
    pub fn ctl_token(&self, id: &str) -> Option<String> {
        lk(&self.sh.st)
            .sessions
            .get(id)
            .map(|s| s.ctl_token.clone())
    }

    pub fn shells_dying(&self) -> usize {
        lk(&self.sh.dying).dying
    }

    /// true when every shell we killed is gone and no spawn or prewarm is still in flight;
    /// false when `timeout` ran out. On macOS it then also ends what the shells left (a job that
    /// ignores SIGHUP outlives its shell; the Windows job object needs no wait): the tab reapers are
    /// hurried to SIGTERM and SIGKILL and waited for, within what is left of `timeout`.
    pub fn shells_gone(&self, timeout: Duration) -> bool {
        #[cfg(not(windows))]
        let t0 = Instant::now();
        let guard = lk(&self.sh.dying);
        let (g, _) = self
            .sh
            .dying_cv
            .wait_timeout_while(guard, timeout, |n| n.dying + n.starting > 0) // sync-ok: the quit path waits on purpose, with a cap
            .unwrap_or_else(|p| p.into_inner());
        let gone = g.dying + g.starting == 0;
        drop(g);
        #[cfg(not(windows))]
        let gone = gone && crate::pty::finish_reapers(timeout.saturating_sub(t0.elapsed()));
        gone
    }

    /// The output tail of the tab's session, made on the first call and the same one after (remote sessions PR 2):
    /// every batch delivered from now on is numbered and kept, the last `TAIL_CAP` bytes of it (rule 281). None when
    /// the tab has no running session. Any thread.
    pub fn subscribe_tail(&self, id: &str) -> Option<crate::tail::TailHandle> {
        let s = lk(&self.sh.st).sessions.get(id).cloned()?;
        let mut tail = lk(&s.tail);
        Some(
            tail.get_or_insert_with(|| crate::tail::TailHandle::new(crate::tail::TAIL_CAP))
                .clone(),
        )
    }

    /// Runs `f` while no batch of the tab's output is being delivered, with the number its tail has reached: what `f`
    /// reads of the tab's screen then holds exactly the bytes before that number, so a snapshot and a later
    /// `remote.output {since}` meet without a byte twice or a byte lost. None when the tab has no running session or
    /// no tail. Waits for a batch being parsed, so never call it on the UI thread (rule 34): it is for the control
    /// channel's workers.
    pub fn with_tail_still<R>(&self, id: &str, f: impl FnOnce(u64) -> R) -> Option<R> {
        let s = lk(&self.sh.st).sessions.get(id).cloned()?;
        let _dest = lk(&s.dest); // sync-ok: a control channel worker waits for one batch, never the UI thread
        let end = lk(&s.tail).as_ref()?.end();
        Some(f(end))
    }

    /// Bumped once per chunk read from any shell; only goes up.
    pub fn output_ticks(&self) -> u64 {
        self.sh.ticks.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    fn is_pending(&self, id: &str) -> bool {
        lk(&self.sh.st).pending.contains(id)
    }

    #[cfg(test)]
    fn starting(&self) -> usize {
        lk(&self.sh.dying).starting
    }
}

/// One try. True when it is done with (resized, closed, or no longer the wanted size).
fn try_resize(s: &Arc<Session>, cols: usize, rows: usize, wanted: &dyn Fn() -> bool) -> bool {
    let mut p = lk(&s.proc);
    match p.as_mut() {
        // A closed session has nothing left to resize; stop retrying.
        None => true,
        Some(_) if !wanted() => true,
        Some(p) => p
            .resize(
                cols.min(u16::MAX as usize) as u16,
                rows.min(u16::MAX as usize) as u16,
            )
            .is_ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakeShells, FakeSpawner};

    fn fast() -> SessionOptions {
        SessionOptions {
            resize_retry_delay: Duration::from_millis(5),
            exit_grace: Duration::from_millis(10),
            ..SessionOptions::default()
        }
    }

    fn mgr_with(
        spawner: &Arc<FakeSpawner>,
        shells: Arc<dyn ShellSource>,
        opts: SessionOptions,
    ) -> Arc<SessionManager> {
        SessionManager::new(spawner.clone(), shells, opts)
    }

    fn mgr(spawner: &Arc<FakeSpawner>) -> Arc<SessionManager> {
        mgr_with(spawner, FakeShells::new(), fast())
    }

    /// Audit 475-2: a variable that is not valid Unicode neither panics nor goes missing.
    #[test]
    fn an_environment_that_is_not_unicode_is_read_and_kept() {
        #[cfg(windows)]
        let bad = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[0x61, 0xD800, 0x62])
        };
        #[cfg(not(windows))]
        let bad = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![b'a', 0xff, b'b'])
        };
        assert!(bad.to_str().is_none(), "the value is not text");
        let env = text_env([
            (OsString::from("PATH"), bad.clone()),
            (bad, OsString::from("x")),
            (OsString::from("HOME"), OsString::from("h")),
        ]);
        assert_eq!(env.len(), 3);
        assert_eq!(env[0].0, "PATH");
        assert!(env[0].1.starts_with('a') && env[0].1.ends_with('b'));
        assert_eq!(env[1].1, "x");
        assert_eq!(env[2], ("HOME".to_string(), "h".to_string()));
    }

    struct NullSink;
    impl SessionSink for NullSink {
        fn data(&self, _: &str, _: Vec<u8>) {}
        fn exit(&self, _: &str, _: Option<u32>) {}
    }

    #[derive(Clone, Debug, PartialEq)]
    enum Ev {
        Data(String, Vec<u8>),
        Exit(String, Option<u32>),
    }

    #[derive(Default)]
    struct RecSink(Mutex<Vec<Ev>>);
    impl RecSink {
        fn events(&self) -> Vec<Ev> {
            lk(&self.0).clone()
        }
        fn bytes(&self) -> Vec<u8> {
            self.events()
                .into_iter()
                .filter_map(|e| match e {
                    Ev::Data(_, b) => Some(b),
                    Ev::Exit(..) => None,
                })
                .flatten()
                .collect()
        }
    }
    impl SessionSink for RecSink {
        fn data(&self, id: &str, bytes: Vec<u8>) {
            lk(&self.0).push(Ev::Data(id.to_string(), bytes));
        }
        fn exit(&self, id: &str, code: Option<u32>) {
            lk(&self.0).push(Ev::Exit(id.to_string(), code));
        }
    }

    fn wait_until(cond: impl Fn() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        cond()
    }

    fn settled<T>(h: &JoinHandle<T>) -> bool {
        let end = Instant::now() + Duration::from_millis(100);
        while Instant::now() < end {
            if h.is_finished() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        h.is_finished()
    }

    fn null() -> Arc<dyn SessionSink> {
        Arc::new(NullSink)
    }

    fn spawn_a(m: &SessionManager) -> bool {
        m.spawn("a", "C:\\x", Some("pwsh"), null(), None, None)
    }

    // The PT sessions tests.

    #[test]
    fn shells_gone_resolves_at_once_when_nothing_was_killed() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        let t = Instant::now();
        assert!(m.shells_gone(Duration::from_secs(5)));
        assert!(t.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn shells_gone_waits_until_every_killed_shell_has_exited() {
        let sp = FakeSpawner::new();
        sp.set_late_exit(true);
        let m = mgr(&sp);
        assert!(m.spawn("q1", "C:\\x", Some("pwsh"), null(), None, None));
        assert!(m.spawn("q2", "C:\\x", Some("pwsh"), null(), None, None));
        m.kill_all();
        let m2 = Arc::clone(&m);
        let h = std::thread::spawn(move || m2.shells_gone(Duration::from_secs(5)));
        assert!(!settled(&h));
        sp.made()[0].exit(1);
        assert!(!settled(&h));
        sp.made()[1].exit(1);
        assert!(h.join().unwrap());
    }

    #[test]
    fn shells_gone_gives_up_after_the_timeout() {
        let sp = FakeSpawner::new();
        sp.set_late_exit(true);
        let m = mgr(&sp);
        assert!(m.spawn("q3", "C:\\x", Some("pwsh"), null(), None, None));
        m.kill_all();
        let t = Instant::now();
        assert!(!m.shells_gone(Duration::from_millis(5)));
        assert!(t.elapsed() < Duration::from_millis(500));
        sp.made()[0].exit(1);
        assert!(m.shells_gone(Duration::from_secs(3)));
    }

    #[test]
    fn a_tab_closed_while_its_shell_starts_starts_no_shell() {
        let sp = FakeSpawner::new();
        let (shells, opener) = FakeShells::gated();
        let m = mgr_with(&sp, shells, fast());
        let m2 = Arc::clone(&m);
        let h =
            std::thread::spawn(move || m2.spawn("t1", "C:\\x", Some("pwsh"), null(), None, None));
        assert!(wait_until(|| m.is_pending("t1")));
        m.kill("t1");
        opener.open();
        assert!(!h.join().unwrap());
        assert!(wait_until(|| sp.made().iter().all(|f| f.killed())));
        assert!(m.live_pids().iter().all(|(id, _)| id != "t1"));
    }

    /// Review #32: a tab closed after the start was asked but before the worker thread reached the
    /// manager starts no hidden shell (the id was claimed on the asking thread, so the kill is kept).
    #[test]
    fn a_tab_closed_before_the_spawn_worker_ran_starts_no_shell() {
        let sp = FakeSpawner::new();
        let (shells, opener) = FakeShells::gated();
        let m = mgr_with(&sp, shells, fast());
        assert!(m.reserve("t1"));
        m.kill("t1");
        opener.open();
        // The worker only now reaches the manager.
        assert!(!m.spawn_reserved("t1", "C:\\x", Some("pwsh"), null(), None, None));
        assert!(sp.made().is_empty(), "no shell was ever launched");
        assert!(m.live_pids().iter().all(|(id, _)| id != "t1"));
        // The claim is gone with it: the id can be spawned afresh.
        assert!(!m.is_pending("t1"));
    }

    /// Runs the start of the reserved `id` on a worker, as `TermHandle::start` does.
    fn spawn_reserved_on_worker(m: &Arc<SessionManager>, id: &'static str) -> JoinHandle<bool> {
        let m = Arc::clone(m);
        std::thread::spawn(move || m.spawn_reserved(id, "C:\\x", Some("pwsh"), null(), None, None))
    }

    /// Typing for a tab whose shell is starting waits for that shell and arrives in order, before what is typed after;
    /// the app's own writes and the emulator's answers do not wait.
    #[test]
    fn typing_before_the_shell_exists_is_handed_over_in_order() {
        let sp = FakeSpawner::new();
        let (shells, opener) = FakeShells::gated();
        let m = mgr_with(&sp, shells, fast());
        assert!(m.reserve("t1"));
        m.keep_typing("t1");
        assert!(m.takes_typing("t1"));
        m.write_typed("t1", b"ec");
        let h = spawn_reserved_on_worker(&m, "t1");
        m.write_typed("t1", b"ho");
        m.write("t1", b"OWN");
        m.write_reply("t1", b"\x1b[1;1R");
        assert!(!m.cd("t1", "C:\\y"));
        opener.open();
        assert!(h.join().unwrap());
        m.write_typed("t1", b" hi\r");
        let f = Arc::clone(&sp.made()[0]);
        assert!(wait_until(|| f.written().len() >= 8));
        assert_eq!(f.written(), b"echo hi\r");
        assert!(lk(&m.sh.st).early.is_empty());
    }

    /// A warm spare gets the typing as a new shell does.
    #[test]
    fn a_spare_gets_what_was_typed_before_the_tab_took_it() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        m.prewarm("C:\\x", Some("pwsh"), None);
        assert!(m.reserve("t1"));
        m.keep_typing("t1");
        m.write_typed("t1", b"ls");
        assert!(m.spawn_reserved("t1", "C:\\x", Some("pwsh"), null(), None, None));
        assert_eq!(sp.made().len(), 1, "the spare was taken");
        let f = Arc::clone(&sp.made()[0]);
        assert!(wait_until(|| f.written().ends_with(b"ls")));
    }

    /// The typing belongs to one start: a tab closed or a start that failed takes it along, and the next session of the
    /// same tab gets none of it.
    #[test]
    fn typing_for_a_start_that_ended_never_reaches_a_later_shell() {
        type End = fn(&SessionManager, &FakeSpawner);
        let ends: [End; 5] = [
            |m, _| m.kill("t1"),
            |m, _| m.leave("t1"),
            |m, _| m.kill_all(),
            |m, _| m.release("t1"),
            |_, sp| sp.fail_next_spawn(),
        ];
        for (i, end) in ends.iter().enumerate() {
            let sp = FakeSpawner::new();
            let m = mgr(&sp);
            assert!(m.reserve("t1"));
            m.keep_typing("t1");
            m.write_typed("t1", b"old");
            end(&m, &sp);
            // Typed after the end, before the worker saw it.
            if i < 4 {
                m.write_typed("t1", b"late");
                assert!(!m.takes_typing("t1"), "end {i}");
            }
            if i != 3 {
                assert!(!m.spawn_reserved("t1", "C:\\x", Some("pwsh"), null(), None, None));
            }
            assert!(!m.takes_typing("t1"), "end {i}");
            assert!(m.reserve("t1"));
            m.keep_typing("t1");
            m.write_typed("t1", b"new");
            assert!(m.spawn_reserved("t1", "C:\\x", Some("pwsh"), null(), None, None));
            let made = sp.made();
            let f = made.last().unwrap();
            assert!(wait_until(|| f.written().len() >= 3));
            assert_eq!(f.written(), b"new", "end {i}");
        }
    }

    /// Past the cap nothing more is kept, a short key after it included: what arrives has no hole in it.
    #[test]
    fn typing_kept_for_a_starting_shell_is_bounded() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(m.reserve("t1"));
        m.keep_typing("t1");
        let most = vec![b'x'; EARLY_TYPING_MAX - 1];
        m.write_typed("t1", &most);
        m.write_typed("t1", b"yy");
        m.write_typed("t1", b"z");
        assert!(m.spawn_reserved("t1", "C:\\x", Some("pwsh"), null(), None, None));
        let f = Arc::clone(&sp.made()[0]);
        assert!(wait_until(|| f.written().len() >= most.len()));
        assert_eq!(f.written(), most);
    }

    #[test]
    fn a_reserved_id_is_refused_to_a_second_spawn_and_given_back_by_release() {
        let sp = FakeSpawner::new();
        let (shells, _opener) = FakeShells::gated();
        let m = mgr_with(&sp, shells, fast());
        assert!(m.reserve("t1"));
        assert!(!m.reserve("t1"));
        assert!(!m.spawn("t1", "C:\\x", Some("pwsh"), null(), None, None));
        m.release("t1");
        assert!(m.reserve("t1"));
    }

    #[test]
    fn the_quit_wait_covers_a_shell_still_starting() {
        let sp = FakeSpawner::new();
        let (shells, opener) = FakeShells::gated();
        let m = mgr_with(&sp, shells, fast());
        let m2 = Arc::clone(&m);
        let h =
            std::thread::spawn(move || m2.spawn("t1", "C:\\x", Some("pwsh"), null(), None, None));
        assert!(wait_until(|| m.is_pending("t1")));
        m.kill_all();
        assert!(!m.shells_gone(Duration::from_millis(5)));
        let m3 = Arc::clone(&m);
        let gone = std::thread::spawn(move || m3.shells_gone(Duration::from_secs(5)));
        assert!(!settled(&gone));
        opener.open();
        assert!(!h.join().unwrap());
        assert!(gone.join().unwrap());
        assert!(sp.made().iter().all(|f| f.killed()));
        assert!(m.live_pids().is_empty());
    }

    #[test]
    fn a_prewarm_still_starting_at_the_quit_keeps_no_spare() {
        let sp = FakeSpawner::new();
        let (shells, opener) = FakeShells::gated();
        let m = mgr_with(&sp, shells, fast());
        let m2 = Arc::clone(&m);
        let h = std::thread::spawn(move || m2.prewarm("C:\\home", Some("pwsh"), None));
        assert!(wait_until(|| m.starting() == 1));
        m.kill_all();
        opener.open();
        h.join().unwrap();
        assert!(m.shells_gone(Duration::from_secs(3)));
        assert_eq!(sp.made().len(), 1);
        assert!(sp.made()[0].killed());
    }

    #[test]
    fn a_second_spawn_for_a_pending_id_is_refused() {
        let sp = FakeSpawner::new();
        let (shells, opener) = FakeShells::gated();
        let m = mgr_with(&sp, shells, fast());
        let (m1, m2) = (Arc::clone(&m), Arc::clone(&m));
        let h1 =
            std::thread::spawn(move || m1.spawn("t2", "C:\\x", Some("pwsh"), null(), None, None));
        assert!(wait_until(|| m.is_pending("t2")));
        let h2 =
            std::thread::spawn(move || m2.spawn("t2", "C:\\x", Some("pwsh"), null(), None, None));
        assert!(!h2.join().unwrap());
        opener.open();
        assert!(h1.join().unwrap());
        assert_eq!(sp.made().len(), 1);
    }

    #[test]
    fn closing_an_adopted_tab_keeps_the_next_warm_shell() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        m.prewarm("C:\\home", Some("pwsh"), None);
        assert!(m.spawn("tab", "C:\\home", Some("pwsh"), null(), None, None));
        assert_eq!(sp.made().len(), 1);
        m.prewarm("C:\\home", Some("pwsh"), None);
        assert_eq!(sp.made().len(), 2);
        m.kill("tab");
        sp.made()[0].exit(1);
        assert!(m.spawn("next", "C:\\home", Some("pwsh"), null(), None, None));
        assert_eq!(sp.made().len(), 2);
        assert!(!sp.made()[1].killed());
    }

    #[test]
    fn a_warm_shell_with_the_other_plugin_answer_makes_way() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        let on = PluginEnv {
            dir: "C:\\PT\\claude-plugin".into(),
            on: true,
            env: Vec::new(),
            account_switch: false,
        };
        let off = PluginEnv {
            dir: "C:\\PT\\claude-plugin".into(),
            on: false,
            env: Vec::new(),
            account_switch: false,
        };
        m.prewarm("C:\\home", Some("pwsh"), Some(&on));
        m.prewarm("C:\\home", Some("pwsh"), Some(&off));
        assert_eq!(sp.made().len(), 2);
        assert!(wait_until(|| sp.made()[0].killed()));
        assert!(m.spawn("tab", "C:\\home", Some("pwsh"), null(), None, Some(&off)));
        assert_eq!(sp.made().len(), 2);
        m.prewarm("C:\\home", Some("pwsh"), Some(&off));
        m.prewarm("C:\\home", Some("pwsh"), Some(&off));
        assert_eq!(sp.made().len(), 3);
        assert!(!sp.made()[2].killed());
    }

    // New tests.

    fn env_of(sp: &Arc<FakeSpawner>, i: usize, key: &str) -> Option<String> {
        sp.made()[i]
            .spec()
            .env
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    fn with_base(
        sp: &Arc<FakeSpawner>,
        pairs: &[(&str, &str)],
        ours: fn(&str) -> bool,
    ) -> Arc<SessionManager> {
        let base = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        mgr_with(
            sp,
            FakeShells::new(),
            SessionOptions {
                base_env: Some(base),
                is_ours: IsOurs(Arc::new(ours)),
                ..fast()
            },
        )
    }

    /// Plugin folders in the platform's spelling, and the list joined the way Claude Code reads it.
    #[cfg(windows)]
    const P_MINE: &str = "D:\\mine";
    #[cfg(not(windows))]
    const P_MINE: &str = "/Volumes/D/mine";
    #[cfg(windows)]
    const P_TOO: &str = "E:\\too";
    #[cfg(not(windows))]
    const P_TOO: &str = "/Volumes/E/too";
    #[cfg(windows)]
    const P_FLARE: &str = "C:\\F\\claude-plugin";
    #[cfg(not(windows))]
    const P_FLARE: &str = "/F/claude-plugin";
    #[cfg(windows)]
    const P_OTHER: &str = "C:\\other-flare\\claude-plugin";
    #[cfg(not(windows))]
    const P_OTHER: &str = "/other-flare/claude-plugin";

    fn plugin_list(dirs: &[&str]) -> String {
        dirs.join(flare_shells::env::PLUGIN_DIRS_SEP)
    }

    #[test]
    fn the_plugin_folder_reaches_a_new_shell_once_after_the_users_own() {
        let key = "CLAUDE_CODE_PLUGIN_DIRS";
        let sp = FakeSpawner::new();
        let users = plugin_list(&[P_MINE, P_TOO]);
        let m = with_base(&sp, &[(key, &users)], |_| false);
        let on = PluginEnv {
            dir: P_FLARE.into(),
            on: true,
            env: Vec::new(),
            account_switch: false,
        };
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), null(), None, Some(&on)));
        assert_eq!(
            env_of(&sp, 0, key).as_deref(),
            Some(plugin_list(&[P_MINE, P_TOO, P_FLARE]).as_str())
        );
        let off = PluginEnv {
            on: false,
            ..on.clone()
        };
        assert!(m.spawn("b", "C:\\x", Some("pwsh"), null(), None, Some(&off)));
        assert_eq!(env_of(&sp, 1, key).as_deref(), Some(users.as_str()));
        let sp2 = FakeSpawner::new();
        let m2 = with_base(&sp2, &[], |_| false);
        assert!(m2.spawn("a", "C:\\x", Some("pwsh"), null(), None, Some(&off)));
        assert_eq!(env_of(&sp2, 0, key), None);
    }

    /// Rule 2218: the account the tab runs under decides, a resumed session included.
    #[test]
    fn a_tabs_shell_gets_the_word_that_keeps_claudes_full_screen() {
        let key = "CLAUDE_CODE_NO_FLICKER";
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("settings.json"), r#"{"tui":"fullscreen"}"#).unwrap();
        let account = PluginEnv {
            dir: String::new(),
            on: false,
            env: vec![(
                "CLAUDE_CONFIG_DIR".into(),
                d.path().to_string_lossy().into_owned(),
            )],
            account_switch: false,
        };
        let sp = FakeSpawner::new();
        let m = with_base(&sp, &[], |_| false);
        let id = "11111111-2222-3333-4444-555555555555";
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), null(), Some(id), Some(&account)));
        assert_eq!(env_of(&sp, 0, key).as_deref(), Some("1"));
        assert!(m.spawn("b", "C:\\x", Some("pwsh"), null(), None, None));
        assert_eq!(env_of(&sp, 1, key), None);
    }

    #[test]
    fn an_inherited_copy_of_our_plugin_is_dropped() {
        let key = "CLAUDE_CODE_PLUGIN_DIRS";
        let ours: fn(&str) -> bool = |d| d == P_OTHER;
        let sp = FakeSpawner::new();
        let both = plugin_list(&[P_MINE, P_OTHER]);
        let m = with_base(&sp, &[(key, &both)], ours);
        let on = PluginEnv {
            dir: P_FLARE.into(),
            on: true,
            env: Vec::new(),
            account_switch: false,
        };
        let off = PluginEnv {
            on: false,
            ..on.clone()
        };
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), null(), None, Some(&on)));
        assert_eq!(
            env_of(&sp, 0, key).as_deref(),
            Some(plugin_list(&[P_MINE, P_FLARE]).as_str())
        );
        assert!(m.spawn("b", "C:\\x", Some("pwsh"), null(), None, Some(&off)));
        assert_eq!(env_of(&sp, 1, key).as_deref(), Some(P_MINE));
        let sp2 = FakeSpawner::new();
        let m2 = with_base(&sp2, &[(key, P_OTHER)], ours);
        assert!(m2.spawn("a", "C:\\x", Some("pwsh"), null(), None, Some(&off)));
        assert_eq!(env_of(&sp2, 0, key), None);
    }

    #[test]
    fn an_invalid_resume_id_is_no_resume() {
        let sp = FakeSpawner::new();
        let def = ShellDef {
            id: "pwsh".into(),
            name: "PowerShell 7".into(),
            exe: "pwsh.exe".into(),
            args: vec!["-NoLogo".into(), "-Command".into(), "hook".into()],
        };
        let m = mgr_with(
            &sp,
            FakeShells::with(vec![def]),
            SessionOptions {
                base_env: Some(Vec::new()),
                ..fast()
            },
        );
        assert!(m.spawn("plain", "C:\\x", Some("pwsh"), null(), None, None));
        let bad = ["x; rm -rf", "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f; calc"];
        for (i, b) in bad.iter().enumerate() {
            let tab = format!("bad{i}");
            assert!(m.spawn(&tab, "C:\\x", Some("pwsh"), null(), Some(b), None));
            assert_eq!(sp.made()[i + 1].spec().args, sp.made()[0].spec().args);
            assert_eq!(env_of(&sp, i + 1, "FLARE_RESUME_ID"), None);
        }
        let good = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";
        assert!(m.spawn("good", "C:\\x", Some("pwsh"), null(), Some(good), None));
        assert_eq!(env_of(&sp, 3, "FLARE_RESUME_ID").as_deref(), Some(good));
        assert_ne!(sp.made()[3].spec().args, sp.made()[0].spec().args);
    }

    #[test]
    fn a_spawn_for_a_live_id_is_refused() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(spawn_a(&m));
        assert!(!spawn_a(&m));
        assert_eq!(sp.made().len(), 1);
    }

    #[test]
    fn a_size_asked_for_before_the_shell_existed_is_applied_at_birth() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        m.resize("a", 100, 30);
        assert!(spawn_a(&m));
        let spec = sp.made()[0].spec();
        assert_eq!((spec.cols, spec.rows), (100, 30));
    }

    #[test]
    fn a_resize_never_waits_for_the_console_host() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(spawn_a(&m));
        let f = Arc::clone(&sp.made()[0]);
        // Hold the pty the way a stalled ResizePseudoConsole would: the caller must still return.
        let sess = Arc::clone(&lk(&m.sh.st).sessions["a"]);
        let held = lk(&sess.proc);
        let t = Instant::now();
        m.resize("a", 100, 30);
        assert!(
            t.elapsed() < Duration::from_millis(200),
            "the caller waited"
        );
        drop(held);
        assert!(wait_until(|| f.size() == (100, 30)));
    }

    #[test]
    fn a_resize_never_flushes_the_backlog_on_the_caller() {
        struct Who(Mutex<Vec<std::thread::ThreadId>>);
        impl SessionSink for Who {
            fn data(&self, _: &str, _: Vec<u8>) {
                lk(&self.0).push(std::thread::current().id());
            }
            fn exit(&self, _: &str, _: Option<u32>) {}
        }
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        let who = Arc::new(Who(Mutex::new(Vec::new())));
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), who.clone(), None, None));
        let f = Arc::clone(&sp.made()[0]);
        // Read but not yet due: the batcher holds it while the destination is free.
        f.feed(&vec![b'x'; 4096]);
        m.resize("a", 100, 30);
        assert!(wait_until(|| f.size() == (100, 30)));
        assert!(wait_until(|| !lk(&who.0).is_empty()));
        assert!(
            !lk(&who.0).contains(&std::thread::current().id()),
            "the caller parsed the backlog"
        );
    }

    #[test]
    fn resize_rejects_bad_sizes() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(spawn_a(&m));
        m.resize("a", 1, 24);
        m.resize("a", 80, 0);
        assert_eq!(sp.made()[0].resize_calls(), 0);
        m.resize("a", 80, 24);
        assert!(wait_until(|| sp.made()[0].resize_calls() == 1));
    }

    #[test]
    fn resize_retries_five_times_while_still_wanted() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(spawn_a(&m));
        let f = Arc::clone(&sp.made()[0]);
        f.fail_next_resizes(3);
        m.resize("a", 90, 30);
        assert!(wait_until(|| f.resize_calls() == 4));
        assert!(wait_until(|| f.size() == (90, 30)));
        f.fail_next_resizes(100);
        m.resize("a", 91, 30);
        // Wait for the six tries (one plus five retries) on a deadline, then hold still: no seventh.
        assert!(
            wait_until(|| f.resize_calls() >= 10),
            "{}",
            f.resize_calls()
        );
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(f.resize_calls(), 10);
        // A newer wish stops the old retries.
        let slow = mgr_with(
            &sp,
            FakeShells::new(),
            SessionOptions {
                resize_retry_delay: Duration::from_millis(40),
                ..fast()
            },
        );
        assert!(slow.spawn("c", "C:\\x", Some("pwsh"), null(), None, None));
        let h = Arc::clone(&sp.made()[1]);
        h.fail_next_resizes(100);
        slow.resize("c", 91, 30);
        // The try runs on a helper, never on the caller.
        assert!(wait_until(|| h.resize_calls() == 1));
        slow.resize("c", 92, 30);
        // 1 for 91, 1 for 92, then only 92 keeps retrying (5 more); 91 never retried after the change.
        // The retries sleep on a helper thread, which a loaded runner can stretch well past 5 x 40 ms:
        // wait for the seventh on a deadline, then hold still longer than a whole retry run of 91 would
        // take (5 x 40 ms), so any try 91 kept making would show up as an eighth.
        assert!(wait_until(|| h.resize_calls() >= 7), "{}", h.resize_calls());
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(h.resize_calls(), 7);
    }

    #[test]
    fn output_is_batched_and_flushed_before_the_exit_message() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), rec.clone(), None, None));
        let f = Arc::clone(&sp.made()[0]);
        f.feed(b"a");
        f.feed(b"b");
        f.feed(b"c");
        assert!(wait_until(|| rec.bytes() == b"abc"));
        let datas = rec
            .events()
            .iter()
            .filter(|e| matches!(e, Ev::Data(..)))
            .count();
        assert!(datas <= 2, "{datas} data calls");
        f.feed(b"bye");
        f.exit(0);
        assert!(wait_until(|| {
            rec.events().last() == Some(&Ev::Exit("a".into(), Some(0)))
        }));
        let ev = rec.events();
        assert_eq!(rec.bytes(), b"abcbye");
        assert!(matches!(ev[ev.len() - 2], Ev::Data(..)));
    }

    #[test]
    fn an_exit_without_end_of_file_still_reports() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), rec.clone(), None, None));
        sp.made()[0].exit(0);
        assert!(wait_until(|| rec
            .events()
            .contains(&Ev::Exit("a".into(), Some(0)))));
        assert!(wait_until(|| m.live_pids().is_empty()));
    }

    #[test]
    fn the_warm_banner_is_replayed_and_capped() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        m.prewarm("C:\\home", Some("pwsh"), None);
        let mut big = vec![b'x'; 70_000];
        big[0] = b'F';
        sp.made()[0].feed(&big);
        assert!(wait_until(|| m.output_ticks() >= 2));
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("tab", "C:\\home", Some("pwsh"), rec.clone(), None, None));
        let first = rec.events().into_iter().next().expect("a first data");
        let Ev::Data(_, bytes) = first else {
            panic!("first event is not data")
        };
        assert!(bytes.len() <= 65_536);
        assert_eq!(bytes[0], b'F');
    }

    // Rule 1120: a spare whose kept output asked the terminal something is adopted as before, and the tab gets
    // that output without the question outside Windows (an answer now would be read as typing); Windows hands it
    // over unchanged.
    #[test]
    fn a_spare_that_asked_the_terminal_is_adopted_without_its_question() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        m.prewarm("C:\\home", Some("pwsh"), None);
        sp.made()[0].feed(b"PS C:\\home> \x1b[6n\x1b[?2004h");
        assert!(wait_until(|| m.output_ticks() >= 1));
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("tab", "C:\\home", Some("pwsh"), rec.clone(), None, None));
        assert_eq!(sp.made().len(), 1, "the spare is adopted");
        assert!(wait_until(|| !rec.events().is_empty()));
        let Some(Ev::Data(_, bytes)) = rec.events().into_iter().next() else {
            panic!("first event is not data")
        };
        if cfg!(windows) {
            assert_eq!(bytes, b"PS C:\\home> \x1b[6n\x1b[?2004h");
        } else {
            assert_eq!(bytes, b"PS C:\\home> \x1b[?2004h");
        }
        m.prewarm("C:\\home", Some("pwsh"), None);
        assert_eq!(sp.made().len(), 2, "and its shell is prewarmed again");
    }

    // Rule 1120: a question split over two reads is still taken out, since the whole kept output is read at
    // adoption.
    #[test]
    fn a_question_split_over_two_reads_is_taken_out_too() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        m.prewarm("C:\\home", Some("pwsh"), None);
        sp.made()[0].feed(b"PS> \x1b[");
        assert!(wait_until(|| m.output_ticks() >= 1));
        sp.made()[0].feed(b"6nok");
        assert!(wait_until(|| m.output_ticks() >= 2));
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("tab", "C:\\home", Some("pwsh"), rec.clone(), None, None));
        let data: Vec<u8> = rec
            .events()
            .into_iter()
            .filter_map(|e| match e {
                Ev::Data(_, b) => Some(b),
                _ => None,
            })
            .flatten()
            .collect();
        if !cfg!(windows) {
            assert_eq!(data, b"PS> ok");
        }
    }

    fn banner_of(rec: &RecSink) -> Vec<u8> {
        match rec.events().into_iter().next().expect("a first data") {
            Ev::Data(_, bytes) => bytes,
            _ => panic!("first event is not data"),
        }
    }

    #[test]
    fn a_spare_answers_the_opening_cursor_question_once_and_the_tab_is_not_asked_again() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        m.prewarm("C:\\home", Some("pwsh"), None);
        sp.made()[0].feed(b"\x1b[1t\x1b[6n\x1b[c\x1b[?1004h");
        assert!(wait_until(|| sp.made()[0].written() == b"\x1b[1;1R"));
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("tab", "C:\\home", Some("pwsh"), rec.clone(), None, None));
        if cfg!(windows) {
            assert_eq!(banner_of(&rec), b"\x1b[1t\x1b[c\x1b[?1004h");
        } else {
            // Outside Windows the questions left in the banner are taken out as well (rule 1120).
            assert_eq!(banner_of(&rec), b"\x1b[1t\x1b[?1004h");
        }
    }

    #[test]
    fn a_spare_answers_only_the_opening_question() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        m.prewarm("C:\\home", Some("pwsh"), None);
        sp.made()[0].feed(b"\x1b[6n");
        assert!(wait_until(|| sp.made()[0].written() == b"\x1b[1;1R"));
        sp.made()[0].feed(b"\x1b[6n");
        assert!(wait_until(|| m.output_ticks() >= 2));
        std::thread::sleep(Duration::from_millis(100)); // the second batch reaches the banner
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("tab", "C:\\home", Some("pwsh"), rec.clone(), None, None));
        if cfg!(windows) {
            assert_eq!(banner_of(&rec), b"\x1b[6n");
            assert_eq!(sp.made()[0].written(), b"\x1b[1;1R");
        } else {
            // Outside Windows the spare's grid answered the second question too, at once (rule 1120), and the
            // banner is empty without it.
            std::thread::sleep(Duration::from_millis(100));
            assert!(rec.events().iter().all(|e| !matches!(e, Ev::Data(..))));
            assert_eq!(sp.made()[0].written(), b"\x1b[1;1R\x1b[1;1R");
        }
    }

    #[test]
    fn a_cursor_question_after_output_waits_for_the_tab_that_can_answer_it() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        m.prewarm("C:\\home", Some("pwsh"), None);
        sp.made()[0].feed(b"PS>\x1b[6n");
        assert!(wait_until(|| m.output_ticks() >= 1));
        std::thread::sleep(Duration::from_millis(100)); // the batch reaches the banner, where a wrong answer would go out
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("tab", "C:\\home", Some("pwsh"), rec.clone(), None, None));
        if cfg!(windows) {
            assert_eq!(banner_of(&rec), b"PS>\x1b[6n");
            assert!(sp.made()[0].written().is_empty());
        } else {
            // Outside Windows the spare's own grid answered where the prompt left the cursor when it was asked,
            // and the question is not handed to the tab to be answered again, late (rule 1120).
            assert_eq!(banner_of(&rec), b"PS>");
            assert_eq!(sp.made()[0].written(), b"\x1b[1;4R");
        }
    }

    #[test]
    fn a_shell_started_for_a_tab_leaves_the_question_to_the_tab() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("tab", "C:\\home", Some("pwsh"), rec.clone(), None, None));
        sp.made()[0].feed(b"\x1b[6n");
        assert!(wait_until(|| !rec.events().is_empty()));
        assert_eq!(banner_of(&rec), b"\x1b[6n");
        assert!(sp.made()[0].written().is_empty());
    }

    /// Rule 1827: a new Claude with a first message starts a shell of its own (never the warm spare, whose environment is
    /// set), its message in the environment and nowhere else. A shell that cannot take it starts nothing.
    #[test]
    fn a_first_message_starts_its_own_shell_and_travels_in_the_environment() {
        let sp = FakeSpawner::new();
        let def = |id: &str| ShellDef {
            id: id.into(),
            name: id.into(),
            exe: format!("{id}.exe"),
            args: vec!["-NoLogo".into(), "-Command".into(), "hook".into()],
        };
        let m = mgr_with(
            &sp,
            FakeShells::with(vec![def("pwsh"), def("wsl-x")]),
            fast(),
        );
        m.prewarm("C:\\home", Some("pwsh"), None);
        let first = FirstStart::new("C:\\home", true, Some("say \"hi\" & go")).unwrap();
        assert!(m.reserve("tab"));
        assert!(m.spawn_first_reserved("tab", "C:\\home", Some("pwsh"), null(), &first, None));
        assert_eq!(sp.made().len(), 2);
        let spec = sp.made()[1].spec();
        assert!(!spec.args.join(" ").contains("say"), "{:?}", spec.args);
        let has = |k: &str| spec.env.iter().filter(|(n, _)| n == k).count();
        assert_eq!(
            (has("FLARE_FIRST_MESSAGE"), has("FLARE_FIRST_NAME")),
            (1, 1)
        );
        assert!(m.reserve("other"));
        assert!(!m.spawn_first_reserved("other", "C:\\x", Some("wsl-x"), null(), &first, None));
        assert_eq!(sp.made().len(), 2);
    }

    /// A fork starts a shell of its own (never the warm spare), the id in the environment only, and types nothing. A bad
    /// id or a shell with no fork line starts nothing at all, and leaves the tab's id free.
    #[test]
    fn a_fork_starts_its_own_shell_and_a_bad_id_starts_none() {
        let sp = FakeSpawner::new();
        let def = |id: &str| ShellDef {
            id: id.into(),
            name: id.into(),
            exe: format!("{id}.exe"),
            args: vec!["-NoLogo".into(), "-Command".into(), "hook".into()],
        };
        let m = mgr_with(
            &sp,
            FakeShells::with(vec![def("pwsh"), def("wsl-x")]),
            fast(),
        );
        m.prewarm("C:\\home", Some("pwsh"), None);
        let id = "5a1d0c2e-1111-4222-8333-94445555a666";
        let fork = |tab: &str, shell: &str, of: &str| {
            assert!(m.reserve(tab), "{tab} {of:?}");
            m.spawn_fork_reserved(tab, "C:\\home", Some(shell), null(), of, None)
        };
        for bad in ["", "x; calc", "codex:last", "abcdef01"] {
            assert!(!fork("bad", "pwsh", bad), "{bad:?}");
        }
        assert!(!fork("bad", "wsl-x", id));
        assert_eq!(sp.made().len(), 1, "only the spare");
        assert!(fork("tab", "pwsh", id));
        assert_eq!(sp.made().len(), 2);
        assert!(!sp.made()[0].killed());
        let line = sp.made()[1].spec().args.join(" ");
        assert!(line.contains("claude --resume $r --fork-session"), "{line}");
        assert!(!line.contains(id), "{line}");
        assert_eq!(env_of(&sp, 1, "FLARE_RESUME_ID").as_deref(), Some(id));
        assert!(sp.made()[1].written().is_empty());
    }

    #[test]
    fn a_warm_shell_is_never_adopted_for_a_resume() {
        let sp = FakeSpawner::new();
        let def = ShellDef {
            id: "pwsh".into(),
            name: "PowerShell 7".into(),
            exe: "pwsh.exe".into(),
            args: vec!["-NoLogo".into(), "-Command".into(), "hook".into()],
        };
        let m = mgr_with(&sp, FakeShells::with(vec![def]), fast());
        m.prewarm("C:\\home", Some("pwsh"), None);
        let id = "5a1d0c2e-1111-4222-8333-94445555a666";
        assert!(m.spawn("tab", "C:\\home", Some("pwsh"), null(), Some(id), None));
        assert_eq!(sp.made().len(), 2);
        assert!(!sp.made()[0].killed());
        let spec = sp.made()[1].spec();
        assert!(spec.args.iter().any(|a| a.contains("claude --resume")));
        assert!(!spec.args.iter().any(|a| a.contains(id)));
        assert!(
            spec.env
                .contains(&("FLARE_RESUME_ID".to_string(), id.to_string()))
        );
    }

    #[test]
    fn at_most_two_warm_shells_one_per_root() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        m.prewarm("C:\\a", Some("pwsh"), None);
        m.prewarm("C:\\b", Some("pwsh"), None);
        m.prewarm("C:\\c", Some("pwsh"), None);
        assert_eq!(sp.made().len(), 3);
        assert!(wait_until(|| sp.made()[0].killed()));
        assert!(!sp.made()[1].killed());
        assert!(!sp.made()[2].killed());
        m.prewarm("C:\\C", Some("pwsh"), None);
        assert_eq!(sp.made().len(), 3);
    }

    #[test]
    fn kill_warm_kills_every_spare() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        m.prewarm("C:\\a", Some("pwsh"), None);
        m.prewarm("C:\\b", Some("pwsh"), None);
        m.kill_warm(None);
        assert!(wait_until(|| sp.made().iter().all(|f| f.killed())));
    }

    #[test]
    fn the_spares_in_a_folder_end_and_the_others_stay() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        m.prewarm("C:\\r\\W", Some("pwsh"), None);
        m.prewarm("C:\\r\\w2", Some("pwsh"), None);
        assert!(m.drop_warm_under(&|f| f == "c:\\r\\w"));
        // It waited: the shell is gone when the call answers.
        assert!(sp.made()[0].killed());
        assert_eq!(m.shells_dying(), 0);
        assert!(m.drop_warm_under(&|_| false));
        assert!(!sp.made()[1].killed());
        // The other one is still a spare: asking for it again starts nothing.
        m.prewarm("C:\\r\\w2", Some("pwsh"), None);
        assert_eq!(sp.made().len(), 2);
    }

    fn tab_id_of(f: &crate::fake::FakeState) -> String {
        f.spec()
            .env
            .iter()
            .find(|(k, _)| k == "FLARE_TAB_ID")
            .map(|(_, v)| v.clone())
            .expect("FLARE_TAB_ID")
    }

    #[test]
    fn every_shell_gets_its_own_tab_token() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), null(), None, None));
        assert!(m.spawn("b", "C:\\x", Some("pwsh"), null(), None, None));
        let (ta, tb) = (tab_id_of(&sp.made()[0]), tab_id_of(&sp.made()[1]));
        assert_eq!(ta.len(), 32);
        assert!(ta.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(ta, tb);
        assert_eq!(m.tab_token("a"), Some(ta));
        assert_eq!(m.tab_token("b"), Some(tb));
        m.prewarm("C:\\home", Some("pwsh"), None);
        let warm_token = tab_id_of(&sp.made()[2]);
        assert!(m.spawn("tab", "C:\\home", Some("pwsh"), null(), None, None));
        assert_eq!(m.tab_token("tab"), Some(warm_token));
    }

    /// A tab's shell is always told its id; only a manager asked to hide it leaves it out, an inherited one too.
    #[test]
    fn the_tab_id_is_left_out_only_when_asked() {
        assert!(!SessionOptions::default().hide_tab_id);
        for hide in [false, true] {
            let sp = FakeSpawner::new();
            let opts = SessionOptions {
                hide_tab_id: hide,
                base_env: Some(vec![("FLARE_TAB_ID".into(), "outer".into())]),
                ..fast()
            };
            let m = mgr_with(&sp, FakeShells::new(), opts);
            assert!(m.spawn("a", "C:\\x", Some("pwsh"), null(), None, None));
            let told = env_value(&sp.made()[0], "FLARE_TAB_ID");
            assert_ne!(told.as_deref(), Some("outer"));
            assert_eq!(told.is_none(), hide);
        }
    }

    fn ctl_opts() -> SessionOptions {
        SessionOptions {
            ctl: Some(CtlInstance {
                pipe: "\\\\.\\pipe\\flare-ctl-test".into(),
                pid: 4242,
                mcp_exe: Some("C:\\Flare\\flare-mcp.exe".into()),
            }),
            base_env: Some(vec![(
                "FLARE_TAB_TOKEN".to_string(),
                "inherited-from-the-user".to_string(),
            )]),
            ..fast()
        }
    }

    fn env_value(f: &crate::fake::FakeState, key: &str) -> Option<String> {
        f.spec()
            .env
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    #[test]
    fn every_shell_gets_its_own_unguessable_control_token_and_the_pipe() {
        let sp = FakeSpawner::new();
        let m = mgr_with(&sp, FakeShells::new(), ctl_opts());
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), null(), None, None));
        assert!(m.spawn("b", "C:\\x", Some("pwsh"), null(), None, None));
        let (fa, fb) = (Arc::clone(&sp.made()[0]), Arc::clone(&sp.made()[1]));
        let (ta, tb) = (
            env_value(&fa, "FLARE_TAB_TOKEN").expect("a token"),
            env_value(&fb, "FLARE_TAB_TOKEN").expect("a token"),
        );
        // 64 hex digits from two random UUIDs: far more than 128 bits, different every time.
        for t in [&ta, &tb] {
            assert_eq!(t.len(), 64);
            assert!(t.chars().all(|c| c.is_ascii_hexdigit()), "{t}");
        }
        assert_ne!(ta, tb);
        assert_ne!(
            ta, "inherited-from-the-user",
            "the user's own value is overwritten"
        );
        // The secret is not the tab's public id, and neither is derivable from the other.
        assert_ne!(Some(ta.clone()), env_value(&fa, "FLARE_TAB_ID"));
        assert!(!ta.contains(&tab_id_of(&fa)));
        for f in [&fa, &fb] {
            assert_eq!(
                env_value(f, "FLARE_CTL_PIPE").as_deref(),
                Some("\\\\.\\pipe\\flare-ctl-test")
            );
            assert_eq!(
                env_value(f, "FLARE_MCP_EXE").as_deref(),
                Some("C:\\Flare\\flare-mcp.exe")
            );
        }
        assert_eq!(m.tab_for_ctl_token(&ta).as_deref(), Some("a"));
        assert_eq!(m.tab_for_ctl_token(&tb).as_deref(), Some("b"));
        // An agent beside the shell of a tab speaks for that tab, once its shell runs.
        let e = m.agent_env("a").expect("a shell runs");
        assert_eq!(e.tab, tab_id_of(&fa));
        let ctl = e.ctl.expect("the channel");
        assert_eq!((ctl.tab_token, ctl.pipe.contains("ctl-test")), (ta, true));
        assert!(m.agent_env("c").is_none());
        m.kill("b");
        assert!(m.agent_env("b").is_none());
    }

    #[test]
    fn an_unknown_empty_or_partial_token_names_no_tab() {
        let sp = FakeSpawner::new();
        let m = mgr_with(&sp, FakeShells::new(), ctl_opts());
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), null(), None, None));
        let ta = env_value(&sp.made()[0], "FLARE_TAB_TOKEN").unwrap();
        for bad in [
            "",
            "a",
            "inherited-from-the-user",
            &ta[..63],
            &format!("{ta}0"),
            &ta.to_uppercase(),
            // The public id of the tab is not its secret.
            &tab_id_of(&sp.made()[0]),
            "a-tab-id",
        ] {
            assert_eq!(m.tab_for_ctl_token(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_closed_tab_s_token_stops_working_and_a_new_shell_gets_a_fresh_one() {
        let sp = FakeSpawner::new();
        let m = mgr_with(&sp, FakeShells::new(), ctl_opts());
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), null(), None, None));
        let first = env_value(&sp.made()[0], "FLARE_TAB_TOKEN").unwrap();
        m.kill("a");
        assert_eq!(m.tab_for_ctl_token(&first), None);
        // The same tab id again (a restore after a relaunch does exactly this): a new secret.
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), null(), None, None));
        let second = env_value(&sp.made()[1], "FLARE_TAB_TOKEN").unwrap();
        assert_ne!(first, second);
        assert_eq!(m.tab_for_ctl_token(&first), None);
        assert_eq!(m.tab_for_ctl_token(&second).as_deref(), Some("a"));
    }

    #[test]
    fn a_warm_spare_belongs_to_no_tab_until_one_adopts_it() {
        let sp = FakeSpawner::new();
        let m = mgr_with(&sp, FakeShells::new(), ctl_opts());
        m.prewarm("C:\\home", Some("pwsh"), None);
        let token = env_value(&sp.made()[0], "FLARE_TAB_TOKEN").unwrap();
        assert_eq!(m.tab_for_ctl_token(&token), None);
        assert!(m.spawn("tab", "C:\\home", Some("pwsh"), null(), None, None));
        assert_eq!(m.tab_for_ctl_token(&token).as_deref(), Some("tab"));
    }

    #[test]
    fn a_channel_that_did_not_start_leaves_no_control_variable_in_a_new_shell() {
        let sp = FakeSpawner::new();
        let up = Arc::new(AtomicBool::new(false));
        let opts = SessionOptions {
            ctl_up: Some(Arc::clone(&up)),
            ..ctl_opts()
        };
        let m = mgr_with(&sp, FakeShells::new(), opts);
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), null(), None, None));
        let f = Arc::clone(&sp.made()[0]);
        for k in [
            "FLARE_TAB_TOKEN",
            "FLARE_CTL_PIPE",
            "FLARE_CTL_PID",
            "FLARE_MCP_EXE",
        ] {
            assert_eq!(env_value(&f, k), None, "{k}");
        }
        // Once the server is serving, the next shell is told.
        up.store(true, Ordering::Release);
        assert!(m.spawn("b", "C:\\x", Some("pwsh"), null(), None, None));
        let f = Arc::clone(&sp.made()[1]);
        assert_eq!(env_value(&f, "FLARE_CTL_PID").as_deref(), Some("4242"));
        assert!(env_value(&f, "FLARE_TAB_TOKEN").is_some());
    }

    #[test]
    fn with_no_channel_no_control_variable_is_set() {
        let sp = FakeSpawner::new();
        let opts = SessionOptions {
            base_env: Some(vec![("FLARE_CTL_PIPE".into(), "x".into())]),
            ..fast()
        };
        let m = mgr_with(&sp, FakeShells::new(), opts);
        assert!(spawn_a(&m));
        let f = Arc::clone(&sp.made()[0]);
        for k in [
            "FLARE_TAB_TOKEN",
            "FLARE_CTL_PIPE",
            "FLARE_CTL_PID",
            "FLARE_MCP_EXE",
        ] {
            assert_eq!(env_value(&f, k), None, "{k}");
        }
        assert_eq!(m.tab_for_ctl_token("x"), None);
    }

    #[test]
    fn the_secret_compare_looks_at_every_byte() {
        assert!(same_secret("abc", "abc"));
        assert!(!same_secret("abc", "abd"));
        assert!(!same_secret("abc", "ab"));
        assert!(!same_secret("ab", "abc"));
        assert!(same_secret("", ""));
    }

    /// Rule 1133: a restored Mac zsh tab gets the plain login shell and the id in its environment
    /// (the integration runs `claude --resume`); before, the resume was dropped for zsh and bash.
    #[test]
    fn a_mac_zsh_resume_carries_the_id_into_the_login_shell() {
        let sp = FakeSpawner::new();
        let def = ShellDef {
            id: "zsh".into(),
            name: "zsh".into(),
            exe: "/bin/zsh".into(),
            args: vec!["-l".into()],
        };
        let m = mgr_with(&sp, FakeShells::with(vec![def]), fast());
        m.prewarm("/Users/me", Some("zsh"), None);
        let id = "5a1d0c2e-1111-4222-8333-94445555a666";
        assert!(m.spawn("tab", "/Users/me", Some("zsh"), null(), Some(id), None));
        assert_eq!(
            sp.made().len(),
            2,
            "a warm zsh is never adopted for a resume"
        );
        let spec = sp.made()[1].spec();
        assert_eq!(spec.exe, "/bin/zsh");
        assert_eq!(spec.args, ["-l"]);
        assert!(
            spec.env
                .contains(&("FLARE_RESUME_ID".to_string(), id.to_string()))
        );
    }

    #[test]
    fn the_environment_is_pty_env_plus_the_resume_variable() {
        let sp = FakeSpawner::new();
        let def = ShellDef {
            id: "pwsh".into(),
            name: "PowerShell 7".into(),
            exe: "pwsh.exe".into(),
            args: vec!["-Command".into(), "hook".into()],
        };
        let m = mgr_with(&sp, FakeShells::with(vec![def]), fast());
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), null(), Some("abc-1234"), None));
        let env = sp.made()[0].spec().env;
        assert!(env.contains(&("TERM".to_string(), "xterm-256color".to_string())));
        assert!(env.contains(&("COLORTERM".to_string(), "truecolor".to_string())));
        assert!(env.contains(&("FLARE_RESUME_ID".to_string(), "abc-1234".to_string())));
    }

    #[test]
    fn a_failed_spawn_registers_nothing() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        sp.fail_next_spawn();
        assert!(!spawn_a(&m));
        assert!(m.live_pids().is_empty());
        assert!(spawn_a(&m));
    }

    #[test]
    fn kill_is_remembered_until_the_exit_lands() {
        let sp = FakeSpawner::new();
        sp.set_late_exit(true);
        let m = mgr(&sp);
        assert!(spawn_a(&m));
        m.kill("a");
        assert_eq!(m.shells_dying(), 1);
        sp.made()[0].exit(1);
        assert!(wait_until(|| m.shells_dying() == 0));
    }

    #[test]
    fn cd_writes_the_line_for_powershell_and_nothing_for_wsl() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(spawn_a(&m));
        assert!(m.cd("a", "C:\\it's"));
        let f = Arc::clone(&sp.made()[0]);
        let want = b"Set-Location -LiteralPath 'C:\\it''s'\r".to_vec();
        assert!(wait_until(|| f.written() == want));
        let wsl = ShellDef {
            id: "wsl-Ubuntu".into(),
            name: "WSL: Ubuntu".into(),
            exe: "wsl.exe".into(),
            args: vec![],
        };
        let sp2 = FakeSpawner::new();
        let m2 = mgr_with(&sp2, FakeShells::with(vec![wsl]), fast());
        assert!(m2.spawn("w", "C:\\x", Some("wsl-Ubuntu"), null(), None, None));
        assert!(!m2.cd("w", "C:\\x"));
        std::thread::sleep(Duration::from_millis(30));
        assert!(sp2.made()[0].written().is_empty());
        assert!(!m.cd("nope", "C:\\x"));
    }

    #[test]
    fn output_wakes_the_ui_without_the_timer() {
        // A lone echo after a quiet spell reaches the sink long before the batch window (400 ms)
        // could end: nothing waits for a timer tick (M10 Task 68).
        let sp = FakeSpawner::new();
        let m = mgr_with(
            &sp,
            FakeShells::new(),
            SessionOptions {
                batch_window: Duration::from_millis(400),
                ..fast()
            },
        );
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), rec.clone(), None, None));
        let f = Arc::clone(&sp.made()[0]);
        f.feed(b"prompt");
        assert!(wait_until(|| rec.bytes() == b"prompt"));
        std::thread::sleep(Duration::from_millis(500));
        let t0 = Instant::now();
        f.feed(b"x");
        assert!(wait_until(|| rec.bytes() == b"promptx"));
        assert!(
            t0.elapsed() < Duration::from_millis(150),
            "the echo waited {:?}",
            t0.elapsed()
        );
    }

    /// Feeds `chunks` (`gap` apart) after a quiet spell longer than the window, `n` times, and returns
    /// how long each took to reach the sink, sorted (ms).
    fn echo_latencies(
        opts: SessionOptions,
        chunks: &[&[u8]],
        gap: Duration,
        n: usize,
    ) -> (Vec<f64>, Vec<Ev>) {
        let quiet = opts.batch_window + Duration::from_millis(30);
        let sp = FakeSpawner::new();
        let m = mgr_with(&sp, FakeShells::new(), opts);
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), rec.clone(), None, None));
        let f = Arc::clone(&sp.made()[0]);
        f.feed(b"prompt");
        assert!(wait_until(|| rec.bytes() == b"prompt"));
        let whole: Vec<u8> = chunks.concat();
        let mut lat = Vec::new();
        for _ in 0..n {
            std::thread::sleep(quiet);
            let before = rec.bytes().len();
            let t0 = Instant::now();
            for (i, c) in chunks.iter().enumerate() {
                if i > 0 {
                    std::thread::sleep(gap);
                }
                f.feed(c);
            }
            let end = Instant::now() + Duration::from_secs(3);
            while rec.bytes().len() < before + whole.len() && Instant::now() < end {
                std::hint::spin_loop();
            }
            lat.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        lat.sort_by(|a, b| a.total_cmp(b));
        (lat, rec.events())
    }

    #[test]
    fn a_single_echo_still_reaches_the_sink_within_the_budget() {
        // Rule 1189 holds back only a redraw that leaves its line half drawn: a shell's echo
        // leaves as fast as before (measured on the dev Mac 2026-11-12: p50 and p90 the same
        // before and after the change, well under a millisecond). The real window and settle time.
        let (lat, _) = echo_latencies(fast(), &[b"x"], Duration::ZERO, 40);
        let (p50, p90) = (lat[lat.len() / 2], lat[lat.len() * 9 / 10]);
        println!("lone echo to sink: p50 {p50:.3} ms, p90 {p90:.3} ms");
        assert!(p50 < 4.0, "the echo waited {p50:.3} ms (p50)");
    }

    #[test]
    fn a_prompt_redraw_reaches_the_sink_whole() {
        // Rule 1189: inquirer's erase and its text, written apart, arrive in one delivery, and leave
        // as soon as the text lands (the reader wakes the pump). The batcher's own tests hold the real
        // 2 ms settle against inquirer's measured timing on a fake clock; this one holds the session's
        // wiring on real threads, so the settle is stretched to 25 ms: a busy CI runner that stalls
        // the writer or the reader thread past 2 ms is not a quiet pty (CI run 43258287798 split 3 of
        // 20 on a macOS VM).
        let settle = Duration::from_millis(25);
        let window = Duration::from_millis(100);
        let opts = SessionOptions {
            batch_window: window,
            redraw_settle: settle,
            ..fast()
        };
        let erase: &[u8] = b"\x1b[2K\x1b[G";
        let text: &[u8] = b"\x1b[32m?\x1b[39m Email address: a";
        let (lat, events) = echo_latencies(opts, &[erase, text], Duration::from_micros(200), 12);
        let (p50, p90) = (lat[lat.len() / 2], lat[lat.len() * 9 / 10]);
        println!("prompt redraw to sink: p50 {p50:.3} ms, p90 {p90:.3} ms");
        // Before the fix every delivery ended on the erased line.
        let blank = events
            .iter()
            .filter(|e| matches!(e, Ev::Data(_, b) if b.ends_with(erase)))
            .count();
        assert_eq!(blank, 0, "{blank} deliveries ended on the erased line");
        // The text completes the line, so the pair leaves as the text lands, not after the settle.
        let settle_ms = settle.as_secs_f64() * 1000.0;
        assert!(
            p50 < settle_ms,
            "the whole line still waited {p50:.3} ms (p50)"
        );
    }

    #[test]
    fn flush_output_delivers_pending_bytes_now() {
        let sp = FakeSpawner::new();
        let m = mgr_with(
            &sp,
            FakeShells::new(),
            SessionOptions {
                batch_window: Duration::from_secs(30),
                ..fast()
            },
        );
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), rec.clone(), None, None));
        let f = Arc::clone(&sp.made()[0]);
        // The reader counts a read before it pushes it, so a flush can land between the two: flush
        // until the bytes come (the 30 s window means only a flush can deliver them).
        f.feed(b"abc");
        assert!(wait_until(|| {
            m.flush_output("a");
            rec.bytes() == b"abc"
        }));
        f.feed(b"d");
        assert!(wait_until(|| {
            m.flush_output("a");
            rec.bytes() == b"abcd"
        }));
    }

    #[test]
    fn the_key_write_does_not_block_on_a_full_pipe() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(spawn_a(&m));
        let f = Arc::clone(&sp.made()[0]);
        f.block_writes();
        let t0 = Instant::now();
        for _ in 0..200 {
            m.write("a", b"k");
        }
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "the caller waited on the pty"
        );
        assert!(f.written().is_empty() || f.written().len() <= 1);
        f.unblock_writes();
        assert!(wait_until(|| f.written().len() == 200));
    }

    #[test]
    fn queued_bytes_reach_zero_only_once_the_pty_has_them() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(spawn_a(&m));
        assert_eq!(m.queued_bytes("a"), 0);
        assert_eq!(m.queued_bytes("nope"), 0);
        let f = Arc::clone(&sp.made()[0]);
        f.block_writes();
        m.write("a", b"/compact");
        m.write("a", b"\r");
        assert_eq!(m.queued_bytes("a"), 9);
        f.unblock_writes();
        assert!(wait_until(|| m.queued_bytes("a") == 0));
        assert_eq!(f.written(), b"/compact\r");
    }

    #[test]
    fn a_resize_is_not_blocked_by_a_lingering_pty_close() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(spawn_a(&m));
        let f = Arc::clone(&sp.made()[0]);
        f.block_drop();
        f.exit(0);
        assert!(
            wait_until(|| f.drop_parked()),
            "the finisher never closed the pty"
        );
        let m2 = Arc::clone(&m);
        let h = std::thread::spawn(move || m2.resize("a", 90, 30));
        let done = settled(&h);
        f.unblock_drop();
        assert!(done, "the resize waited on the pty close");
        let _ = h.join();
    }

    #[test]
    fn writes_to_a_child_that_stopped_reading_are_bounded() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(spawn_a(&m));
        let f = Arc::clone(&sp.made()[0]);
        f.block_writes();
        let chunk = vec![b'x'; 1 << 20];
        for _ in 0..64 {
            m.write("a", &chunk);
        }
        f.unblock_writes();
        // the queue drains, and holds at most its cap plus the chunk already in flight
        assert!(wait_until(|| !f.written().is_empty()));
        std::thread::sleep(Duration::from_millis(100));
        let n = f.written().len();
        assert!(n <= WRITE_BACKLOG_MAX + (2 << 20), "wrote {n} bytes");
        // and the session still takes input afterwards
        m.write("a", b"after");
        assert!(wait_until(|| f.written().ends_with(b"after")));
    }
    #[test]
    fn write_reaches_the_pty_through_the_writer_thread() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(spawn_a(&m));
        m.write("a", b"xyz");
        m.write("nope", b"zzz");
        let f = Arc::clone(&sp.made()[0]);
        assert!(wait_until(|| f.written() == b"xyz"));
    }

    #[test]
    fn output_ticks_only_go_up() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert_eq!(m.output_ticks(), 0);
        assert!(spawn_a(&m));
        let f = Arc::clone(&sp.made()[0]);
        f.feed(b"one");
        assert!(wait_until(|| m.output_ticks() >= 1));
        f.feed(b"two");
        assert!(wait_until(|| m.output_ticks() >= 2));
        let seen = m.output_ticks();
        std::thread::sleep(Duration::from_millis(20));
        assert!(m.output_ticks() >= seen);
    }

    #[test]
    fn killing_one_tab_leaves_the_others() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), null(), None, None));
        assert!(m.spawn("b", "C:\\x", Some("pwsh"), null(), None, None));
        m.kill("a");
        let live = m.live_pids();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].0, "b");
        assert!(!sp.made()[1].killed());
    }

    #[test]
    fn late_output_for_a_closed_tab_goes_nowhere() {
        let sp = FakeSpawner::new();
        let m = mgr(&sp);
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), rec.clone(), None, None));
        m.kill("a");
        let f = Arc::clone(&sp.made()[0]);
        f.feed(b"late");
        f.exit(1);
        std::thread::sleep(Duration::from_millis(200));
        assert!(rec.events().is_empty(), "{:?}", rec.events());
    }

    #[test]
    fn a_late_exit_after_the_kill_changes_nothing() {
        let sp = FakeSpawner::new();
        sp.set_late_exit(true);
        let m = mgr(&sp);
        let rec = Arc::new(RecSink::default());
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), rec.clone(), None, None));
        m.kill("a");
        assert!(m.spawn("a", "C:\\x", Some("pwsh"), rec.clone(), None, None));
        sp.made()[0].exit(1);
        std::thread::sleep(Duration::from_millis(100));
        let live = m.live_pids();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].0, "a");
        assert!(rec.events().is_empty());
    }
}

/// Remote sessions PR 3: a remote tab's session in the manager.
#[cfg(test)]
mod remote_tests {
    use super::*;
    use crate::fake::{FakeRemote, FakeShells, FakeSpawner};
    use crate::pty::RoutingSpawner;
    use crate::remote_pty::{Leaving, RemoteLive, RemoteSpec};

    struct NullSink;
    impl SessionSink for NullSink {
        fn data(&self, _: &str, _: Vec<u8>) {}
        fn exit(&self, _: &str, _: Option<u32>) {}
    }

    fn rig() -> (Arc<SessionManager>, Arc<FakeSpawner>, Arc<FakeRemote>) {
        let local = FakeSpawner::new();
        let remote = FakeRemote::new();
        let spawner = Arc::new(RoutingSpawner {
            local: local.clone(),
            remote: remote.clone(),
        });
        let opts = SessionOptions {
            ctl: Some(CtlInstance {
                pipe: "\\\\.\\pipe\\flare-ctl-test".into(),
                pid: 7,
                mcp_exe: None,
            }),
            base_env: Some(vec![("SECRET_HERE".into(), "x".into())]),
            ..SessionOptions::default()
        };
        (
            SessionManager::new(spawner, FakeShells::new(), opts),
            local,
            remote,
        )
    }

    fn spec(machine: &str) -> RemoteSpec {
        RemoteSpec {
            machine: machine.into(),
            folder: "/Users/max/proj".into(),
            resume: None,
            past: None,
            live: RemoteLive::default(),
        }
    }

    fn spawn_remote(m: &SessionManager, id: &str) -> bool {
        assert!(m.reserve(id));
        m.spawn_remote_reserved(id, spec("mac"), Arc::new(NullSink))
    }

    fn wait_until(f: impl Fn() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        f()
    }

    /// Rules 287, 290, 291: a remote tab owns a remote pty, never a local shell or a warm spare, and carries no token,
    /// no environment and no command line of this machine.
    #[test]
    fn a_remote_tab_never_starts_a_local_shell_or_takes_a_spare_and_carries_no_token() {
        let (m, local, remote) = rig();
        m.prewarm("/Users/max/proj", Some("pwsh"), None);
        assert_eq!(local.made().len(), 1, "the spare");
        assert!(spawn_remote(&m, "r1"));
        assert_eq!(local.made().len(), 1, "no local shell, the spare not taken");
        let made = remote.made();
        assert_eq!(made.len(), 1);
        let s = &made[0].0;
        assert!(
            s.exe.is_empty() && s.args.is_empty() && s.env.is_empty(),
            "{s:?}"
        );
        assert_eq!(s.cwd, "/Users/max/proj");
        assert_eq!(s.remote.as_ref().unwrap().machine, "mac");
        assert_eq!(m.ctl_token("r1").as_deref(), Some(""));
        assert_eq!(m.tab_for_ctl_token(""), None);
        assert_eq!(m.shell_of("r1").as_deref(), Some(REMOTE_SHELL_ID));
        assert!(m.is_remote("r1"));
        assert!(m.live_pids().iter().all(|(id, _)| id != "r1"));
        assert!(!m.cd("r1", "/tmp"));
    }

    /// Rule 279: typing goes as intents, and the emulator's answers never leave this machine.
    #[test]
    fn typing_reaches_the_link_as_intents_and_replies_stay_here() {
        let (m, _local, remote) = rig();
        assert!(spawn_remote(&m, "r1"));
        let io = remote.made()[0].1.clone();
        m.write_reply("r1", b"\x1b[1;1R\x1b[?1;2c");
        m.write("r1", b"ls\r");
        let mut got = Vec::new();
        let end = Instant::now() + Duration::from_secs(3);
        while got.len() < 2 && Instant::now() < end {
            got.extend(io.take_outgoing(Duration::from_millis(20)).intents);
        }
        assert_eq!(
            got,
            vec![
                crate::handle::RemoteIntent::Text("ls".into()),
                crate::handle::RemoteIntent::Key(crate::keys::KeyEvent::new("Enter", "Enter")),
            ]
        );
    }

    /// Rule 288: the quit detaches a remote tab and kills a local shell; closing the tab closes the session.
    #[test]
    fn the_quit_detaches_a_remote_tab_and_a_close_closes_it() {
        let (m, local, remote) = rig();
        assert!(spawn_remote(&m, "r1"));
        assert!(spawn_remote(&m, "r2"));
        assert!(m.spawn("l1", "C:\\x", Some("pwsh"), Arc::new(NullSink), None, None));
        m.kill("r1");
        m.kill_all();
        let t = Instant::now();
        assert!(m.shells_gone(Duration::from_secs(3)));
        assert!(
            t.elapsed() < Duration::from_secs(1),
            "a remote tab never holds the quit"
        );
        let made = remote.made();
        assert_eq!(made[0].1.leaving(), Some(Leaving::Close));
        assert_eq!(made[1].1.leaving(), Some(Leaving::Detach));
        assert!(local.made()[0].killed());
    }

    /// Rule 288: a quit or a "Hide here only" that overtakes a remote tab still starting lets it go and leaves the host
    /// session running; only a close made while it starts closes it (macOS CI, 2026-11-13: the quit closed it).
    #[test]
    fn a_remote_tab_ended_while_it_starts_closes_only_on_a_close() {
        for (how, want) in [
            ("quit", Leaving::Detach),
            ("hide", Leaving::Detach),
            ("close", Leaving::Close),
            ("close then quit", Leaving::Close),
        ] {
            let (m, _local, remote) = rig();
            remote.hold();
            assert!(m.reserve("r1"));
            let m2 = Arc::clone(&m);
            let t = std::thread::spawn(move || {
                m2.spawn_remote_reserved("r1", spec("mac"), Arc::new(NullSink))
            });
            assert!(wait_until(|| remote.made().len() == 1), "{how}");
            match how {
                "quit" => m.kill_all(),
                "hide" => m.leave("r1"),
                "close" => m.kill("r1"),
                _ => {
                    m.kill("r1");
                    m.kill_all();
                }
            }
            remote.release();
            assert!(!t.join().unwrap(), "{how}: the tab never registers");
            assert!(m.shells_gone(Duration::from_secs(3)), "{how}");
            assert_eq!(remote.made()[0].1.leaving(), Some(want), "{how}");
            assert!(!m.is_remote("r1"), "{how}");
        }
    }

    /// The host session ended: the tab hears the exit as a local shell's.
    #[test]
    fn a_finished_remote_session_is_an_exit() {
        let (m, _local, remote) = rig();
        assert!(spawn_remote(&m, "r1"));
        let io = remote.made()[0].1.clone();
        io.push_output(b"bye\r\n");
        io.finish(Some(0));
        assert!(wait_until(|| !m.is_remote("r1")));
    }
}
