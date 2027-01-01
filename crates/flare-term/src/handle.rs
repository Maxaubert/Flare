//! TermHandle: one tab's terminal (emulator + session + input encoding + wake).
//!
//! Output arrives on the session's delivery thread (`SessionSink::data`), is parsed under alacritty's
//! FAIR lock in slices of at most 64 KiB (so the UI's `snapshot` gets its turn between slices), and
//! every reply the emulator makes goes back to the pty without counting as typing (rule 9, rule 10).

use crate::emulator::{DecorReq, Emulator, ModeSnapshot, TermEvent};
use crate::keys::KeyEvent;
use crate::replies::bell_gate;
use crate::screen_reader::ScreenReader;
use crate::session::{SessionManager, SessionSink};
use crate::wheel::{WheelAction, WheelContext, wheel_action};
use alacritty_terminal::sync::FairMutex;
use flare_agent::reveal::{self, RevealState};
use flare_render::decor::Decor;
use flare_shells::env::PluginEnv;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Instant;

/// The largest slice of output parsed under one hold of the emulator lock.
const SLICE: usize = 64 * 1024;
/// The rows a copy worker reads under one hold of the emulator lock (the lock is let go between them).
pub const CHUNK_ROWS: usize = 250;

/// Where the cursor stood when one parsed slice of output ended (screen row, column, and when, on the
/// monotonic clock). A frame may show only the last of several such stops; the caret hold needs each
/// of them. `at` is an `Instant` so the UI compares it with its key times on one clock: a wall-clock
/// stop never fell inside a key's hold window, so every stop was dropped (rule 1206).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorStop {
    pub line: i32,
    pub col: usize,
    pub at: Instant,
}

/// The most stops kept between two frames.
const STOPS_KEPT: usize = 64;

/// What a plugin that holds `input` may write into a shell (rule 2): a typed intent, never raw bytes. A paste goes
/// the way the person's paste goes; an Enter is the carriage return that sends what was pasted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginInput<'a> {
    Paste(&'a str),
    Enter,
    /// One digit key, 1 to 9, that picks a numbered choice of the question on screen (`tabs.answer`, session bridge
    /// phase 3): typed as a key, never a paste. Only the app's answer path sends it, after it read the choices on
    /// screen; anything outside 1 to 9 writes nothing. A remote tab takes none of
    /// the answer keys here: they go as `Errand::Answer`, which is never kept for later (rule 2111).
    Choose(u8),
    /// One key of a form answer (`tabs.answer` with several answers, a typed answer or the review; session bridge
    /// forms): an arrow, Space or Enter, encoded with the tab's cursor-key mode. Only the app's answer path sends it,
    /// one key per step, after it read the form's page on screen.
    Key(flare_agent::form_widget::FormKey),
    /// The words of a typed answer, typed as keys (never a paste) into the form's "Type something" row the app found
    /// the cursor on. A text with any control character, or longer than a typed answer may be, writes nothing.
    Type(&'a str),
}

/// A sentence Flare types into an idle Claude by itself, when a Settings switch asks for it (rule 2). It holds
/// only fixed words and a checked number, so no text from GitHub or from any other place can be typed through it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixedLine {
    /// Goes on after a usage limit.
    Continue,
    /// News of the tab's own pull request: which of the three happened.
    PullRequest {
        number: NonZeroU32,
        checks: bool,
        conflict: bool,
        review: bool,
    },
}

impl FixedLine {
    /// The words, with no Enter. No `#`, `@`, `/` or `!`: these open a menu or a mode in Claude's box. Empty for a pull
    /// request with nothing to tell, which is never typed.
    pub fn text(self) -> String {
        match self {
            FixedLine::Continue => "Continue where you left off.".to_string(),
            FixedLine::PullRequest {
                number,
                checks,
                conflict,
                review,
            } => {
                let parts: Vec<&str> = [
                    (checks, "checks failed"),
                    (conflict, "merge conflict"),
                    (
                        review,
                        "new review or comment from a member or collaborator",
                    ),
                ]
                .into_iter()
                .filter_map(|(on, words)| on.then_some(words))
                .collect();
                if parts.is_empty() {
                    return String::new();
                }
                format!(
                    "Pull request {number}: {}. Please look into it.",
                    parts.join(", ")
                )
            }
        }
    }
}

/// What the session rows type (rules 2, 1381 and 1722): fixed words, never caller text. `Exit` ends an idle Claude, Codex
/// or agy (rule 1813) the way the person's `/exit` does (its Enter is a separate `Enter`, a moment later); `Compact` is `/compact`, its Enter
/// a separate `Enter` the same way; `Interrupt` is the agent's own Escape ("esc to interrupt"); `Start` types the start
/// line of `flare_shells::resume::typed_start_line` and its Enter at a shell's prompt, the id checked again here.
/// `AccountExit` presses `n` on Claude's "This session belongs to another account" dialog (`n to exit`, rule 1623).
/// `RemoteControl`, `RemoteControlOff` and `RemoteControlClear` are the Remote Control rows' (rules 1522, 1523 and 1812):
/// the command `/remote-control`, its argument ` off`, and the Ctrl+U that takes the command out of the box again.
/// `Line` is a sentence Flare types by itself ([`FixedLine`]), its Enter a separate `Enter` too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionKey<'a> {
    Exit,
    Compact,
    AccountExit,
    Enter,
    Interrupt,
    RemoteControl,
    RemoteControlOff,
    RemoteControlClear,
    Line(FixedLine),
    Start {
        shell: &'a str,
        resume: Option<&'a str>,
        /// `--allow-account-switch` on a resume (rule 1543): this PC has more than one Claude account.
        switch: bool,
    },
}

impl SessionKey<'_> {
    /// The bytes of a fixed key (all but `Start`, whose line is made for its shell, and `Line`, whose words are
    /// [`FixedLine::text`]). The one table `session_key`
    /// writes from, so a test can hold it against the keys plan step 0 measured.
    pub fn fixed_bytes(&self) -> Option<&'static [u8]> {
        match self {
            SessionKey::Exit => Some(b"/exit"),
            SessionKey::Compact => Some(b"/compact"),
            SessionKey::AccountExit => Some(b"n"),
            SessionKey::Enter => Some(b"\r"),
            SessionKey::Interrupt => Some(b"\x1b"),
            SessionKey::RemoteControl => Some(b"/remote-control"),
            SessionKey::RemoteControlOff => Some(b" off"),
            SessionKey::RemoteControlClear => Some(b"\x15"),
            SessionKey::Line(_) | SessionKey::Start { .. } => None,
        }
    }
}

/// What a remote viewer typed on a host tab (remote sessions PR 2, rule 279): the second typed path beside the plugin's,
/// never raw bytes. A key goes through the same encoder a local key does, with this tab's modes; a text holds no
/// control character (one that does is dropped); a paste is sanitised and goes the way a local paste goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteIntent {
    Key(KeyEvent),
    Text(String),
    Paste(String),
    /// A mouse event over a cell (rule 1317): a report on the host only while its program asked for one.
    Mouse(RemoteMouse),
}

/// What the pointer did in a remote mouse intent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteMouseAct {
    Press,
    Release,
    Motion,
    WheelUp,
    WheelDown,
}

/// One mouse event a remote viewer's terminal reported (rule 1317): the act, the button (None for a wheel and for a
/// motion with no button held), the 0-based cell and the modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemoteMouse {
    pub act: RemoteMouseAct,
    pub button: Option<crate::mouse_report::MouseButton>,
    pub col: u16,
    pub row: u16,
    pub mods: crate::mouse_report::MouseMods,
}

impl RemoteMouse {
    pub fn is_motion(&self) -> bool {
        self.act == RemoteMouseAct::Motion
    }
}

/// Who typed last in a tab: this machine (the person, dictation, a plugin) or a remote viewer. The size of a tab follows
/// the last typist (rule 282).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typist {
    Local,
    Remote,
}

/// Whether these typed bytes can end an agent: a line that was sent, Ctrl+C or Ctrl+D. Not an escape sequence, so not a
/// bracketed paste either.
fn may_end_agent(bytes: &[u8]) -> bool {
    !bytes.starts_with(b"\x1b") && bytes.iter().any(|b| matches!(b, b'\r' | 3 | 4))
}

const TYPIST_NONE: u8 = 0;
const TYPIST_LOCAL: u8 = 1;
const TYPIST_REMOTE: u8 = 2;

/// A tab's screen and the history above it as text, with the number of the tail's next byte (`remote.snapshot`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteSnapshot {
    /// The tail's number when the text was read: `remote.output {since: seq}` goes on from here.
    pub seq: u64,
    pub cols: usize,
    pub rows: usize,
    /// Clear, home, then the lines joined by CR LF: what a fresh emulator is fed to show the same text.
    pub data: Vec<u8>,
    /// The mouse reports the program asked for when the text was read, and whether in SGR (rule 1317): the viewer's
    /// terminal takes them, so a click on a restored or caught-up tab still reaches the program.
    pub mouse: crate::click_caret::MouseTracking,
    pub sgr_mouse: bool,
    /// The program was on the alternate screen when the text was read (rule 2234): the viewer shows it on its own.
    pub alt_screen: bool,
}

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Clone, Debug, Default)]
pub struct StartOptions {
    pub root: String,
    pub shell_id: Option<String>,
    pub resume: Option<String>,
    /// The new Claude is a fork of the session `resume` names. With no session id there, no shell starts.
    pub fork: bool,
    /// A new Claude with its first message (rule 1827), in place of a resume.
    pub first: Option<flare_shells::first::FirstStart>,
    pub plugin: Option<PluginEnv>,
    /// Some for a remote tab (remote sessions PR 3): the session is the host's, shown through a `RemotePty`. The
    /// shell, the resume and the plugin are then the host's business and are not used here.
    pub remote: Option<crate::remote_pty::RemoteSpec>,
}

type Waker = Arc<dyn Fn() + Send + Sync>;
type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

struct Shared {
    id: String,
    emu: Arc<FairMutex<Emulator>>,
    mgr: Arc<SessionManager>,
    events: Mutex<Vec<TermEvent>>,
    dirty: AtomicBool,
    waker: Mutex<Option<Waker>>,
    last_typed: Mutex<Option<Instant>>,
    last_bell: Mutex<Option<u64>>,
    sync_armed: AtomicBool,
    output_pending: AtomicBool,
    t0: Instant,
    reveal: Mutex<Option<RevealState>>,
    clock: Mutex<Option<Clock>>,
    /// Where the cursor stood at the end of each parsed slice, for the IME caret hold.
    cursor_log: Mutex<Vec<CursorStop>>,
    /// Who typed last (`TYPIST_*`), read by the tab host's size owner (rule 282).
    typist: AtomicU8,
    /// The tab was started as a remote one: known before its session is there, for a paste made in that time.
    starts_remote: AtomicBool,
    /// Something typed before the session was there waits for the shell's first prompt, where it lands.
    typed_early: AtomicBool,
    /// How many times something was typed that can end an agent ([`may_end_agent`]).
    end_keys: AtomicU64,
    /// The tab is a chat: its shell gets no typing ([`TermHandle::hold_typing`]).
    held: AtomicBool,
}

impl Shared {
    /// Milliseconds on the reveal's clock: the injected one, else since the handle was made.
    fn now(&self) -> u64 {
        let c = lk(&self.clock).clone();
        match c {
            Some(f) => f(),
            None => self.t0.elapsed().as_millis() as u64,
        }
    }

    fn resuming(&self) -> bool {
        lk(&self.reveal).as_ref().is_some_and(|r| !r.revealed)
    }

    /// Applies `f` to a live reveal; queues `Revealed` once when it flips.
    fn reveal_step(&self, f: impl FnOnce(&RevealState) -> RevealState) {
        let flipped = {
            let mut g = lk(&self.reveal);
            let Some(cur) = g.as_ref().filter(|r| !r.revealed) else {
                return;
            };
            let next = f(cur);
            let flipped = next.revealed;
            *g = Some(next);
            flipped
        };
        if flipped {
            lk(&self.events).push(TermEvent::Revealed);
            self.wake();
        }
    }

    fn finish_reveal(&self) {
        self.reveal_step(reveal::reveal_now);
    }

    fn wake(&self) {
        self.dirty.store(true, Ordering::SeqCst);
        let w = lk(&self.waker).clone();
        if let Some(w) = w {
            w();
        }
    }

    /// Replies go back to the pty (not typing); a bell passes once a second; the rest is queued.
    fn handle(&self, evs: Vec<TermEvent>) {
        for ev in evs {
            match ev {
                TermEvent::Reply(b) => self.mgr.write_reply(&self.id, &b),
                TermEvent::Bell => {
                    let now = self.t0.elapsed().as_millis() as u64;
                    let mut last = lk(&self.last_bell);
                    if bell_gate(*last, now) {
                        *last = Some(now);
                        drop(last);
                        lk(&self.events).push(TermEvent::Bell);
                    }
                }
                // The first prompt after early typing holds that typing: it is told again after the prompt, so nobody
                // takes the prompt for an empty one and types a line of Flare's own behind it (rule 1381).
                TermEvent::Cwd(_) if self.typed_early.swap(false, Ordering::SeqCst) => {
                    lk(&self.events).extend([ev, TermEvent::Typed]);
                }
                other => lk(&self.events).push(other),
            }
        }
    }

    /// Counts the typed `bytes` that can end an agent, before their `Typed` is queued ([`TermHandle::end_keys`]).
    fn note_end_key(&self, bytes: &[u8]) {
        if may_end_agent(bytes) {
            self.end_keys.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Typing: `Typed` is queued and the next output queues a fresh `Output` after it.
    fn mark_typed(&self) {
        self.mark_typed_by(Typist::Local);
    }

    fn mark_typed_by(&self, by: Typist) {
        self.typist.store(
            match by {
                Typist::Local => TYPIST_LOCAL,
                Typist::Remote => TYPIST_REMOTE,
            },
            Ordering::SeqCst,
        );
        *lk(&self.last_typed) = Some(Instant::now());
        let mut evs = lk(&self.events);
        evs.push(TermEvent::Typed);
        self.output_pending.store(false, Ordering::SeqCst);
    }

    /// One `Output` per drained batch: queued only when none is waiting.
    fn note_output(&self) {
        let mut evs = lk(&self.events);
        if !self.output_pending.swap(true, Ordering::SeqCst) {
            evs.push(TermEvent::Output);
        }
    }

    fn snap_to_bottom(&self) {
        self.emu.lock().scroll_to_bottom();
        self.dirty.store(true, Ordering::SeqCst);
    }
}

/// What the session manager talks to. Weak, so a closed tab is not kept alive by its own session.
struct Sink(Weak<Shared>);

impl SessionSink for Sink {
    fn data(&self, _id: &str, bytes: Vec<u8>) {
        let Some(sh) = self.0.upgrade() else { return };
        // The reveal reads the WHOLE chunk once, so a title is never cut by a slice boundary.
        let clear_at = if sh.resuming() {
            let now = sh.now();
            let mut clear_at: Option<usize> = None;
            sh.reveal_step(|st| {
                let (next, at) = reveal::on_chunk(st, &bytes, now);
                clear_at = at;
                next
            });
            clear_at.map(|at| at.min(bytes.len()))
        } else {
            None
        };
        let was_alt = sh.emu.lock().mode().alt_screen;
        match clear_at {
            Some(at) => {
                feed_slices(&sh, &bytes[..at]);
                // The clear is the GRID's only: it is never given to the pty.
                let evs = sh.emu.lock().feed(reveal::CLEAR);
                sh.handle(
                    evs.into_iter()
                        .filter(|e| !matches!(e, TermEvent::Reply(_)))
                        .collect(),
                );
                feed_slices(&sh, &bytes[at..]);
            }
            None => feed_slices(&sh, &bytes),
        }
        if sh.resuming() {
            let now = sh.now();
            if !was_alt && sh.emu.lock().mode().alt_screen {
                sh.reveal_step(|st| reveal::on_alternate(st, now));
            }
            sh.reveal_step(|st| reveal::on_tick(st, now));
        }
        sh.note_output();
        sh.wake();
        arm_sync(&sh);
    }

    fn exit(&self, _id: &str, code: Option<u32>) {
        let Some(sh) = self.0.upgrade() else { return };
        sh.finish_reveal();
        lk(&sh.events).push(TermEvent::Exited(code));
        sh.wake();
    }
}

fn feed_slices(sh: &Shared, bytes: &[u8]) {
    for slice in bytes.chunks(SLICE) {
        let (evs, stop) = {
            let mut e = sh.emu.lock();
            let evs = e.feed(slice);
            let stop = (!e.mode().alt_screen).then(|| e.cursor());
            (evs, stop)
        };
        if let Some((line, col)) = stop {
            let mut log = lk(&sh.cursor_log);
            if log.len() >= STOPS_KEPT {
                log.remove(0);
            }
            log.push(CursorStop {
                line,
                col,
                at: Instant::now(),
            });
        }
        sh.handle(evs);
    }
}

/// A synchronized update (DEC 2026) holds bytes back until its deadline; `vte` only stores the
/// deadline, so one short-lived thread lets it go (decision 15).
fn arm_sync(sh: &Arc<Shared>) {
    if sh.emu.lock().sync_deadline().is_none() || sh.sync_armed.swap(true, Ordering::SeqCst) {
        return;
    }
    let weak = Arc::downgrade(sh);
    let r = std::thread::Builder::new()
        .name("flare-sync".into())
        .spawn(move || sync_loop(weak));
    if let Err(e) = r {
        log::warn!("could not start the sync timer: {e}");
        sh.sync_armed.store(false, Ordering::SeqCst);
    }
}

fn sync_loop(weak: Weak<Shared>) {
    loop {
        loop {
            let Some(sh) = weak.upgrade() else { return };
            let Some(d) = sh.emu.lock().sync_deadline() else {
                break;
            };
            drop(sh);
            std::thread::sleep(d.saturating_duration_since(Instant::now())); // sync-ok: the sync timer thread, never the UI
            let Some(sh) = weak.upgrade() else { return };
            let evs = sh.emu.lock().release_sync_if_due(Instant::now());
            sh.handle(evs);
            sh.wake();
        }
        let Some(sh) = weak.upgrade() else { return };
        sh.sync_armed.store(false, Ordering::SeqCst);
        // A deadline set in between re-arms this same thread.
        if sh.emu.lock().sync_deadline().is_some() && !sh.sync_armed.swap(true, Ordering::SeqCst) {
            continue;
        }
        return;
    }
}

pub struct TermHandle {
    sh: Arc<Shared>,
    emu: Arc<FairMutex<Emulator>>,
}

impl TermHandle {
    pub fn new(id: &str, mgr: Arc<SessionManager>, cols: usize, rows: usize) -> Arc<Self> {
        let emu = Arc::new(FairMutex::new(Emulator::new(cols, rows)));
        let sh = Arc::new(Shared {
            id: id.to_string(),
            emu: Arc::clone(&emu),
            mgr,
            events: Mutex::new(Vec::new()),
            dirty: AtomicBool::new(true),
            waker: Mutex::new(None),
            last_typed: Mutex::new(None),
            last_bell: Mutex::new(None),
            sync_armed: AtomicBool::new(false),
            output_pending: AtomicBool::new(false),
            t0: Instant::now(),
            reveal: Mutex::new(None),
            clock: Mutex::new(None),
            cursor_log: Mutex::new(Vec::new()),
            typist: AtomicU8::new(TYPIST_NONE),
            starts_remote: AtomicBool::new(false),
            typed_early: AtomicBool::new(false),
            end_keys: AtomicU64::new(0),
            held: AtomicBool::new(false),
        });
        Arc::new(Self { sh, emu })
    }

    pub fn id(&self) -> &str {
        &self.sh.id
    }

    /// Called from the parse thread after output: the UI posts a redraw. Replaced if set again.
    pub fn set_waker(&self, f: Arc<dyn Fn() + Send + Sync>) {
        *lk(&self.sh.waker) = Some(f);
    }

    /// The reveal's clock, in ms (a test seam). Default: milliseconds since the handle was made.
    pub fn set_clock(&self, f: Arc<dyn Fn() -> u64 + Send + Sync>) {
        *lk(&self.sh.clock) = Some(f);
    }

    /// True from `start` with a resume until the agent has painted (or a key, an exit, a failed
    /// spawn, the ceiling).
    pub fn resuming(&self) -> bool {
        self.sh.resuming()
    }

    /// The glue calls it on its timer while `resuming()`; a `Revealed` is queued when it ends.
    pub fn reveal_tick(&self) {
        let now = self.sh.now();
        self.sh.reveal_step(|st| reveal::on_tick(st, now));
    }

    /// Shows the terminal now.
    pub fn finish_reveal(&self) {
        self.sh.finish_reveal();
    }

    /// Starts the shell on a worker thread (the spawn blocks).
    pub fn start(self: &Arc<Self>, opts: StartOptions) {
        // On the calling thread, BEFORE the spawn worker: no chunk can arrive first.
        let agent = match flare_agent::resume::valid_resume(opts.resume.as_deref()) {
            Some(r) => Some(reveal::agent_of_resume(r)),
            None if opts.first.is_some() => Some(flare_agent::kinds::AgentKind::Claude),
            None => None,
        };
        if let Some(agent) = agent {
            let st = reveal::start_reveal(agent, self.sh.now());
            *lk(&self.sh.reveal) = Some(st);
        }
        let sh = Arc::clone(&self.sh);
        // Claimed HERE, before the worker exists: a tab closed in between still finds the id and its
        // kill is remembered, so the worker starts no shell nobody can reach (review #32).
        let reserved = sh.mgr.reserve(&sh.id);
        sh.starts_remote
            .store(opts.remote.is_some(), Ordering::SeqCst);
        // What the person types before the session is there waits for it, in a tab that shows a plain prompt. A tab
        // that starts an agent keeps nothing: the agent can open with a question (trust this folder, another
        // account), and a key from before it was on the screen must not answer it. The same for a remote tab that is
        // brought back: what runs on its host now is not known here.
        let starts_agent = agent.is_some()
            || opts.fork
            || opts
                .remote
                .as_ref()
                .is_some_and(|r| r.resume.is_some() || r.live.host_tab().is_some());
        if reserved && !starts_agent {
            sh.mgr.keep_typing(&sh.id);
        }
        let r = std::thread::Builder::new()
            .name("flare-start".into())
            .spawn(move || {
                let sink: Arc<dyn SessionSink> = Arc::new(Sink(Arc::downgrade(&sh)));
                let ok = reserved
                    && match (opts.remote, opts.first) {
                        (Some(remote), _) => sh.mgr.spawn_remote_reserved(&sh.id, remote, sink),
                        (None, Some(first)) => sh.mgr.spawn_first_reserved(
                            &sh.id,
                            &opts.root,
                            opts.shell_id.as_deref(),
                            sink,
                            &first,
                            opts.plugin.as_ref(),
                        ),
                        // A missing id is refused as a bad one is, by the manager, which gives the tab's id back.
                        (None, None) if opts.fork => sh.mgr.spawn_fork_reserved(
                            &sh.id,
                            &opts.root,
                            opts.shell_id.as_deref(),
                            sink,
                            opts.resume.as_deref().unwrap_or_default(),
                            opts.plugin.as_ref(),
                        ),
                        (None, None) => sh.mgr.spawn_reserved(
                            &sh.id,
                            &opts.root,
                            opts.shell_id.as_deref(),
                            sink,
                            opts.resume.as_deref(),
                            opts.plugin.as_ref(),
                        ),
                    };
                if ok {
                    lk(&sh.events).push(TermEvent::Started);
                    // After a spawn resolves, the real size is sent once more.
                    let (c, r) = {
                        let e = sh.emu.lock();
                        (e.cols(), e.rows())
                    };
                    sh.mgr.resize(&sh.id, c, r);
                } else {
                    sh.finish_reveal();
                    let evs = sh
                        .emu
                        .lock()
                        .feed(b"\x1b[31mCould not start the shell.\x1b[0m\r\n");
                    sh.handle(evs);
                    lk(&sh.events).push(TermEvent::StartFailed);
                }
                sh.wake();
            });
        if let Err(e) = r {
            log::warn!("could not start the spawn worker: {e}");
            if reserved {
                self.sh.mgr.release(&self.sh.id);
            }
            self.sh.finish_reveal();
            lk(&self.sh.events).push(TermEvent::StartFailed);
            self.sh.wake();
        }
    }

    /// The viewport as a renderer Grid; clears the dirty flag.
    pub fn snapshot(&self) -> flare_render::grid::Grid {
        self.sh.dirty.store(false, Ordering::SeqCst);
        self.emu.lock().snapshot()
    }

    /// [`TermHandle::snapshot`] into a grid the caller keeps and refills each frame (M10 Task 67):
    /// the lock is held only for the copy of the visible rows, which allocates nothing once the
    /// buffer has the viewport's size. The wait for the lock and the copy go to the frame trace.
    pub fn snapshot_into(&self, out: &mut flare_render::grid::Grid) {
        self.sh.dirty.store(false, Ordering::SeqCst);
        let trace = flare_render::stats::FrameTrace::global();
        if !trace.on() {
            self.emu.lock().snapshot_into(out);
            return;
        }
        use flare_render::stats::TracePhase;
        let asked = Instant::now();
        let emu = self.emu.lock();
        let held = Instant::now();
        emu.snapshot_into(out);
        drop(emu);
        trace.add(TracePhase::LockWait, held.duration_since(asked));
        trace.add(TracePhase::Snapshot, held.elapsed());
    }

    pub fn is_dirty(&self) -> bool {
        self.sh.dirty.load(Ordering::SeqCst)
    }

    /// Resizes the emulator, then the pty; the session's helper flushes what is already read first, so
    /// ConPTY's answer lands on the new size and the UI thread never parses a backlog (rule 34).
    pub fn resize(&self, cols: usize, rows: usize) {
        if cols < 2 || rows < 1 {
            return;
        }
        self.emu.lock().resize(cols, rows);
        self.sh.mgr.resize(&self.sh.id, cols, rows);
        self.sh.dirty.store(true, Ordering::SeqCst);
        lk(&self.sh.events).push(TermEvent::Resized);
    }

    pub fn scroll_view(&self, delta_lines: i32) {
        self.emu.lock().scroll_view(delta_lines);
        self.sh.dirty.store(true, Ordering::SeqCst);
    }

    /// `notches` > 0 is wheel up. Never typing, never snaps the view. True when the view itself
    /// moved: no output follows such a scroll, so the window must ask for the redraw (the GPU
    /// path paints only on a request, M10 Task 70). With `shift` held the main screen's view
    /// moves even when a program owns the mouse (rule 1710).
    pub fn wheel(&self, notches: i32, col: usize, row: usize, shift: bool) -> bool {
        self.wheel_step(notches, false, col, row, shift)
    }

    /// A macOS trackpad drag in whole lines (`lines` > 0 is up): the [`wheel`](Self::wheel) rules,
    /// one line a line (rule 1129). True when the view itself moved.
    pub fn wheel_lines(&self, lines: i32, col: usize, row: usize, shift: bool) -> bool {
        self.wheel_step(lines, true, col, row, shift)
    }

    fn wheel_step(&self, steps: i32, lines: bool, col: usize, row: usize, shift: bool) -> bool {
        let m = self.mode();
        let ctx = WheelContext {
            mouse: m.mouse,
            sgr_mouse: m.sgr_mouse,
            alt_screen: m.alt_screen,
            alternate_scroll: m.alternate_scroll,
            app_cursor: m.app_cursor,
            shift,
        };
        // A report names the row of the program's screen, which starts below the history a scrolled view shows.
        let row = row.saturating_sub(self.emu.lock().display_offset());
        let action = if lines {
            crate::wheel::wheel_lines_action(steps, &ctx, col, row)
        } else {
            wheel_action(steps, &ctx, col, row)
        };
        match action {
            WheelAction::ScrollView(n) => {
                self.scroll_view(n);
                true
            }
            WheelAction::Bytes(b) => {
                self.write_report(&b);
                false
            }
            WheelAction::None => false,
        }
    }

    /// Encodes the key, snaps the view to the bottom, writes, and marks typing.
    pub fn send_key(&self, ev: &KeyEvent) -> bool {
        self.key_by(ev, Typist::Local)
    }

    /// The person's own typing waits for a session that is still starting; a remote viewer's never does.
    fn write_by(&self, bytes: &[u8], by: Typist) {
        match by {
            Typist::Local => {
                if self.sh.mgr.write_typed(&self.sh.id, bytes) {
                    self.sh.typed_early.store(true, Ordering::SeqCst);
                }
            }
            Typist::Remote => self.sh.mgr.write(&self.sh.id, bytes),
        }
    }

    /// Whether typing here reaches a session: a running one, or one that is starting and gets it once it is there.
    pub fn takes_typing(&self) -> bool {
        self.sh.mgr.takes_typing(&self.sh.id)
    }

    /// Holds back everything this handle would write, or lets it through again: the tab shows a chat, and the shell
    /// behind it must not get a byte of what is meant for the chat's agent (or of a key, a click or the wheel). What
    /// the terminal itself answers a program that asks (its size, its colours) still goes.
    pub fn hold_typing(&self, on: bool) {
        self.sh.held.store(on, Ordering::SeqCst);
    }

    /// Whether [`TermHandle::hold_typing`] is on.
    pub fn typing_held(&self) -> bool {
        self.sh.held.load(Ordering::SeqCst)
    }

    fn key_by(&self, ev: &KeyEvent, by: Typist) -> bool {
        if self.typing_held() {
            return false;
        }
        let app_cursor = self.mode().app_cursor;
        let Some(bytes) = crate::key_encode::encode_key(ev, app_cursor) else {
            return false;
        };
        self.sh.finish_reveal();
        self.sh.snap_to_bottom();
        self.write_by(&bytes, by);
        self.sh.note_end_key(&bytes);
        self.sh.mark_typed_by(by);
        let data = String::from_utf8_lossy(&bytes);
        if flare_agent::question::answers_question(&data) {
            lk(&self.sh.events).push(TermEvent::AnswerKey(data.into_owned()));
        }
        true
    }

    /// IME commit or dictation text: sent as is, counts as typing.
    pub fn send_text(&self, text: &str) {
        self.text_by(text, Typist::Local);
    }

    fn text_by(&self, text: &str, by: Typist) {
        if text.is_empty() || self.typing_held() {
            return;
        }
        self.sh.finish_reveal();
        self.sh.snap_to_bottom();
        self.write_by(text.as_bytes(), by);
        self.sh.note_end_key(text.as_bytes());
        self.sh.mark_typed_by(by);
    }

    /// A paste the caller already sanitised; bracketed only when the program asked. On a remote tab it is always
    /// framed: the link sends it as one paste and the host brackets it with its own mode (rule 279). This emulator's
    /// mode is no guide there, since a snapshot carries none of the host's modes (rule 292).
    ///
    /// While the shell is still starting nobody knows whether it brackets, so a line end in the text could run a
    /// command that the person never saw at a prompt: it goes as one line that waits for Enter.
    pub fn paste(&self, text: &str) {
        if !self.pastes_framed() && self.sh.mgr.keeps_typing(&self.sh.id) {
            self.write_paste(&flare_shells::paste::one_line(text), false);
            return;
        }
        self.write_paste(text, self.mode().bracketed_paste || self.pastes_framed());
    }

    /// A sanitised paste that must wait at the prompt for the person to send ("Ask agent", #33). Bracketed when the
    /// program asked; when it did not, a CR inside the text would submit that line, so the text goes as one line and
    /// no CR is written at all. On a remote tab the one line is framed too, so it still crosses as one paste.
    pub fn paste_unsent(&self, text: &str) {
        let bracketed = self.mode().bracketed_paste;
        if bracketed {
            self.write_paste(text, true);
        } else {
            self.write_paste(&flare_shells::paste::one_line(text), self.pastes_framed());
        }
    }

    /// Whether a paste is framed whatever this emulator's mode says: a remote tab, one whose session is starting too.
    fn pastes_framed(&self) -> bool {
        self.is_remote() || self.sh.starts_remote.load(Ordering::SeqCst)
    }

    fn is_remote(&self) -> bool {
        self.sh.mgr.is_remote(&self.sh.id)
    }

    fn write_paste(&self, text: &str, bracketed: bool) {
        self.paste_by(text, bracketed, Typist::Local);
    }

    fn paste_by(&self, text: &str, bracketed: bool, by: Typist) {
        if text.is_empty() || self.typing_held() {
            return;
        }
        let bytes = flare_shells::paste::paste_bytes(text, bracketed);
        self.sh.finish_reveal();
        self.sh.snap_to_bottom();
        self.write_by(&bytes, by);
        self.sh.note_end_key(&bytes);
        self.sh.mark_typed_by(by);
    }

    /// A remote viewer's typing (remote sessions PR 2, rule 279): the second deliberate exception to rule 2 beside
    /// `plugin_input`, called only by the host's `remote.input` handler. Each intent goes the way the same thing typed
    /// here goes: a key through `encode_key` with this tab's modes (and its answer key, so a question is answered as a
    /// local key answers it), a text as committed text, a paste sanitised again (rule 1) and bracketed when the program
    /// asked. A text with a control character is dropped (the link checked it already). Counts as typing by the remote
    /// typist. Returns how many intents wrote something.
    pub fn remote_input(&self, intents: &[RemoteIntent]) -> usize {
        if self.typing_held() {
            return 0;
        }
        let mut wrote = 0;
        for i in intents {
            let ok = match i {
                RemoteIntent::Key(ev) => self.key_by(ev, Typist::Remote),
                RemoteIntent::Text(t) if !t.is_empty() && !t.chars().any(char::is_control) => {
                    self.text_by(t, Typist::Remote);
                    true
                }
                RemoteIntent::Text(_) => false,
                RemoteIntent::Paste(p) => {
                    let clean = flare_shells::paste::sanitize_paste(p);
                    let ok = !clean.is_empty();
                    if ok {
                        self.paste_by(&clean, self.mode().bracketed_paste, Typist::Remote);
                    }
                    ok
                }
                RemoteIntent::Mouse(m) => self.remote_mouse(m),
            };
            wrote += usize::from(ok);
        }
        wrote
    }

    /// A remote viewer's mouse event (rule 1317), encoded with this tab's own modes: nothing while the program here asked
    /// for no mouse reports, or for a cell outside this grid, or for an event its tracking mode does not report. A
    /// wheel is a wheel report only (never a scroll of this view, never arrow keys). A press or a release counts as
    /// the remote typist's typing, as a key does; a motion or a wheel is only a report (rule 9). True when a report was
    /// written.
    fn remote_mouse(&self, m: &RemoteMouse) -> bool {
        use crate::click_caret::MouseTracking;
        use crate::mouse_report::{MouseEvt, MouseKind, encode_mouse};
        let mode = self.mode();
        if mode.mouse == MouseTracking::None {
            return false;
        }
        let (cols, rows) = self.size();
        let (col, row) = (usize::from(m.col), usize::from(m.row));
        if col >= cols || row >= rows {
            return false;
        }
        let kind = match m.act {
            RemoteMouseAct::Press => MouseKind::Press,
            RemoteMouseAct::Release => MouseKind::Release,
            RemoteMouseAct::Motion => MouseKind::Move,
            RemoteMouseAct::WheelUp | RemoteMouseAct::WheelDown => {
                let ctx = WheelContext {
                    mouse: mode.mouse,
                    sgr_mouse: mode.sgr_mouse,
                    alt_screen: mode.alt_screen,
                    alternate_scroll: mode.alternate_scroll,
                    app_cursor: mode.app_cursor,
                    shift: false,
                };
                let notch = if m.act == RemoteMouseAct::WheelUp {
                    1
                } else {
                    -1
                };
                return match wheel_action(notch, &ctx, col, row) {
                    WheelAction::Bytes(b) => {
                        self.write_report(&b);
                        true
                    }
                    _ => false,
                };
            }
        };
        let evt = MouseEvt {
            kind,
            button: m.button,
            col,
            row,
            mods: m.mods,
        };
        let Some(bytes) = encode_mouse(&evt, mode.mouse, mode.sgr_mouse) else {
            return false;
        };
        self.write_report(&bytes);
        if kind != MouseKind::Move {
            self.sh.mark_typed_by(Typist::Remote);
        }
        true
    }

    /// Who typed in this tab last, or None before anyone did (the size owner of rule 282).
    pub fn last_typist(&self) -> Option<Typist> {
        match self.sh.typist.load(Ordering::SeqCst) {
            TYPIST_LOCAL => Some(Typist::Local),
            TYPIST_REMOTE => Some(Typist::Remote),
            _ => None,
        }
    }

    /// The tab's screen and up to `lines` lines of history above it as text, with the number the session's output tail
    /// had reached when it was read (`remote.snapshot`). Read while no batch is being parsed, so the text holds every
    /// byte before `seq` and none after. None when the session has no tail. Waits for one batch: a control channel
    /// worker's call, never the UI thread's (rule 34). Colours and styles are not kept: it is the text a reconnect shows.
    /// An open synchronized update (DEC 2026) is let go first: its bytes are before `seq` but not yet on the grid, so
    /// without that the viewer would never get them (rule 285).
    pub fn remote_snapshot(&self, lines: usize) -> Option<RemoteSnapshot> {
        self.remote_snapshot_with(lines, None)
    }

    /// [`TermHandle::remote_snapshot`]; with `styled` (the most bytes) the lines carry their colours and styles as SGR runs
    /// (`remote.snapshot {styled: true}`, rule 1213): still clear, home, lines and the cursor, and nothing else. A
    /// styled snapshot is at most that many bytes: past it the oldest history lines are left out, never
    /// the screen.
    pub fn remote_snapshot_with(
        &self,
        lines: usize,
        styled: Option<usize>,
    ) -> Option<RemoteSnapshot> {
        self.sh.mgr.with_tail_still(&self.sh.id, |seq| {
            let mut e = self.emu.lock();
            let evs = e.release_sync();
            let (cols, rows) = (e.cols(), e.rows());
            // The whole screen, blank rows below the prompt included, and history above it: the last line written is
            // the screen's bottom row, so the cursor can be put back where the host's is (rule 293).
            let top = -(e.history_size() as i32);
            let start = (rows as i32 - lines.max(rows) as i32).max(top);
            let text: Vec<String> = if let Some(max) = styled {
                let mut kept: Vec<String> = Vec::new();
                let mut bytes = 0;
                for l in (start..rows as i32).rev() {
                    let row = e.row_styled(l);
                    bytes += row.len() + 2;
                    if bytes > max && l < 0 {
                        break;
                    }
                    kept.push(row);
                }
                kept.reverse();
                kept
            } else {
                (start..rows as i32).map(|l| e.row_text(l)).collect()
            };
            let (line, col) = e.cursor();
            let mode = e.mode();
            drop(e);
            self.sh.handle(evs);
            let mut data = b"\x1b[H\x1b[2J\x1b[3J".to_vec();
            if styled.is_some() {
                data.extend_from_slice(b"\x1b[0m");
            }
            data.extend_from_slice(text.join("\r\n").as_bytes());
            data.extend_from_slice(&crate::remote_pty::snapshot_cursor(rows, line, col));
            RemoteSnapshot {
                seq,
                cols,
                rows,
                data,
                mouse: mode.mouse,
                sgr_mouse: mode.sgr_mouse,
                alt_screen: mode.alt_screen,
            }
        })
    }

    /// A key of a plugin's answer goes to a remote tab by its link (`Errand::Answer`, rule 2111): it counts as typing
    /// here, as `plugin_input` does.
    pub fn plugin_types_far(&self) {
        self.sh.finish_reveal();
        self.sh.snap_to_bottom();
        self.sh.mark_typed();
    }

    /// A plugin's typing (plugins phase 5, rule 2's plugin exception): the one way a caller outside Flare's own
    /// interface writes into a shell. Only the app's `tabs.input` path calls it, for a plugin that holds `input` the
    /// person approved, on a tab the plugin may see; the agent has no way here (rule 188). A paste is sanitised again
    /// and goes as the person's paste does (bracketed when the program asked); an Enter is one carriage return. False
    /// when there was nothing to write.
    pub fn plugin_input(&self, input: PluginInput<'_>) -> bool {
        if self.typing_held() {
            return false;
        }
        match input {
            PluginInput::Paste(text) => {
                let text = flare_shells::paste::sanitize_paste(text);
                // Only a session that is there: a plugin's words never wait for one that is starting.
                if text.is_empty() || self.shell_id().is_none() {
                    return false;
                }
                self.paste(&text);
            }
            PluginInput::Enter => {
                self.sh.finish_reveal();
                self.sh.snap_to_bottom();
                self.sh.mgr.write(&self.sh.id, b"\r");
                self.sh.note_end_key(b"\r");
                self.sh.mark_typed();
            }
            PluginInput::Choose(n) => {
                if !(1..=9).contains(&n) || self.is_remote() {
                    return false;
                }
                self.sh.finish_reveal();
                self.sh.snap_to_bottom();
                self.sh.mgr.write(&self.sh.id, &[b'0' + n]);
                self.sh.mark_typed();
            }
            PluginInput::Key(k) => {
                if self.is_remote() {
                    return false;
                }
                let bytes = k.bytes(self.mode().app_cursor);
                self.sh.finish_reveal();
                self.sh.snap_to_bottom();
                self.sh.mgr.write(&self.sh.id, bytes);
                self.sh.note_end_key(bytes);
                self.sh.mark_typed();
            }
            PluginInput::Type(text) => {
                if text.is_empty()
                    || text.chars().count() > flare_agent::form_widget::TEXT_MAX
                    || text.chars().any(char::is_control)
                    || self.is_remote()
                {
                    return false;
                }
                self.sh.finish_reveal();
                self.sh.snap_to_bottom();
                self.sh.mgr.write(&self.sh.id, text.as_bytes());
                self.sh.mark_typed();
            }
        }
        true
    }

    /// The "Claude sessions" rows' typing (rule 1381): only the fixed words of [`SessionKey`], called only by the app's
    /// session runner. Counts as typing, so the tab's prompt is no longer fresh. False when nothing was written (a
    /// shell the start line is not made for, a line with nothing to tell, or a remote tab: its screen and prompt are the
    /// other machine's).
    pub fn session_key(&self, key: SessionKey<'_>) -> bool {
        if self.is_remote() || self.typing_held() {
            return false;
        }
        let line;
        let bytes: &[u8] = match key {
            SessionKey::Start {
                shell,
                resume,
                switch,
            } => {
                let resume = resume.filter(|r| flare_agent::signal::is_session_id(r));
                let Some(l) = flare_shells::resume::typed_start_line_switch(shell, resume, switch)
                else {
                    return false;
                };
                line = format!("{l}\r");
                line.as_bytes()
            }
            SessionKey::Line(l) => {
                line = l.text();
                if line.is_empty() {
                    return false;
                }
                line.as_bytes()
            }
            fixed => fixed.fixed_bytes().unwrap_or_default(),
        };
        self.sh.finish_reveal();
        self.sh.snap_to_bottom();
        self.sh.mgr.write(&self.sh.id, bytes);
        self.sh.note_end_key(bytes);
        self.sh.mark_typed();
        true
    }

    /// A report the program asked for (a mouse report): written as is. Not typing, no snap (D11).
    pub fn write_report(&self, bytes: &[u8]) {
        if bytes.is_empty() || self.typing_held() {
            return;
        }
        self.sh.mgr.write(&self.sh.id, bytes);
    }

    /// What the program asked of theme reports (?2031h) and the mode it was last told.
    pub fn theme_reports(&self) -> flare_theme::reports::ThemeReports {
        self.emu.lock().theme_reports()
    }

    pub fn set_theme_reports(&self, s: flare_theme::reports::ThemeReports) {
        self.emu.lock().set_theme_reports(s);
    }

    /// The colours OSC 10 and 11 queries are answered with (the theme the tab wears).
    pub fn set_colours(&self, fg: &str, bg: &str) {
        self.emu.lock().set_colours(fg, bg);
    }

    /// Whether the colour queries are already answered with these.
    pub fn colours_are(&self, fg: &str, bg: &str) -> bool {
        self.emu.lock().colours_are(fg, bg)
    }

    /// The size in columns and rows.
    pub fn size(&self) -> (usize, usize) {
        let e = self.emu.lock();
        (e.cols(), e.rows())
    }

    /// The id the RUNNING shell was spawned with, resolved by the session even when the tab asked
    /// for none; None before the spawn finished or after it failed.
    pub fn shell_id(&self) -> Option<String> {
        self.sh.mgr.shell_of(&self.sh.id)
    }

    /// Moves the shell to a folder. Not typing.
    pub fn cd(&self, path: &str) -> bool {
        !self.typing_held() && self.sh.mgr.cd(&self.sh.id, path)
    }

    pub fn drain_events(&self) -> Vec<TermEvent> {
        let mut evs = lk(&self.sh.events);
        self.sh.output_pending.store(false, Ordering::SeqCst);
        std::mem::take(&mut *evs)
    }

    /// How many times something was typed that can end an agent: a line sent, Ctrl+C or Ctrl+D. Only the count is kept.
    pub fn end_keys(&self) -> u64 {
        self.sh.end_keys.load(Ordering::SeqCst)
    }

    /// How many times something was typed that [`TermHandle::drain_events`] did not hand out yet: typing wakes nobody,
    /// so it can wait there until the program's next output.
    pub fn typed_waiting(&self) -> u64 {
        lk(&self.sh.events)
            .iter()
            .filter(|e| matches!(e, TermEvent::Typed))
            .count() as u64
    }

    /// The last non-blank line of the buffer and the lines above it (see `Emulator::text_tail`).
    pub fn screen_tail(&self, rows: usize) -> Vec<String> {
        self.emu.lock().text_tail(rows)
    }

    /// `screen_tail` with dim, reverse-video and grey cells blanked: the typed ink only (a placeholder in an
    /// empty prompt box is not a draft).
    pub fn typed_tail(&self, rows: usize) -> Vec<String> {
        self.emu.lock().typed_tail(rows)
    }

    /// The live screen's rows, top to bottom, whatever the viewport shows (trailing blanks trimmed): what the Remote
    /// Control reader reads (the fullscreen header is the screen's top row, rule 1521).
    pub fn screen_rows(&self) -> Vec<String> {
        self.emu.lock().screen_rows()
    }

    /// The question watch's rows: the live screen and a screen of history above it.
    pub fn question_rows(&self) -> Vec<String> {
        self.emu.lock().watch_rows()
    }

    /// The local dev server address the program printed since the screen was last cleared.
    pub fn dev_server(&self) -> crate::dev_server::DevState {
        self.emu.lock().dev_state()
    }

    /// Output arrived that `dev_server` has not read yet.
    pub fn dev_pending(&self) -> bool {
        self.emu.lock().dev_pending()
    }

    pub fn last_typed(&self) -> Option<Instant> {
        *lk(&self.sh.last_typed)
    }

    pub fn mode(&self) -> ModeSnapshot {
        self.emu.lock().mode()
    }

    /// Runs `f` on the emulator, then marks the view dirty and wakes the UI.
    pub fn with_emu<R>(&self, f: impl FnOnce(&mut Emulator) -> R) -> R {
        let r = f(&mut self.emu.lock());
        self.sh.wake();
        r
    }

    /// The cursor stops since the last call, oldest first (the IME caret hold reads them each frame).
    pub fn take_cursor_stops(&self) -> Vec<CursorStop> {
        std::mem::take(&mut *lk(&self.sh.cursor_log))
    }

    /// Bytes this tab's scrollback holds (see `Emulator::scrollback_bytes`).
    pub fn scrollback_bytes(&self) -> usize {
        self.emu.lock().scrollback_bytes()
    }

    /// Read only: no dirty flag, no wake.
    pub fn with_emu_quiet<R>(&self, f: impl FnOnce(&Emulator) -> R) -> R {
        f(&self.emu.lock())
    }

    /// Reads the visible screen from any thread (a screen reader's questions), and keeps no closed tab alive.
    pub fn screen_reader(&self) -> ScreenReader {
        ScreenReader::new(&self.emu)
    }

    /// Reads the selection on a worker, `CHUNK_ROWS` rows per hold of the emulator lock, so the UI's
    /// snapshot and the pty reader wait at most one chunk. `done(Some(text))` carries the text
    /// the selection covers when the read ends; `done(None)` when the selection changed meanwhile
    /// (nothing is copied). The selection's generation is taken here, before the worker starts.
    pub fn selection_text_async(&self, done: Box<dyn FnOnce(Option<String>) + Send>) {
        let emu = Arc::clone(&self.emu);
        let generation = emu.lock().sel_generation();
        std::thread::spawn(move || {
            let mut out = String::new();
            let mut from = 0usize;
            let text = loop {
                let g = emu.lock();
                if g.sel_generation() != generation {
                    break None;
                }
                let total = g.sel_row_count();
                if from >= total {
                    break Some(out);
                }
                let (piece, _) = g.sel_text_rows(from..(from + CHUNK_ROWS).min(total));
                drop(g);
                out.push_str(&piece);
                from += CHUNK_ROWS;
            };
            done(text);
        });
    }

    /// One frame's decoration (Task 16d). Locks the emulator (the link scan may run) and does not
    /// mark the view dirty; a frame calls it right after `snapshot`.
    pub fn decor(&self, req: &mut DecorReq) -> Decor {
        self.emu.lock().decor(req)
    }

    pub fn kill(&self) {
        self.sh.mgr.kill(&self.sh.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakeShells, FakeSpawner, FakeState};
    use crate::sel_machine::{Anchor, SelOut, SelSpec};
    use crate::session::SessionOptions;
    use flare_render::color::Color;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    fn wait_until(what: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(3) {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for {what}");
    }

    struct T {
        h: Arc<TermHandle>,
        sp: Arc<FakeSpawner>,
    }

    fn start_opts() -> StartOptions {
        StartOptions {
            root: "C:\\".into(),
            ..Default::default()
        }
    }

    impl T {
        fn new() -> T {
            let sp = FakeSpawner::new();
            let mgr = SessionManager::new(sp.clone(), FakeShells::new(), SessionOptions::default());
            T {
                h: TermHandle::new("a", mgr, 80, 24),
                sp,
            }
        }
        fn has(&self, ev: &TermEvent) -> bool {
            lk(&self.h.sh.events).contains(ev)
        }
        fn started() -> T {
            let t = T::new();
            t.h.start(start_opts());
            wait_until("the spawn", || !t.sp.made().is_empty());
            wait_until("Started", || t.has(&TermEvent::Started));
            t
        }
        fn fake(&self) -> Arc<FakeState> {
            self.sp.made()[0].clone()
        }
        fn row(&self, r: usize) -> String {
            let g = self.h.snapshot();
            (0..g.cols())
                .map(|c| g.cell(c, r).ch)
                .collect::<String>()
                .trim_end()
                .to_string()
        }
        fn row0(&self) -> String {
            self.row(0)
        }
    }

    fn key_a() -> KeyEvent {
        KeyEvent::new("a", "KeyA").text("a")
    }

    // Remote sessions PR 2: typing from a remote viewer, the output tail and the snapshot.

    /// Rule 279: a remote viewer's intents go the typed way: a key through the encoder, a text as committed, a paste
    /// sanitised (the escape that would end a bracketed paste is gone); a text with a control character is dropped.
    #[test]
    fn remote_input_types_keys_text_and_a_sanitised_paste() {
        let t = T::started();
        let n = t.h.remote_input(&[
            RemoteIntent::Text("echo hi".into()),
            RemoteIntent::Key(KeyEvent::new("Enter", "Enter")),
            RemoteIntent::Key(KeyEvent::new("c", "KeyC").text("c").ctrl()),
            RemoteIntent::Paste("a\x1b[201~b".into()),
            RemoteIntent::Text("bad\r".into()),
            RemoteIntent::Paste("\x1b".into()),
        ]);
        assert_eq!(n, 4);
        wait_until("the writes", || t.fake().written().len() >= 16);
        let w = String::from_utf8_lossy(&t.fake().written()).into_owned();
        assert_eq!(w, "echo hi\r\u{3}a[201~b");
        assert_eq!(t.h.last_typist(), Some(Typist::Remote));
        assert!(t.has(&TermEvent::Typed));
        // A local key after it makes this machine the last typist again.
        assert!(t.h.send_key(&key_a()));
        assert_eq!(t.h.last_typist(), Some(Typist::Local));
    }

    /// Issue #401, rules 279 and 1317: what opens Claude's workflow row in a local tab (Down, Enter, Escape, a click)
    /// reaches the host's program from a remote viewer as the very bytes a local tab writes, one write a key.
    #[test]
    fn the_keys_and_the_click_that_open_a_footer_row_arrive_from_a_viewer_as_a_local_tab_writes_them()
     {
        let t = T::started();
        t.fake().feed(b"\x1b[?1000h\x1b[?1006h");
        wait_until("the mouse mode", || t.h.mode().sgr_mouse);
        let mut sent = Vec::new();
        for bytes in [
            &b"\x1b[B"[..],
            b"\r",
            b"\x1b",
            b"\x1b[<0;5;20M",
            b"\x1b[<0;5;20m",
        ] {
            assert_eq!(
                t.h.remote_input(&crate::remote_pty::decode_typing(bytes)),
                1
            );
            sent.extend_from_slice(bytes);
        }
        wait_until("the writes", || t.fake().written().len() >= sent.len());
        assert_eq!(t.fake().written(), sent);
    }

    /// Rules 1500 and 1502: a form key is the plain key's bytes; a typed answer is its words as keys, and one with a
    /// control character (an escape that would start ANSI or a bracketed paste) writes nothing.
    #[test]
    fn form_keys_and_a_typed_answer_are_plain_keys() {
        use flare_agent::form_widget::FormKey;
        let t = T::started();
        assert!(!t.h.plugin_input(PluginInput::Type("a\x1b[200~b")));
        assert!(!t.h.plugin_input(PluginInput::Type("")));
        assert!(t.h.plugin_input(PluginInput::Key(FormKey::Down)));
        assert!(t.h.plugin_input(PluginInput::Key(FormKey::Space)));
        assert!(t.h.plugin_input(PluginInput::Type("Dot run")));
        assert!(t.h.plugin_input(PluginInput::Key(FormKey::Enter)));
        wait_until("the writes", || t.fake().written().len() >= 12);
        assert_eq!(
            String::from_utf8_lossy(&t.fake().written()),
            "\x1b[B Dot run\r"
        );
    }

    fn remote_click(act: RemoteMouseAct, col: u16, row: u16) -> RemoteIntent {
        RemoteIntent::Mouse(RemoteMouse {
            act,
            button: (!matches!(act, RemoteMouseAct::WheelUp | RemoteMouseAct::WheelDown))
                .then_some(crate::mouse_report::MouseButton::Left),
            col,
            row,
            mods: crate::mouse_report::MouseMods::default(),
        })
    }

    /// Rule 1317: a remote mouse event is written only while the program here asked for mouse reports, in the encoding
    /// it asked for and through its tracking mode's filter; a wheel is a report, never a scroll of this view; a cell
    /// outside this grid writes nothing. A press or a release is the remote typist's typing, a motion is not.
    #[test]
    fn a_remote_mouse_event_is_written_only_while_the_program_asked_for_reports() {
        use RemoteMouseAct as A;
        let t = T::started();
        feed_lines(&t, 60);
        t.h.scroll_view(5);
        let off = t.h.with_emu_quiet(|e| e.display_offset());
        let all = [
            remote_click(A::Press, 3, 1),
            remote_click(A::Release, 3, 1),
            remote_click(A::Motion, 4, 1),
            remote_click(A::WheelUp, 3, 1),
        ];
        // No mouse mode: nothing at all, the view stays where it is, and nobody typed.
        assert_eq!(t.h.remote_input(&all), 0);
        assert_eq!(t.h.with_emu_quiet(|e| e.display_offset()), off);
        assert_eq!(t.h.last_typist(), None);
        // Clicks only (1000) in SGR (1006): the press and the release, never the motion.
        t.fake().feed(b"\x1b[?1000h\x1b[?1006h");
        wait_until("the mouse mode", || t.h.mode().sgr_mouse);
        assert_eq!(t.h.remote_input(&all[..3]), 2);
        wait_until("the reports", || t.fake().written().len() >= 18);
        assert_eq!(t.fake().written(), b"\x1b[<0;4;2M\x1b[<0;4;2m".to_vec());
        assert_eq!(t.h.last_typist(), Some(Typist::Remote));
        // A wheel is a wheel report.
        assert_eq!(t.h.remote_input(&all[3..]), 1);
        wait_until("the wheel", || t.fake().written().len() >= 28);
        assert!(t.fake().written().ends_with(b"\x1b[<64;4;2M"));
        // Outside the grid: nothing.
        let (cols, rows) = t.h.size();
        let far = remote_click(A::Press, cols as u16, 0);
        let low = remote_click(A::Press, 0, rows as u16);
        assert_eq!(t.h.remote_input(&[far, low]), 0);
        // Any motion (1003): a motion is written, and it is no typing.
        t.fake().feed(b"\x1b[?1003h");
        wait_until("any motion", || {
            t.h.mode().mouse == crate::click_caret::MouseTracking::Any
        });
        t.h.send_key(&key_a());
        wait_until("the key", || t.fake().written().ends_with(b"a"));
        let before = t.fake().written().len();
        assert_eq!(t.h.remote_input(&all[2..3]), 1);
        wait_until("the motion", || t.fake().written().len() > before);
        assert!(t.fake().written().ends_with(b"\x1b[<32;5;2M"));
        assert_eq!(
            t.h.last_typist(),
            Some(Typist::Local),
            "a motion is no typing"
        );
        // The default encoding when SGR is off.
        t.fake().feed(b"\x1b[?1006l");
        wait_until("no sgr", || !t.h.mode().sgr_mouse);
        let before = t.fake().written().len();
        assert_eq!(t.h.remote_input(&all[..1]), 1);
        wait_until("the default report", || t.fake().written().len() > before);
        assert!(
            t.fake()
                .written()
                .ends_with(&[0x1b, b'[', b'M', 32, 36, 34])
        );
    }

    /// Rule 1317: a snapshot names the mouse reports the program asked for, so the viewer's terminal can take them.
    #[test]
    fn a_snapshot_names_the_programs_mouse_mode() {
        use crate::click_caret::MouseTracking;
        let t = T::started();
        let mgr = Arc::clone(&t.h.sh.mgr);
        let _tail = mgr.subscribe_tail("a").expect("a tail");
        let snap = t.h.remote_snapshot(10).expect("a snapshot");
        assert_eq!((snap.mouse, snap.sgr_mouse), (MouseTracking::None, false));
        t.fake().feed(b"\x1b[?1002h\x1b[?1006h");
        wait_until("the mouse mode", || t.h.mode().sgr_mouse);
        let snap = t.h.remote_snapshot(10).expect("a snapshot");
        assert_eq!((snap.mouse, snap.sgr_mouse), (MouseTracking::Drag, true));
    }

    /// Rule 2234: a snapshot says whether the program is on the alternate screen.
    #[test]
    fn a_snapshot_names_the_screen_the_program_is_on() {
        let t = T::started();
        let mgr = Arc::clone(&t.h.sh.mgr);
        let _tail = mgr.subscribe_tail("a").expect("a tail");
        assert!(!t.h.remote_snapshot(10).expect("a snapshot").alt_screen);
        t.fake().feed(b"\x1b[?1049h");
        wait_until("the alternate screen", || t.h.mode().alt_screen);
        assert!(t.h.remote_snapshot(10).expect("a snapshot").alt_screen);
        t.fake().feed(b"\x1b[?1049l");
        wait_until("the main screen", || !t.h.mode().alt_screen);
        assert!(!t.h.remote_snapshot(10).expect("a snapshot").alt_screen);
    }

    #[test]
    fn nobody_is_the_typist_before_anyone_types() {
        let t = T::started();
        assert_eq!(t.h.last_typist(), None);
        t.h.send_text("x");
        assert_eq!(t.h.last_typist(), Some(Typist::Local));
    }

    /// Rule 281: the tail numbers what the tab printed after the follow began, in the order the tab saw it, and a
    /// snapshot taken between two batches holds the bytes before its number and none after.
    #[test]
    fn the_output_tail_follows_the_tab_and_a_snapshot_meets_it_without_a_byte_twice() {
        let t = T::started();
        let mgr = Arc::clone(&t.h.sh.mgr);
        t.fake().feed(b"before\r\n");
        wait_until("before", || t.text().contains("before"));
        let tail = mgr
            .subscribe_tail("a")
            .expect("a running session has a tail");
        assert!(
            tail.same(&mgr.subscribe_tail("a").unwrap()),
            "one tail a tab"
        );
        let start = tail.end();
        t.fake().feed(b"one\r\n");
        wait_until("one in the tail", || tail.end() > start);
        let snap = t.h.remote_snapshot(100).expect("a snapshot");
        assert!(String::from_utf8_lossy(&snap.data).contains("one"));
        assert_eq!(snap.seq, tail.end());
        assert_eq!((snap.cols, snap.rows), (80, 24));
        t.fake().feed(b"two\r\n");
        wait_until("two in the tail", || tail.end() > snap.seq);
        let after = tail.read(snap.seq, 1 << 20);
        assert_eq!(after.data, b"two\r\n");
        assert!(!after.gap);
        // From the follow's start: exactly what came since, once.
        let all = tail.read(start, 1 << 20);
        assert_eq!(all.data, b"one\r\ntwo\r\n");
        assert!(mgr.subscribe_tail("nobody").is_none());
    }

    /// Rule 285: a snapshot taken while a synchronized update (DEC 2026) is still open holds the bytes the update kept
    /// back, so the viewer that polls from its `seq` loses no part of the frame.
    #[test]
    fn a_snapshot_inside_an_open_synchronized_update_holds_the_bytes_it_kept_back() {
        let t = T::started();
        let mgr = Arc::clone(&t.h.sh.mgr);
        let tail = mgr.subscribe_tail("a").expect("a tail");
        let start = tail.end();
        t.fake().feed(b"\x1b[?2026hhalf a frame");
        wait_until("the first half in the tail", || tail.end() > start);
        let snap = t.h.remote_snapshot(100).expect("a snapshot");
        assert_eq!(snap.seq, tail.end());
        assert!(
            String::from_utf8_lossy(&snap.data).contains("half a frame"),
            "the snapshot lost the bytes the update kept back"
        );
        assert_eq!(t.h.emu.lock().sync_deadline(), None);
        t.fake().feed(b" and the rest\x1b[?2026l");
        wait_until("the rest", || t.text().contains("and the rest"));
        assert_eq!(
            tail.read(snap.seq, 1 << 20).data,
            b" and the rest\x1b[?2026l"
        );
    }

    /// Rule 293: a snapshot puts the viewer's cursor where the host's is, a space after the prompt and a cursor moved
    /// into the middle of the screen alike, so the bytes that follow land on the same cells on both.
    #[test]
    fn a_snapshot_puts_the_viewers_cursor_where_the_hosts_is() {
        let t = T::started();
        let _tail = t.h.sh.mgr.subscribe_tail("a").expect("a tail");
        let viewer_after = |snap: &RemoteSnapshot, rows: usize| {
            let mut v = Emulator::new(80, rows);
            v.feed(&crate::remote_pty::plain_snapshot(&snap.data));
            v
        };
        t.fake().feed(b"one\r\nmax@mac proj % ");
        wait_until("the prompt", || t.text().contains("proj %"));
        let host = t.h.emu.lock().cursor();
        assert_eq!(host, (1, 15));
        let snap = t.h.remote_snapshot(100).expect("a snapshot");
        for rows in [24, 30] {
            let mut v = viewer_after(&snap, rows);
            assert_eq!(v.cursor(), host, "a viewer {rows} rows high");
            v.feed(b"ls");
            assert_eq!(v.row_text(1), "max@mac proj % ls");
        }
        t.fake().feed(b"\x1b[10;20H");
        wait_until("the move", || t.h.emu.lock().cursor() == (9, 19));
        let snap = t.h.remote_snapshot(100).expect("a snapshot");
        assert_eq!(viewer_after(&snap, 24).cursor(), (9, 19));
    }

    /// Rule 1213: a styled snapshot gives a reconnected viewer the host's colours at once, puts the cursor back as a
    /// plain one does, and past its byte cap leaves out the oldest history, never the screen.
    #[test]
    fn a_styled_snapshot_shows_the_hosts_colours_and_keeps_the_screen_under_its_cap() {
        let t = T::started();
        let _tail = t.h.sh.mgr.subscribe_tail("a").expect("a tail");
        t.fake()
            .feed(b"old line\r\n\x1b[32mok\x1b[0m and \x1b[1;41mbad\x1b[0m\r\nmax@mac % ");
        wait_until("the prompt", || t.text().contains("mac %"));
        let host = t.h.emu.lock().cursor();
        let snap =
            t.h.remote_snapshot_with(100, Some(1 << 20))
                .expect("a snapshot");
        let mut v = Emulator::new(80, 24);
        v.feed(&crate::remote_pty::styled_snapshot(&snap.data));
        assert_eq!(v.cursor(), host);
        assert_eq!(v.row_styled(1), t.h.emu.lock().row_styled(1));
        assert!(
            v.row_styled(1).contains("\x1b[0;32mok"),
            "{:?}",
            v.row_styled(1)
        );
        // A plain snapshot of the same screen has no colour.
        let plain = t.h.remote_snapshot(100).expect("a snapshot");
        assert!(!plain.data.windows(4).any(|w| w == b"[0;3"));
        // A cap smaller than the screen still sends the whole screen.
        let small = t.h.remote_snapshot_with(100, Some(10)).expect("a snapshot");
        let text = String::from_utf8_lossy(&small.data).into_owned();
        assert!(text.contains("max@mac %"), "{text:?}");
    }

    /// Rule 292: a paste on a remote tab crosses as one paste even when this emulator never saw the host ask for
    /// bracketed paste (a snapshot carries no mode), so the host brackets it with its own mode and no line runs early.
    #[test]
    fn a_paste_on_a_remote_tab_crosses_as_one_paste_whatever_the_local_mode() {
        let remote = crate::fake::FakeRemote::new();
        let sp = Arc::new(crate::pty::RoutingSpawner {
            local: FakeSpawner::new(),
            remote: remote.clone(),
        });
        let mgr = SessionManager::new(sp, FakeShells::new(), SessionOptions::default());
        let h = TermHandle::new("r", mgr, 80, 24);
        h.start(StartOptions {
            remote: Some(crate::remote_pty::RemoteSpec {
                machine: "mac".into(),
                folder: "/Users/max/proj".into(),
                resume: None,
                past: None,
                live: crate::remote_pty::RemoteLive::default(),
            }),
            ..start_opts()
        });
        wait_until("the remote session", || h.sh.mgr.is_remote("r"));
        let io = remote.made()[0].1.clone();
        let sent = || {
            let mut got = Vec::new();
            let end = Instant::now() + Duration::from_secs(3);
            while got.is_empty() && Instant::now() < end {
                got.extend(io.take_outgoing(Duration::from_millis(20)).intents);
            }
            got
        };
        assert!(!h.mode().bracketed_paste);
        h.paste("rm -rf build\nmake");
        assert_eq!(
            sent(),
            vec![RemoteIntent::Paste("rm -rf build\rmake".into())]
        );
        h.paste_unsent("one\ntwo");
        assert_eq!(sent(), vec![RemoteIntent::Paste("one two".into())]);
        // A line of Flare's own is never typed into a remote tab.
        assert!(!h.session_key(SessionKey::Line(FixedLine::Continue)));
    }

    // Typing before the session is there.

    fn gated() -> (Arc<TermHandle>, Arc<FakeSpawner>, crate::fake::Opener) {
        let sp = FakeSpawner::new();
        let (shells, opener) = FakeShells::gated();
        let mgr = SessionManager::new(sp.clone(), shells, SessionOptions::default());
        (TermHandle::new("a", mgr, 80, 24), sp, opener)
    }

    /// Keys, committed text and a paste made while the shell starts arrive in order; a plugin's input, Flare's own
    /// words, a remote viewer's typing and a mouse report do not wait for it.
    #[test]
    fn only_the_persons_typing_waits_for_a_starting_shell() {
        let (h, sp, opener) = gated();
        h.start(start_opts());
        assert!(h.takes_typing());
        assert!(h.send_key(&key_a()));
        h.send_text("b");
        assert!(!h.plugin_input(PluginInput::Paste("P")));
        h.plugin_input(PluginInput::Enter);
        h.plugin_input(PluginInput::Choose(1));
        h.session_key(SessionKey::Enter);
        h.write_report(b"R");
        h.remote_input(&[RemoteIntent::Text("V".into())]);
        h.paste("c d");
        opener.open();
        wait_until("the shell", || h.shell_id().is_some());
        h.send_text("e");
        let f = sp.made()[0].clone();
        wait_until("the typing", || f.written().ends_with(b"e"));
        assert_eq!(f.written(), b"abc de");
    }

    /// Nobody knows yet whether a starting shell brackets a paste, so no line of an early one may run by itself.
    #[test]
    fn a_paste_with_lines_never_runs_in_a_starting_shell() {
        let (h, sp, opener) = gated();
        h.start(start_opts());
        h.paste("rm -rf build\r\nmake\n");
        opener.open();
        wait_until("the shell", || h.shell_id().is_some());
        h.send_text("|");
        let f = sp.made()[0].clone();
        wait_until("the typing", || f.written().ends_with(b"|"));
        let got = String::from_utf8(f.written()).unwrap();
        assert!(!got.contains(['\r', '\n']), "{got:?}");
        assert!(got.starts_with("rm -rf build make"), "{got:?}");
    }

    /// A sent line, Ctrl+C and Ctrl+D can end an agent; letters, arrows and a bracketed paste cannot.
    #[test]
    fn only_a_line_and_the_end_keys_count_as_an_end() {
        let t = T::started();
        t.h.send_text("exit");
        assert!(t.h.send_key(&key_a()));
        assert!(t.h.send_key(&KeyEvent::new("ArrowUp", "ArrowUp")));
        t.h.write_paste("a\rb", true);
        assert_eq!(t.h.end_keys(), 0);
        assert!(t.h.send_key(&KeyEvent::new("Enter", "Enter")));
        assert!(t.h.send_key(&KeyEvent::new("c", "KeyC").text("c").ctrl()));
        assert!(t.h.send_key(&KeyEvent::new("d", "KeyD").text("d").ctrl()));
        t.h.send_text("/exit\r");
        assert!(t.h.session_key(SessionKey::Enter));
        assert_eq!(t.h.end_keys(), 5);
    }

    /// Early typing lands at the first prompt, so that prompt is not told as an empty one (rule 1381); the next one is.
    #[test]
    fn the_first_prompt_after_early_typing_is_not_an_empty_one() {
        let (h, sp, opener) = gated();
        h.start(start_opts());
        h.send_text("abc");
        assert!(h.drain_events().contains(&TermEvent::Typed));
        opener.open();
        wait_until("the shell", || h.shell_id().is_some());
        let told = |feed: &[u8]| {
            sp.made()[0].feed(feed);
            let mut got = Vec::new();
            let end = Instant::now() + Duration::from_secs(3);
            while !got.iter().any(|e| matches!(e, TermEvent::Cwd(_))) && Instant::now() < end {
                got.extend(h.drain_events());
                std::thread::sleep(Duration::from_millis(5));
            }
            got.retain(|e| matches!(e, TermEvent::Cwd(_) | TermEvent::Typed));
            got
        };
        let cwd = |p: &str| TermEvent::Cwd(p.into());
        assert_eq!(
            told(b"\x1b]9;9;C:\\one\x07> "),
            [cwd("C:\\one"), TermEvent::Typed]
        );
        assert_eq!(told(b"\x1b]9;9;C:\\two\x07> "), [cwd("C:\\two")]);
    }

    /// A key typed before an agent's tab has its session is dropped: it could answer a question nobody has seen.
    #[test]
    fn typing_never_waits_for_a_tab_that_starts_an_agent() {
        let resume = |fork| StartOptions {
            resume: Some(RID.into()),
            fork,
            ..start_opts()
        };
        let (h, sp, opener) = gated();
        h.start(resume(false));
        assert!(!h.takes_typing());
        h.send_text("1");
        h.send_text("\r");
        h.paste("y");
        opener.open();
        wait_until("the shell", || h.shell_id().is_some());
        h.send_text("later");
        let f = sp.made()[0].clone();
        wait_until("the typing", || f.written().ends_with(b"later"));
        assert_eq!(f.written(), b"later");
        // A fork, and a remote tab that resumes on its host, start an agent too.
        let on_host = StartOptions {
            remote: Some(crate::remote_pty::RemoteSpec {
                machine: "studio".into(),
                folder: "/srv/proj".into(),
                resume: Some(RID.into()),
                past: None,
                live: crate::remote_pty::RemoteLive::default(),
            }),
            ..start_opts()
        };
        let (h, _sp, opener) = gated();
        h.start(resume(true));
        assert!(!h.takes_typing());
        opener.open();
        let remote = crate::fake::FakeRemote::new();
        remote.hold();
        let sp = Arc::new(crate::pty::RoutingSpawner {
            local: FakeSpawner::new(),
            remote: remote.clone(),
        });
        let mgr = SessionManager::new(sp, FakeShells::new(), SessionOptions::default());
        let h = TermHandle::new("r", mgr, 80, 24);
        h.start(on_host);
        assert!(!h.takes_typing());
        remote.release();
        // A remote tab that is brought back shows whatever runs on its host now, an agent's question too.
        let remote = crate::fake::FakeRemote::new();
        remote.hold();
        let sp = Arc::new(crate::pty::RoutingSpawner {
            local: FakeSpawner::new(),
            remote: remote.clone(),
        });
        let mgr = SessionManager::new(sp, FakeShells::new(), SessionOptions::default());
        let h = TermHandle::new("b", mgr, 80, 24);
        h.start(StartOptions {
            remote: Some(crate::remote_pty::RemoteSpec {
                machine: "studio".into(),
                folder: "/srv/proj".into(),
                resume: None,
                past: None,
                live: crate::remote_pty::RemoteLive::new(Some("t1".into()), 0, None),
            }),
            ..start_opts()
        });
        assert!(!h.takes_typing());
        remote.release();
    }

    /// A paste made before a remote tab has its session still crosses as one paste (rule 292).
    #[test]
    fn a_paste_before_the_remote_session_is_there_crosses_as_one_paste() {
        let remote = crate::fake::FakeRemote::new();
        remote.hold();
        let sp = Arc::new(crate::pty::RoutingSpawner {
            local: FakeSpawner::new(),
            remote: remote.clone(),
        });
        let mgr = SessionManager::new(sp, FakeShells::new(), SessionOptions::default());
        let h = TermHandle::new("r", mgr, 80, 24);
        h.start(StartOptions {
            remote: Some(crate::remote_pty::RemoteSpec {
                machine: "studio".into(),
                folder: "/srv/proj".into(),
                resume: None,
                past: None,
                live: crate::remote_pty::RemoteLive::default(),
            }),
            ..start_opts()
        });
        wait_until("the spawn", || !remote.made().is_empty());
        h.send_text("a");
        h.paste("one\ntwo");
        remote.release();
        let io = remote.made()[0].1.clone();
        let mut got = Vec::new();
        let end = Instant::now() + Duration::from_secs(3);
        while got.len() < 2 && Instant::now() < end {
            got.extend(io.take_outgoing(Duration::from_millis(20)).intents);
        }
        assert_eq!(
            got,
            vec![
                RemoteIntent::Text("a".into()),
                RemoteIntent::Paste("one\rtwo".into())
            ]
        );
    }

    // The resume reveal.

    const RID: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";

    struct R {
        t: T,
        now: Arc<std::sync::atomic::AtomicU64>,
    }

    impl R {
        fn at(&self, ms: u64) {
            self.now.store(ms, Ordering::SeqCst);
        }
        fn tick(&self, ms: u64) {
            self.at(ms);
            self.t.h.reveal_tick();
        }
        fn feed(&self, bytes: &[u8]) {
            self.t.fake().feed(bytes);
        }
        /// Feeds a marker line and waits for it, so everything before it is parsed.
        fn sync(&self, marker: &str) {
            self.feed(marker.as_bytes());
            let m = marker.to_string();
            wait_until("the marker", || self.t.text().contains(&m));
        }
        fn revealed_events(&self) -> usize {
            self.t
                .h
                .drain_events()
                .iter()
                .filter(|e| **e == TermEvent::Revealed)
                .count()
        }
    }

    impl T {
        fn text(&self) -> String {
            let g = self.h.snapshot();
            (0..g.rows())
                .map(|r| {
                    (0..g.cols())
                        .map(|c| g.cell(c, r).ch)
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
    }

    fn resumed_with(resume: Option<&str>) -> R {
        let t = T::new();
        let now = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let n = Arc::clone(&now);
        t.h.set_clock(Arc::new(move || n.load(Ordering::SeqCst)));
        t.h.start(StartOptions {
            resume: resume.map(str::to_string),
            ..start_opts()
        });
        wait_until("the spawn", || !t.sp.made().is_empty());
        wait_until("Started", || t.has(&TermEvent::Started));
        R { t, now }
    }

    fn resumed() -> R {
        resumed_with(Some(RID))
    }

    #[test]
    fn a_resume_never_writes_into_the_shell() {
        let r = resumed();
        r.feed(b"PS C:\\work> ");
        r.sync("one");
        r.feed(b"\x1b]0;claude\x07");
        r.sync("two");
        assert!(r.t.fake().written().is_empty());
    }

    #[test]
    fn the_clear_alone_makes_no_reply() {
        let mut e = Emulator::new(80, 24);
        assert!(e.feed(reveal::CLEAR).is_empty());
    }

    #[test]
    fn a_resume_clears_the_grid_just_before_the_agents_title() {
        let r = resumed();
        r.at(3600);
        r.feed(b"PS C:\\work> \x1b]0;claude\x07agent text");
        wait_until("agent text", || r.t.text().contains("agent text"));
        assert!(!r.t.text().contains("PS C:"));
        assert!(r.t.fake().written().is_empty());
    }

    #[test]
    fn the_clear_is_written_once() {
        let r = resumed();
        r.feed(b"\x1b]0;claude\x07first");
        wait_until("first", || r.t.text().contains("first"));
        r.feed(b"typed\x1b]0;claude\x07");
        r.sync("after");
        assert!(r.t.text().contains("typed"));
    }

    #[test]
    fn a_shell_title_or_a_folder_called_claude_clears_nothing() {
        let r = resumed();
        r.feed(b"prompt one\x1b]0;C:\\Users\\me\\Documents\\Claude\x07");
        r.feed(b"\x1b]0;pwsh\x07");
        r.sync(" end");
        assert!(r.t.text().contains("prompt one"));
    }

    #[test]
    fn the_terminal_is_revealed_150_ms_after_the_agents_own_title() {
        let r = resumed();
        r.at(3600);
        r.feed(b"\x1b]0;claude\x07");
        r.sync("x");
        r.at(5410);
        r.feed("\x1b]0;\u{2733} Claude Code\x07".as_bytes());
        r.sync("y");
        r.tick(5559);
        assert!(r.t.h.resuming());
        r.tick(5560);
        assert!(!r.t.h.resuming());
        r.tick(9000);
        assert_eq!(r.revealed_events(), 1);
    }

    #[test]
    fn the_alternate_screen_reveals_too() {
        let r = resumed();
        r.at(3600);
        r.feed(b"\x1b]0;claude\x07");
        r.sync("x");
        r.at(5445);
        r.feed(b"\x1b[?1049h");
        wait_until("the alt screen", || r.t.h.mode().alt_screen);
        r.tick(5594);
        assert!(r.t.h.resuming());
        r.tick(5595);
        assert!(!r.t.h.resuming());
    }

    #[test]
    fn a_key_a_paste_an_exit_and_a_failed_spawn_reveal_at_once() {
        let r = resumed();
        assert!(r.t.h.resuming());
        r.t.h.send_key(&key_a());
        assert!(!r.t.h.resuming());
        let r = resumed();
        r.t.h.paste("hi");
        assert!(!r.t.h.resuming());
        let r = resumed();
        r.t.fake().exit(0);
        wait_until("the reveal", || !r.t.h.resuming());
        let t = T::new();
        t.sp.fail_next_spawn();
        t.h.start(StartOptions {
            resume: Some(RID.into()),
            ..start_opts()
        });
        wait_until("StartFailed", || t.has(&TermEvent::StartFailed));
        assert!(!t.h.resuming());
    }

    #[test]
    fn the_ceiling_reveals_whatever_is_there() {
        let r = resumed();
        r.tick(11_999);
        assert!(r.t.h.resuming());
        r.tick(12_000);
        assert!(!r.t.h.resuming());
    }

    #[test]
    fn a_plain_tab_is_never_resuming_or_cleared() {
        let r = resumed_with(None);
        assert!(!r.t.h.resuming());
        r.feed(b"keep me\x1b]0;claude\x07");
        r.sync(" end");
        assert!(r.t.text().contains("keep me"));
        r.tick(20_000);
        assert_eq!(r.revealed_events(), 0);
    }

    #[test]
    fn a_title_split_across_two_chunks_does_not_clear_but_the_ceiling_still_reveals() {
        let r = resumed();
        r.sync("shell text");
        r.feed(b"\x1b]0;cla");
        r.sync(" ");
        r.feed(b"ude\x07");
        r.sync("z");
        assert!(r.t.text().contains("shell text"));
        r.tick(12_000);
        assert!(!r.t.h.resuming());
    }

    /// A fork whose id is missing or bad ends as a failed start: no shell, and never a plain resume of that session.
    #[test]
    fn a_fork_with_a_bad_id_starts_no_shell() {
        for bad in [None, Some("codex:last"), Some("abcdef01"), Some("x; calc")] {
            let t = T::new();
            t.h.start(StartOptions {
                resume: bad.map(str::to_string),
                fork: true,
                ..start_opts()
            });
            wait_until("StartFailed", || t.has(&TermEvent::StartFailed));
            assert!(t.sp.made().is_empty(), "{bad:?}");
            assert!(!t.h.resuming(), "{bad:?}");
        }
    }

    /// A fork with a session id starts the fork line, never the plain resume, behind the same cover a resume has.
    #[test]
    fn a_fork_with_a_session_id_starts_the_fork_line() {
        let sp = FakeSpawner::new();
        let def = flare_shells::list::ShellDef {
            id: "pwsh".into(),
            name: "PowerShell 7".into(),
            exe: "pwsh.exe".into(),
            args: vec!["-NoLogo".into(), "-Command".into(), "hook".into()],
        };
        let mgr = SessionManager::new(
            sp.clone(),
            FakeShells::with(vec![def]),
            SessionOptions::default(),
        );
        let h = TermHandle::new("a", mgr, 80, 24);
        h.start(StartOptions {
            resume: Some(RID.into()),
            fork: true,
            ..start_opts()
        });
        assert!(h.resuming());
        wait_until("the spawn", || !sp.made().is_empty());
        let spec = sp.made()[0].spec();
        assert!(spec.args[2].contains("claude --resume $r --fork-session"));
        assert!(
            spec.env
                .contains(&("FLARE_RESUME_ID".to_string(), RID.to_string()))
        );
    }

    #[test]
    fn the_failed_spawn_line_still_shows() {
        let t = T::new();
        t.sp.fail_next_spawn();
        t.h.start(StartOptions {
            resume: Some(RID.into()),
            ..start_opts()
        });
        wait_until("StartFailed", || t.has(&TermEvent::StartFailed));
        assert!(t.row0().starts_with("Could not start the shell."));
    }

    #[test]
    fn start_spawns_and_output_reaches_the_grid() {
        let t = T::new();
        t.h.start(start_opts());
        wait_until("the spawn", || !t.sp.made().is_empty());
        t.fake().feed(b"hello\r\n");
        wait_until("hello", || t.row0() == "hello");
        wait_until("Started", || t.has(&TermEvent::Started));
        assert!(t.h.drain_events().contains(&TermEvent::Started));
    }

    #[test]
    fn a_failed_spawn_writes_the_red_line() {
        let t = T::new();
        t.sp.fail_next_spawn();
        t.h.start(start_opts());
        wait_until("StartFailed", || t.has(&TermEvent::StartFailed));
        assert!(t.row0().starts_with("Could not start the shell."));
        assert_eq!(t.h.snapshot().cell(0, 0).fg, Color::Indexed(1));
    }

    #[test]
    fn typing_marks_last_typed_and_replies_do_not() {
        let t = T::started();
        assert!(t.h.last_typed().is_none());
        t.fake().feed(b"\x1b[5n");
        wait_until("the reply", || t.fake().written() == b"\x1b[0n");
        assert!(t.h.last_typed().is_none());
        assert!(t.h.send_key(&key_a()));
        wait_until("the key", || t.fake().written().ends_with(b"a"));
        assert!(t.h.last_typed().is_some());
    }

    #[test]
    fn every_parsed_slice_leaves_a_cursor_stop() {
        let t = T::started();
        let _ = t.h.take_cursor_stops();
        t.fake().feed(b"\x1b[10;3Hinput");
        wait_until("the first slice", || t.text().contains("input"));
        t.fake().feed(b"\x1b[2;1Hstream");
        wait_until("the second slice", || t.text().contains("stream"));
        let stops = t.h.take_cursor_stops();
        assert!(stops.iter().any(|s| s.line == 9), "{stops:?}");
        assert_eq!(stops.last().map(|s| s.line), Some(1), "{stops:?}");
        assert!(t.h.take_cursor_stops().is_empty());
    }

    /// Rule 1206: a stop is stamped on the monotonic clock the UI's key times use, between the moment
    /// before its bytes came and the moment it was read, and stops never go back in time.
    #[test]
    fn a_cursor_stop_is_stamped_on_the_monotonic_clock() {
        let t = T::started();
        let _ = t.h.take_cursor_stops();
        let before = Instant::now();
        t.fake().feed(b"\x1b[10;3Hinput");
        wait_until("the first slice", || t.text().contains("input"));
        t.fake().feed(b"\x1b[2;1Hstream");
        wait_until("the second slice", || t.text().contains("stream"));
        let after = Instant::now();
        let stops = t.h.take_cursor_stops();
        assert!(!stops.is_empty());
        for s in &stops {
            assert!(s.at >= before && s.at <= after, "{stops:?}");
        }
        assert!(stops.windows(2).all(|w| w[0].at <= w[1].at), "{stops:?}");
    }

    /// A chat's tab: no way of this handle writes a byte into the shell behind it, and a program there still gets what
    /// the terminal answers by itself.
    #[test]
    fn a_held_handle_writes_nothing_by_any_way() {
        use crate::mouse_report::MouseButton;
        let t = T::started();
        t.fake().feed(b"\x1b[?1000h\x1b[?1006h");
        wait_until("the mouse mode", || t.h.mode().sgr_mouse);
        let before = t.fake().written();
        t.h.hold_typing(true);
        assert!(!t.h.send_key(&key_a()));
        t.h.send_text("x");
        t.h.paste("x");
        t.h.paste_unsent("x");
        for p in [
            PluginInput::Paste("x"),
            PluginInput::Enter,
            PluginInput::Choose(1),
            PluginInput::Key(flare_agent::form_widget::FormKey::Down),
            PluginInput::Type("x"),
        ] {
            assert!(!t.h.plugin_input(p));
        }
        assert!(!t.h.session_key(SessionKey::Exit));
        assert!(!t.h.session_key(SessionKey::Start {
            shell: "pwsh",
            resume: None,
            switch: false,
        }));
        let press = RemoteMouse {
            act: RemoteMouseAct::Press,
            button: Some(MouseButton::Left),
            col: 1,
            row: 1,
            mods: Default::default(),
        };
        let far = [
            RemoteIntent::Text("x".into()),
            RemoteIntent::Paste("x".into()),
            RemoteIntent::Mouse(press),
        ];
        assert_eq!(t.h.remote_input(&far), 0);
        t.h.wheel(1, 1, 1, false);
        t.h.wheel_lines(1, 1, 1, false);
        t.h.write_report(b"x");
        assert!(!t.h.cd("C:\\x"));
        assert!(t.h.last_typed().is_none(), "nothing counts as typed");
        // The cursor's place, asked by the program: written, and nothing before it.
        t.fake().feed(b"\x1b[6n");
        wait_until("the answer", || t.fake().written().len() > before.len());
        let new = t.fake().written()[before.len()..].to_vec();
        assert!(new.starts_with(b"\x1b[") && new.ends_with(b"R"), "{new:?}");
        t.h.hold_typing(false);
        t.h.send_text("y");
        wait_until("typing again", || t.fake().written().ends_with(b"y"));
    }

    #[test]
    fn cd_is_not_typing() {
        let t = T::started();
        assert!(t.h.cd("C:\\x"));
        wait_until("the cd line", || {
            String::from_utf8_lossy(&t.fake().written())
                .contains("Set-Location -LiteralPath 'C:\\x'\r")
        });
        assert!(t.h.last_typed().is_none());
    }

    fn feed_lines(t: &T, n: usize) {
        let mut s = String::new();
        for i in 0..n {
            s.push_str(&format!("line{i}\r\n"));
        }
        t.fake().feed(s.as_bytes());
        let last = format!("line{}", n - 1);
        wait_until("the lines", || {
            let e = t.h.emu.lock();
            (0..e.rows() as i32).any(|r| e.row_text(r) == last)
        });
    }

    #[test]
    fn a_key_snaps_the_view_back_to_the_bottom() {
        let t = T::started();
        feed_lines(&t, 100);
        t.h.wheel(2, 0, 0, false);
        assert!(t.h.emu.lock().display_offset() > 0);
        t.h.send_key(&key_a());
        assert_eq!(t.h.emu.lock().display_offset(), 0);
    }

    #[test]
    fn an_open_synchronized_update_still_shows() {
        let t = T::started();
        t.fake().feed(b"\x1b[?2026hhi");
        wait_until("hi", || t.row0() == "hi");
    }

    #[test]
    fn resize_before_the_shell_exists_is_applied_at_birth() {
        let t = T::new();
        t.h.resize(100, 30);
        t.h.start(start_opts());
        wait_until("the spawn", || !t.sp.made().is_empty());
        let s = t.fake().spec();
        assert_eq!((s.cols, s.rows), (100, 30));
    }

    #[test]
    fn resize_updates_the_emulator_and_the_pty() {
        let t = T::started();
        t.h.resize(90, 20);
        let g = t.h.snapshot();
        assert_eq!((g.cols(), g.rows()), (90, 20));
        wait_until("the pty size", || t.fake().size() == (90, 20));
    }

    #[test]
    fn the_wheel_scrolls_the_normal_screen_and_sends_arrows_on_the_alt_screen() {
        let t = T::started();
        feed_lines(&t, 100);
        t.h.wheel(1, 0, 0, false);
        assert_eq!(t.h.emu.lock().display_offset(), 3);
        t.fake().feed(b"\x1b[?1049h");
        wait_until("the alt screen", || t.h.mode().alt_screen);
        t.h.wheel(1, 0, 0, false);
        wait_until("arrows", || {
            t.fake().written().ends_with(b"\x1b[A\x1b[A\x1b[A")
        });
        assert!(t.h.last_typed().is_none());
    }

    /// Rule 1710: a program that owns the mouse on the main screen (AGY's question) gets the plain
    /// wheel as reports, but Shift+wheel moves Flare's view and writes nothing; on the alternate
    /// screen Shift+wheel is a report as before.
    #[test]
    fn shift_wheel_scrolls_the_view_under_a_mouse_program_on_the_main_screen() {
        let t = T::started();
        feed_lines(&t, 100);
        t.fake().feed(b"\x1b[?1000h\x1b[?1006h");
        wait_until("mouse tracking", || {
            t.h.mode().mouse != crate::click_caret::MouseTracking::None && t.h.mode().sgr_mouse
        });
        let before = t.fake().written().len();
        assert!(t.h.wheel(1, 0, 0, true), "the view moved");
        assert_eq!(t.h.emu.lock().display_offset(), 3);
        assert!(t.h.wheel_lines(-1, 0, 0, true), "a Mac line moves it too");
        assert_eq!(t.h.emu.lock().display_offset(), 2);
        assert_eq!(
            t.fake().written().len(),
            before,
            "no report for Shift+wheel"
        );
        assert!(!t.h.wheel(1, 0, 0, false));
        wait_until("a plain wheel report", || {
            t.fake().written().ends_with(b"\x1b[<64;1;1M")
        });
        t.fake().feed(b"\x1b[?1049h");
        wait_until("the alt screen", || t.h.mode().alt_screen);
        let n = t.fake().written().len();
        assert!(
            !t.h.wheel(-1, 0, 0, true),
            "the alt screen has no view to move"
        );
        wait_until("a Shift+wheel report on the alt screen", || {
            t.fake().written().len() > n && t.fake().written().ends_with(b"\x1b[<65;1;1M")
        });
        assert!(t.h.last_typed().is_none());
    }

    #[test]
    fn a_wheel_says_when_the_view_moved_so_the_window_can_redraw() {
        let t = T::started();
        feed_lines(&t, 100);
        assert!(
            t.h.wheel(1, 0, 0, false),
            "a scroll of the view must be reported"
        );
        t.fake().feed(b"\x1b[?1049h");
        wait_until("the alt screen", || t.h.mode().alt_screen);
        assert!(
            !t.h.wheel(1, 0, 0, false),
            "arrows sent to the program are not a view change"
        );
    }

    #[test]
    fn a_paste_is_bracketed_only_when_asked() {
        let t = T::started();
        t.h.paste("a\nb");
        wait_until("plain", || t.fake().written() == b"a\rb");
        assert!(t.h.last_typed().is_some());
        t.fake().feed(b"\x1b[?2004h");
        wait_until("mode", || t.h.mode().bracketed_paste);
        t.h.paste("a\nb");
        wait_until("bracketed", || {
            t.fake().written().ends_with(b"\x1b[200~a\rb\x1b[201~")
        });
    }

    #[test]
    fn output_wakes_the_ui() {
        let t = T::started();
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = Arc::clone(&n);
        t.h.set_waker(Arc::new(move || {
            n2.fetch_add(1, Ordering::SeqCst);
        }));
        let _ = t.h.snapshot();
        assert!(!t.h.is_dirty());
        t.fake().feed(b"x");
        wait_until("a wake", || n.load(Ordering::SeqCst) >= 1);
        assert!(t.h.is_dirty());
        let _ = t.h.snapshot();
        assert!(!t.h.is_dirty());
    }

    /// Fills the history with `n` numbered rows and selects all of them.
    fn select_all_rows(t: &T, n: usize) {
        t.h.with_emu(|e| {
            for i in 0..n {
                e.feed(format!("row {i:05}\r\n").as_bytes());
            }
            let total = e.history_size() + e.rows();
            e.sel_apply(SelOut::Set(SelSpec {
                block: false,
                start: Anchor { row: 0, b: 0 },
                end: Anchor {
                    row: total - 1,
                    b: 80,
                },
            }));
        });
    }

    fn read_async(t: &T) -> Option<String> {
        let (tx, rx) = std::sync::mpsc::channel();
        t.h.selection_text_async(Box::new(move |text| {
            let _ = tx.send(text);
        }));
        rx.recv_timeout(Duration::from_secs(20)).expect("done")
    }

    #[test]
    fn a_big_copy_delivers_the_exact_text_later() {
        let t = T::started();
        select_all_rows(&t, 600);
        let want = t.h.with_emu_quiet(|e| e.sel_text());
        assert_eq!(read_async(&t), Some(want));
    }

    #[test]
    fn a_selection_changed_mid_read_copies_nothing() {
        // 10,000 rows take many chunks; the change lands while the worker is still reading.
        let t = T::started();
        select_all_rows(&t, 10_000);
        let (tx, rx) = std::sync::mpsc::channel();
        t.h.selection_text_async(Box::new(move |text| {
            let _ = tx.send(text);
        }));
        t.h.with_emu(|e| e.sel_clear());
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(20)).expect("done"),
            None
        );
    }

    #[test]
    #[ignore = "release timing"]
    fn the_ui_snapshot_never_waits_more_than_5_ms_for_a_copy() {
        let t = T::started();
        select_all_rows(&t, 10_000);
        let (tx, rx) = std::sync::mpsc::channel();
        t.h.selection_text_async(Box::new(move |text| {
            let _ = tx.send(text);
        }));
        let mut longest = Duration::ZERO;
        let text = loop {
            let started = Instant::now();
            let _ = t.h.snapshot();
            longest = longest.max(started.elapsed());
            if let Ok(text) = rx.try_recv() {
                break text;
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        assert!(text.is_some());
        assert!(
            longest < Duration::from_millis(5),
            "the longest snapshot wait was {longest:?}"
        );
    }
    #[test]
    fn with_emu_marks_dirty_and_wakes() {
        let t = T::started();
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = Arc::clone(&n);
        t.h.set_waker(Arc::new(move || {
            n2.fetch_add(1, Ordering::SeqCst);
        }));
        let _ = t.h.snapshot();
        let before = n.load(Ordering::SeqCst);
        assert!(!t.h.with_emu_quiet(|e| e.has_selection()));
        assert!(!t.h.is_dirty());
        t.h.with_emu(|e| e.sel_clear());
        assert!(t.h.is_dirty());
        assert_eq!(n.load(Ordering::SeqCst), before + 1);
    }

    #[test]
    fn bells_are_gated_to_one_a_second() {
        let t = T::started();
        for _ in 0..3 {
            t.fake().feed(b"\x07");
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(100));
        let bells =
            t.h.drain_events()
                .iter()
                .filter(|e| **e == TermEvent::Bell)
                .count();
        assert_eq!(bells, 1);
    }

    #[test]
    fn the_exit_comes_after_the_last_output() {
        let t = T::started();
        t.fake().feed(b"bye");
        t.fake().exit(3);
        wait_until("the exit", || t.has(&TermEvent::Exited(Some(3))));
        assert_eq!(t.row0(), "bye");
        assert_eq!(t.h.drain_events().last(), Some(&TermEvent::Exited(Some(3))));
    }

    #[test]
    fn start_sends_the_real_size_once_more() {
        let t = T::new();
        t.h.resize(100, 30);
        t.h.start(start_opts());
        wait_until("the spawn", || !t.sp.made().is_empty());
        wait_until("Started", || t.has(&TermEvent::Started));
        wait_until("the resize", || t.fake().resize_calls() == 1);
        assert_eq!(t.fake().size(), (100, 30));
    }

    #[test]
    fn output_keeps_being_parsed_while_nothing_looks() {
        let t = T::started();
        t.fake().feed(b"first\r\n");
        let mut s = String::new();
        for i in 0..50 {
            s.push_str(&format!("more{i}\r\n"));
        }
        t.fake().feed(s.as_bytes());
        std::thread::sleep(Duration::from_millis(200));
        let g = t.h.snapshot();
        let text: Vec<String> = (0..g.rows())
            .map(|r| (0..g.cols()).map(|c| g.cell(c, r).ch).collect::<String>())
            .collect();
        assert!(text.iter().any(|l| l.starts_with("more49")));
        assert!(t.h.emu.lock().history_size() > 0);
        assert!(!text.iter().any(|l| l.starts_with("first")));
    }

    #[test]
    fn osc_events_reach_the_app() {
        let t = T::started();
        t.fake()
            .feed(b"\x1b]0;t\x07\x1b]9;9;C:\\w\x1b\\\x1b]52;c;aGk=\x07");
        wait_until("the events", || {
            lk(&t.h.sh.events)
                .iter()
                .any(|e| matches!(e, TermEvent::ClipboardWrite(_)))
        });
        let evs = t.h.drain_events();
        assert!(evs.contains(&TermEvent::Title("t".into())));
        assert!(evs.contains(&TermEvent::Cwd("C:\\w".into())));
        assert!(evs.contains(&TermEvent::ClipboardWrite("hi".into())));
    }

    fn key(k: &str, code: &str) -> KeyEvent {
        KeyEvent::new(k, code)
    }

    #[test]
    fn output_is_one_event_per_drained_batch() {
        let t = T::started();
        t.h.drain_events();
        for _ in 0..5 {
            t.h.sh.emu.lock().feed(b"x");
            t.h.sh.note_output();
        }
        assert_eq!(t.h.drain_events(), vec![TermEvent::Output]);
        t.h.sh.note_output();
        assert_eq!(t.h.drain_events(), vec![TermEvent::Output]);
        t.fake().exit(0);
        wait_until("the exit", || t.has(&TermEvent::Exited(Some(0))));
        assert_eq!(t.h.drain_events(), vec![TermEvent::Exited(Some(0))]);
    }

    #[test]
    fn output_does_not_reorder_a_title() {
        let t = T::started();
        t.h.drain_events();
        t.fake().feed(b"\x1b]0;t1\x07text");
        wait_until("Output", || t.has(&TermEvent::Output));
        assert_eq!(
            t.h.drain_events(),
            vec![TermEvent::Title("t1".into()), TermEvent::Output]
        );
    }

    /// Rule 1381: the session rows type only their fixed words, each as typing; a start line only for a shell it is
    /// made for, and an id that is not a session id starts a new Claude.
    #[test]
    fn the_session_keys_write_only_their_fixed_words() {
        let t = T::started();
        t.h.drain_events();
        assert!(t.h.session_key(SessionKey::Exit));
        assert!(t.h.session_key(SessionKey::AccountExit));
        assert!(t.h.session_key(SessionKey::Enter));
        assert!(t.h.session_key(SessionKey::Interrupt));
        assert!(t.h.session_key(SessionKey::RemoteControl));
        assert!(t.h.session_key(SessionKey::RemoteControlOff));
        assert!(t.h.session_key(SessionKey::RemoteControlClear));
        wait_until("the keys", || {
            t.fake().written() == b"/exitn\r\x1b/remote-control off\x15"
        });
        assert_eq!(t.h.drain_events(), vec![TermEvent::Typed; 7]);
        let id = "5a1d0c2e-1111-4222-8333-94445555a666";
        assert!(t.h.session_key(SessionKey::Start {
            shell: "pwsh",
            resume: Some(id),
            switch: false,
        }));
        assert!(t.h.session_key(SessionKey::Start {
            shell: "pwsh",
            resume: Some("x; calc"),
            switch: true,
        }));
        assert!(!t.h.session_key(SessionKey::Start {
            shell: "wsl-Arch",
            resume: None,
            switch: false,
        }));
        let want = format!("/exitn\r\x1b/remote-control off\x15claude --resume {id}\rclaude\r");
        wait_until("the lines", || t.fake().written() == want.as_bytes());
        std::thread::sleep(std::time::Duration::from_millis(50)); // sync-ok: test code only
        assert_eq!(
            String::from_utf8(t.fake().written()).unwrap(),
            want,
            "nothing for the unknown shell"
        );
        // Rule 1722: the compact word, with no Enter of its own.
        assert!(t.h.session_key(SessionKey::Compact));
        let mut want = format!("{want}/compact");
        wait_until("/compact", || t.fake().written() == want.as_bytes());
        // The sentences Flare types by itself, every form of them, with no Enter of their own.
        let pr = |checks, conflict, review| FixedLine::PullRequest {
            number: NonZeroU32::new(12).unwrap(),
            checks,
            conflict,
            review,
        };
        const REVIEW: &str = "new review or comment from a member or collaborator";
        let lines = [
            (
                FixedLine::Continue,
                "Continue where you left off.".to_string(),
            ),
            (pr(true, false, false), told("checks failed")),
            (pr(false, true, false), told("merge conflict")),
            (pr(false, false, true), told(REVIEW)),
            (pr(true, true, false), told("checks failed, merge conflict")),
            (
                pr(true, false, true),
                told(&format!("checks failed, {REVIEW}")),
            ),
            (
                pr(false, true, true),
                told(&format!("merge conflict, {REVIEW}")),
            ),
            (
                pr(true, true, true),
                told(&format!("checks failed, merge conflict, {REVIEW}")),
            ),
        ];
        for (line, words) in lines {
            assert_eq!(line.text(), words);
            assert!(
                !words.contains(|c: char| c.is_control() || "#@/!".contains(c)),
                "{words}"
            );
            assert!(t.h.session_key(SessionKey::Line(line)));
            want.push_str(&words);
            wait_until("the line", || t.fake().written() == want.as_bytes());
        }
        // Nothing to tell: nothing typed, not even as typing.
        t.h.drain_events();
        assert!(!t.h.session_key(SessionKey::Line(pr(false, false, false))));
        assert!(t.h.drain_events().is_empty());
    }

    fn told(what: &str) -> String {
        format!("Pull request 12: {what}. Please look into it.")
    }

    #[test]
    fn typing_is_one_typed_event_and_the_next_output_queues_after_it() {
        let t = T::started();
        t.h.drain_events();
        assert_eq!(t.h.typed_waiting(), 0);
        t.h.send_key(&key_a());
        assert_eq!(t.h.typed_waiting(), 1, "before any output");
        t.fake().feed(b"echo");
        wait_until("Output", || t.has(&TermEvent::Output));
        assert_eq!(
            t.h.drain_events(),
            vec![TermEvent::Typed, TermEvent::Output]
        );
        assert_eq!(t.h.typed_waiting(), 0);

        t.fake().feed(b"one");
        wait_until("Output", || t.has(&TermEvent::Output));
        t.h.send_key(&key_a());
        t.fake().feed(b"two");
        wait_until("two Outputs", || {
            lk(&t.h.sh.events)
                .iter()
                .filter(|e| **e == TermEvent::Output)
                .count()
                == 2
        });
        assert_eq!(
            t.h.drain_events(),
            vec![TermEvent::Output, TermEvent::Typed, TermEvent::Output]
        );

        t.h.send_text("x");
        t.h.paste("x");
        assert_eq!(t.h.drain_events(), vec![TermEvent::Typed, TermEvent::Typed]);

        // A terminal reply (a DA answer) is not typing.
        t.fake().feed(b"\x1b[c");
        wait_until("the reply", || {
            String::from_utf8_lossy(&t.fake().written()).contains("\x1b[?")
        });
        wait_until("Output", || t.has(&TermEvent::Output));
        assert_eq!(t.h.drain_events(), vec![TermEvent::Output]);
    }

    #[test]
    fn only_the_answer_keys_are_reported() {
        let t = T::started();
        let answers = [
            (key("Enter", "Enter"), "\r"),
            (key("Escape", "Escape"), "\x1b"),
            (key("c", "KeyC").ctrl(), "\x03"),
            (key("1", "Digit1").text("1"), "1"),
            (key("9", "Digit9").text("9"), "9"),
        ];
        for (k, data) in answers {
            t.h.drain_events();
            assert!(t.h.send_key(&k));
            assert_eq!(
                t.h.drain_events(),
                vec![TermEvent::Typed, TermEvent::AnswerKey(data.into())],
                "{data:?}"
            );
        }
        let others = [
            key("0", "Digit0").text("0"),
            key_a(),
            key("ArrowDown", "ArrowDown"),
            key("Tab", "Tab"),
            key(" ", "Space").text(" "),
        ];
        for k in others {
            t.h.drain_events();
            assert!(t.h.send_key(&k));
            assert_eq!(t.h.drain_events(), vec![TermEvent::Typed], "{}", k.key);
        }
    }

    #[test]
    fn a_resize_is_reported_even_when_the_size_is_equal() {
        let t = T::started();
        t.h.drain_events();
        t.h.resize(80, 24);
        t.h.resize(80, 24);
        assert_eq!(
            t.h.drain_events(),
            vec![TermEvent::Resized, TermEvent::Resized]
        );
        t.h.resize(1, 24);
        assert!(t.h.drain_events().is_empty());
    }

    #[test]
    fn the_handle_reads_through_the_emulator() {
        let t = T::started();
        t.fake().feed(b"one\r\ntwo");
        wait_until("two", || {
            t.h.screen_tail(16).last().map(String::as_str) == Some("two")
        });
        assert_eq!(t.h.screen_tail(16), t.h.with_emu_quiet(|e| e.text_tail(16)));
        assert_eq!(t.h.question_rows(), t.h.with_emu_quiet(|e| e.watch_rows()));
        let feeder = {
            let h = Arc::clone(&t.h);
            std::thread::spawn(move || {
                for i in 0..1000 {
                    h.sh.emu.lock().feed(format!("f{i}\r\n").as_bytes());
                }
            })
        };
        for _ in 0..1000 {
            let _ = t.h.screen_tail(16);
            let _ = t.h.question_rows();
        }
        feeder.join().expect("feeder");
    }

    #[test]
    fn write_report_is_not_typing() {
        let t = T::started();
        feed_lines(&t, 60);
        t.h.scroll_view(5);
        let off = t.h.with_emu_quiet(|e| e.display_offset());
        assert!(off > 0);
        t.h.write_report(b"\x1b[M !!");
        wait_until("the report", || t.fake().written() == b"\x1b[M !!");
        assert!(t.h.last_typed().is_none());
        assert_eq!(t.h.with_emu_quiet(|e| e.display_offset()), off);
    }

    /// A wheel report from a view that is scrolled back names the row of the program's screen; over the history it names
    /// the first one.
    #[test]
    fn a_wheel_report_from_a_scrolled_view_names_the_programs_row() {
        let t = T::started();
        t.fake().feed(b"\x1b[?1000h\x1b[?1006h");
        wait_until("the mouse mode", || t.h.mode().sgr_mouse);
        feed_lines(&t, 60);
        t.h.scroll_view(3);
        t.h.wheel(1, 2, 5, false);
        t.h.wheel(1, 2, 1, false);
        let want = b"\x1b[<64;3;3M\x1b[<64;3;1M";
        wait_until("the reports", || t.fake().written().len() >= want.len());
        assert_eq!(t.fake().written(), want);
    }

    #[test]
    fn paste_uses_the_xterm_newline_rule_and_the_frame() {
        let t = T::started();
        t.fake().feed(b"\x1b[?2004h");
        wait_until("mode", || t.h.mode().bracketed_paste);
        t.h.paste("a\nb");
        wait_until("framed", || t.fake().written() == b"\x1b[200~a\rb\x1b[201~");
        let u = T::started();
        u.h.paste("a\nb");
        wait_until("plain", || u.fake().written() == b"a\rb");
    }

    #[test]
    fn paste_still_marks_typing_and_snaps() {
        let t = T::started();
        feed_lines(&t, 60);
        t.h.scroll_view(5);
        assert!(t.h.with_emu_quiet(|e| e.display_offset()) > 0);
        t.h.paste("x");
        wait_until("the paste", || t.fake().written() == b"x");
        assert!(t.h.last_typed().is_some());
        assert_eq!(t.h.with_emu_quiet(|e| e.display_offset()), 0);
    }

    #[test]
    fn shell_id_is_the_resolved_one() {
        let cmd = flare_shells::list::ShellDef {
            id: "cmd".into(),
            name: "Command Prompt".into(),
            exe: "cmd.exe".into(),
            args: Vec::new(),
        };
        let sp = FakeSpawner::new();
        let mgr = SessionManager::new(
            sp.clone(),
            FakeShells::with(vec![cmd]),
            SessionOptions::default(),
        );
        let h = TermHandle::new("a", mgr, 80, 24);
        assert_eq!(h.shell_id(), None);
        h.start(start_opts());
        wait_until("Started", || lk(&h.sh.events).contains(&TermEvent::Started));
        assert_eq!(h.shell_id(), Some("cmd".to_string()));
    }
}
