//! AgentHub: one object per window that owns the agent indicator (Task 28).
//!
//! It holds the `Indicator`, the arm state per tab (whether an agent's keys are armed), the process
//! poll worker, one question watch per tab, the Sonara posts and the diagnostics. It lives on the UI
//! thread and holds no Slint types. The glue feeds it the drained `HostEvent`s in order, tells it
//! when a tab is born or closed, and asks it for marks, kinds and the attention count.
//!
//! Source: Prism Terminal's `useAgentIndicator.ts` (the wiring), the OSC handler and `moveArm` of
//! `TerminalPanel.tsx`, and `pollAgentsSoon` of `ipc.ts`.

use crate::tab_host::HostEvent;
use flare_agent::activity::SUPPRESS_MS;
use flare_agent::arm::{AgentArm, ArmStep, arm_at_start, arm_on_poll, arm_on_prompt, arm_on_title};
use flare_agent::badge::{Attention, AttentionIn, attention_count};
use flare_agent::detect::ProcRow;
use flare_agent::indicator::{Effect, Event, Indicator, Screen};
use flare_agent::kinds::{AgentKind, DetectedAgent};
use flare_agent::osc7501::parse_program_status;
use flare_agent::poll::{AGENT_POLL_MIN, AgentSend, PollDeps, PollHandle, PollWorker};
use flare_agent::question_watch::{QuestionWatch, Reader, RowSource};
use flare_agent::question_widget::{ShownQuestion, same_but_blanks};
use flare_agent::resume::valid_resume;
use flare_agent::reveal::agent_of_resume;
use flare_agent::signal::{HookState, is_session_id, parse_agent_signal, parse_bridge};
use flare_agent::sonara::post_question_shown;
use flare_agent::tab_look::Switches;
use flare_diag::agent_diag::{AgentDiag, DiagSink, DiagValue, MarkSets};
use flare_dictation::route::SendTab;
use flare_surfaces::ended::EndKind;
use flare_term::handle::TermHandle;
use flare_term::session::SessionManager;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

/// Output must settle this long before the question widget is read (PT `questionWatch`).
const QUESTION_SETTLE_MS: u64 = 150;
/// A warm look after a shell really started.
const START_LOOK_MS: u64 = 300;
/// How long the output a remote tab shows as it attaches (the host's screen, then what it missed) is not scored as
/// work (rule 289).
const REMOTE_ATTACH_QUIET_MS: u64 = 3000;
/// Sonara's connect, write and read each get this long (PT: 1500 ms).
const SONARA_TIMEOUT: Duration = Duration::from_millis(1500);

/// What a chat asks the person now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatAsk {
    /// Its own id: two questions with the same words are two.
    pub id: String,
    pub words: ChatWords,
}

/// Its words: a question's own, or the line of a permission. Never the command or the text it is about.
#[cfg_attr(not(any(test, feature = "chat")), allow(dead_code))] // the chat's own code says them
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatWords {
    Choice(String),
    Permission(String),
}

/// `TabHost::handle`.
pub type HandleOf = dyn Fn(&str) -> Option<Arc<TermHandle>>;
/// A tab's `FLARE_TAB_ID`.
pub type TokenOf = dyn Fn(&str) -> Option<String>;
/// An environment lookup.
pub type EnvOf = dyn Fn(&str) -> Option<String> + Send + Sync;

/// What the hub needs from the outside. Every closure is the window's own.
pub struct HubDeps {
    /// Milliseconds, monotonic.
    pub now: Rc<dyn Fn() -> u64>,
    /// Milliseconds since the Unix epoch (production: [`epoch_ms`]): when a tab's listed state changed.
    pub wall: Rc<dyn Fn() -> u64>,
    /// `TabHost::handle`.
    pub handle: Rc<HandleOf>,
    /// `SessionManager::tab_token`: the tab's `FLARE_TAB_ID`.
    pub token: Rc<TokenOf>,
    /// Production: `sonara_post()`, which spawns a short-lived thread. Tests: records.
    pub post_question: Arc<dyn Fn(String, ShownQuestion) + Send + Sync>,
    pub diag: Arc<dyn DiagSink>,
    /// The poll worker wakes the UI thread (into `UiMsg::HubWake`).
    pub wake: Arc<dyn Fn() + Send + Sync>,
    /// An agent known to be here has left, and whatever it asked the terminal for (theme reports)
    /// goes with it.
    pub reports_off: Rc<dyn Fn(&str)>,
}

/// Why the agent's badges and progress must leave a tab (plugins phase 1): they belong to one Claude session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecorGone {
    /// The tab's session changed from one id to another (a first id after none is not a change).
    SessionChanged,
    /// The agent left the tab (its kind is none now): Claude and Codex alike.
    AgentLeft,
}

/// One answer of the poll, queued for the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollMsg {
    pub id: String,
    pub present: bool,
    pub kind: Option<DetectedAgent>,
}

/// Builds the poll's world on the worker thread (tests inject one).
pub type PollWorkerFactory = Box<dyn FnOnce() -> PollDeps + Send>;

pub enum PollSource {
    Real(Arc<SessionManager>),
    #[cfg_attr(not(test), allow(dead_code))] // only the tests build one
    Fake(PollWorkerFactory),
}

/// What the hub asks of the poll. `PollWorker` is the real one; tests record.
pub trait PollCtl {
    fn look_now(&self);
    fn soon(&self, ms: u64);
    fn again(&self, id: &str);
}

impl PollCtl for PollWorker {
    fn look_now(&self) {
        PollWorker::look_now(self);
    }
    fn soon(&self, ms: u64) {
        PollWorker::soon(self, ms);
    }
    fn again(&self, id: &str) {
        PollWorker::again(self, id);
    }
}

/// The indicator's Screen over the live handles. A remote tab's screen is the host's, partly a replay: it reads as
/// blank, so nothing on it raises a question or a background mark here (rule 289), and a question of it stands while its
/// host's word is heard (rule 1814).
struct HandleScreen<'a> {
    handle: &'a dyn Fn(&str) -> Option<Arc<TermHandle>>,
    blind: &'a HashSet<String>,
    /// The host's last word of each remote tab.
    said: &'a HashMap<String, String>,
    /// The tabs that are chats: the screen is a plain shell's, and only the chat takes its question down.
    chats: &'a HashSet<String>,
}

impl Screen for HandleScreen<'_> {
    fn tail(&self, tab: &str, rows: usize) -> Vec<String> {
        if self.blind.contains(tab) || self.chats.contains(tab) {
            return Vec::new();
        }
        (self.handle)(tab)
            .map(|h| h.screen_tail(rows))
            .unwrap_or_default()
    }

    fn host_holds(&self, tab: &str) -> bool {
        self.chats.contains(tab) || self.blind.contains(tab) && self.said.contains_key(tab)
    }

    fn host_works(&self, tab: &str) -> bool {
        self.blind.contains(tab) && self.said.get(tab).is_some_and(|s| s == "working")
    }
}

/// The question watch's rows, read from one handle.
struct HandleRows<'a>(&'a TermHandle);

impl RowSource for HandleRows<'_> {
    fn live_rows(&self) -> Vec<String> {
        self.0.question_rows()
    }
}

/// The rows agy's and Codex's forms are read from: the live screen only. Neither draws more of a form than fits the
/// screen, so what stands above in the history is never part of it (rules 1823, 1980).
struct ScreenRows<'a>(&'a TermHandle);

impl RowSource for ScreenRows<'_> {
    fn live_rows(&self) -> Vec<String> {
        self.0.screen_rows()
    }
}

fn kind_word(k: DetectedAgent) -> String {
    match k {
        DetectedAgent::Claude => "claude",
        DetectedAgent::Codex => "codex",
        DetectedAgent::Agy => "agy",
        DetectedAgent::Other => "other",
    }
    .to_string()
}

/// How long into a question state a read that still gives nothing (`unknown`) is logged even with no settled look
/// (`AgentHub::log_unread`).
const UNREAD_STALE_MS: u64 = 2_000;
/// The most `question-unread` lines one question writes.
const UNREAD_LINES: usize = 4;

/// The production Sonara post: a short-lived thread per post, so the UI thread never waits on the
/// network (rule 34). `env` is how a test points it at a fake `runtime.json`.
pub fn threaded_post(
    env: Arc<EnvOf>,
    timeout: Duration,
) -> Arc<dyn Fn(String, ShownQuestion) + Send + Sync> {
    threaded_post_counted(env, timeout, Arc::new(AtomicUsize::new(0)))
}

/// How many posts may wait for the worker; a Sonara that hangs cannot grow the backlog past this.
const POST_BACKLOG: usize = 8;

/// [`threaded_post`] with a count of the worker threads it started (a test reads it: it is one, once,
/// however many posts come; audit L22).
pub fn threaded_post_counted(
    env: Arc<EnvOf>,
    timeout: Duration,
    started: Arc<AtomicUsize>,
) -> Arc<dyn Fn(String, ShownQuestion) + Send + Sync> {
    let (tx, rx) = std::sync::mpsc::sync_channel::<(String, ShownQuestion)>(POST_BACKLOG);
    let worker = std::thread::Builder::new()
        .name("flare-sonara-post".into())
        .spawn(move || {
            while let Ok((token, shown)) = rx.recv() {
                // sync-ok: the Sonara post worker, never the UI thread
                post_question_shown(&token, &shown, &|k| env(k), timeout);
            }
        });
    match worker {
        Ok(_) => {
            started.fetch_add(1, Ordering::SeqCst);
        }
        Err(e) => log::warn!("could not start the Sonara post thread: {e}"),
    }
    Arc::new(move |token, shown| {
        // Full or gone: the post is dropped, quietly, like every other Sonara failure.
        let _ = tx.try_send((token, shown));
    })
}

/// The post the app uses: the real environment and PT's 1500 ms.
pub fn sonara_post() -> Arc<dyn Fn(String, ShownQuestion) + Send + Sync> {
    threaded_post(Arc::new(|k| std::env::var(k).ok()), SONARA_TIMEOUT)
}

/// The environment of a `--e2e` run's post: the process's `SONARA_HOME` (the test points it at a
/// sandbox) and nothing else, so a run with no sandbox never reaches the owner's `%LOCALAPPDATA%\Sonara`.
pub fn e2e_sonara_env(real: impl Fn(&str) -> Option<String>) -> impl Fn(&str) -> Option<String> {
    move |k| if k == "SONARA_HOME" { real(k) } else { None }
}

/// The Sonara post of a `--e2e` run: [`e2e_sonara_env`] over the real environment, PT's 1500 ms.
pub fn e2e_sonara_post() -> Arc<dyn Fn(String, ShownQuestion) + Send + Sync> {
    threaded_post(
        Arc::new(e2e_sonara_env(|k| std::env::var(k).ok())),
        SONARA_TIMEOUT,
    )
}

/// One tab's question state while it lasts (question bridge, phase 1).
struct QuestionRec {
    /// When the question state began (ms).
    since: u64,
    /// The hub's question count when this question showed: taken anew when the state begins and when the words on
    /// screen change to other words in it (the next of several questions, or the next prompt). With `since`, the
    /// pending question's id; a count, not only the time, since a question, work and a question in one batch of events
    /// share one time.
    seq: u64,
    /// The last words seen on screen (the widget's question or the permission line), and when they first showed.
    words: Option<(String, u64)>,
    /// What the tab's tooltip was last told ([`AgentHub::asked_words`]): any other words, or none, are a change to draw.
    asked: Option<String>,
    /// The words a read of the screen gave a plugin before the watch looked (`AgentHub::read_now`), and when: the next
    /// sync takes them as the words seen, so another question after them gets its own id.
    given: std::cell::RefCell<Option<(String, u64)>>,
    /// The `seq` the `question-unread` lines were written for, and the reasons they gave: one line a reason, at most
    /// [`UNREAD_LINES`] a question, however often a plugin asks.
    unread_logged: std::cell::RefCell<(u64, Vec<String>)>,
}

/// What a read of a tab's screen found now (`AgentHub::read_now`): the widget's question or review, and the permission
/// prompt's line.
struct FreshRead {
    question: Option<ShownQuestion>,
    permission: Option<String>,
}

/// How long after a key an agent's end is still that key's: the poll's slowest look (20 s) and a slow exit.
const END_KEY_MS: u64 = 30_000;
/// An agent's report that comes this soon after a key may be from before it.
const LATE_REPORT_MS: u64 = 2_000;

/// What the hub counted in one tab for the automatic messages: each count only goes up, so a change since an earlier
/// read shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TabCounts {
    /// Every key, paste or line typed in the tab, Flare's own included.
    typed: u64,
    /// Of `typed`: what gave Remote Control back after an account switch.
    own: u64,
    /// The prompts the agent's hooks reported (a working signal that names the session).
    prompt_hooks: u64,
    /// The answers of the process poll.
    looks: u64,
    /// The last of them says Claude runs there.
    look_claude: bool,
}

pub struct AgentHub {
    deps: HubDeps,
    ind: Indicator,
    arms: ArmMap,
    watches: HashMap<String, QuestionWatch>,
    /// The same for the tabs that run agy or Codex, with the agent whose form the watch reads (rules 1823, 1980). A map
    /// of its own: its words are posted to Sonara and go nowhere else, while everything that reads `watches`
    /// (notifications, the plugins' question bridge, remote status) is about a question of Claude's.
    form_watches: HashMap<String, (DetectedAgent, QuestionWatch)>,
    /// Tabs the hub has heard of and not yet been told closed.
    tabs: HashSet<String>,
    /// The same tabs in the order the hub first heard of them (the dictation picker's order).
    order: Vec<String>,
    /// Each tab's folder, from its spawn and its prompt (OSC 7), for the dictation list.
    folders: HashMap<String, String>,
    /// Each tab's Claude session (a lower-case UUID): named by the turn's own hooks, or by the
    /// resume id of a restored tab; gone with the agent (N25).
    sessions: HashMap<String, String>,
    /// Each tab's last Claude session, kept after the agent leaves (rule 1381: "Start Claude" resumes it). Gone with
    /// the tab.
    last_sessions: HashMap<String, String>,
    /// Each tab's last Remote Control report from its turn hooks (rule 1521): the session it came with, on or off, and
    /// its number (every report gets the next one, so a newer report is told from an older without a clock).
    bridge: HashMap<String, (Option<String>, bool, u64)>,
    bridge_seq: u64,
    /// Tabs whose shell reported its prompt (OSC 9;9 or OSC 7) after the last key typed there (rule 1381).
    prompt_fresh: HashSet<String>,
    /// The tabs in which something was typed or pasted since their shell started (rule 1608).
    typed_since_start: HashSet<String>,
    /// Each tab's last typed line, Ctrl+C or Ctrl+D: the handle's count of them, and when, until the agent
    /// works after it (then it did not end the agent).
    end_keys: HashMap<String, (u64, Option<u64>)>,
    /// How many prompt reports each tab's shell has made (rule 1381: an end is done at the next one).
    prompts_seen: HashMap<String, u64>,
    /// Each tab's agent folder: the folder its Claude session works in, as its hooks last named it (`panel.state`
    /// with `cwd`, changes after review 2026-11-11). A relative file link is read from it. Gone with the agent.
    agent_folders: HashMap<String, String>,
    /// Each tab's agent start folder: the first folder its session's hooks named since the agent came or the session
    /// changed (rule 1248). A relative link the agent folder lacks is tried there next. Gone with the agent.
    agent_start_folders: HashMap<String, String>,
    /// Tabs the process poll has answered for at least once (the e2e probe `agent.state` says so).
    polled: HashSet<String>,
    /// Tabs whose agent decor must go, and why, in the order it happened; the window takes them
    /// ([`AgentHub::take_decor_gone`]). A closed tab is not here: the window clears it on close.
    decor_gone: Vec<(String, DecorGone)>,
    /// Remote tabs (remote sessions PR 3): their processes are the host's, so the poll is blind to them, and their
    /// screen is not read for a question (the host's question text crosses the link as words in PR 4).
    remote: HashSet<String>,
    /// The state word a remote tab's host said last, as applied (remote sessions PR 4): only a new word moves a mark.
    remote_said: HashMap<String, String>,
    /// Remote tabs whose host said its last word once more while the question mark here is out of step with it: said
    /// again, it is applied (rule 1814). A tab back in step is taken out.
    remote_repeat: HashSet<String>,
    /// The words of a remote tab's question, as its host read them off its screen (rule 294).
    remote_question: HashMap<String, String>,
    /// The question a remote tab waits on as its host reports it, cleaned (`pending_question::from_host`, rule 2111).
    /// None from an older host. Gone when the host reports none, falls silent or the tab closes.
    remote_asks: HashMap<String, serde_json::Value>,
    /// The line of the permission prompt a remote tab's host shows. For the tooltip only: never a question's words.
    remote_permission: HashMap<String, String>,
    /// The agent a remote tab's host names in its status, idle or not (rule 1305: the opener asks before a Close while
    /// one is there). Gone with the tab.
    remote_kind: HashMap<String, DetectedAgent>,
    /// Hidden sessions this machine runs for another machine (rule 1302): tracked as any tab (`remote.status` reads
    /// their marks and question), but they never ring, count or take dictation here (rule 1304).
    hidden: HashSet<String>,
    /// The tabs shown as a chat: their marks are the chat's to move. Nothing the shell behind one says, and no look at
    /// its processes, touches them.
    chats: HashSet<String>,
    /// What the chats that ask are asking, as they said it.
    chat_asks: HashMap<String, ChatAsk>,
    /// Each tab's question state while it lasts (question bridge, phase 1): when it began, and a count of the
    /// questions shown in it, for the pending question's id. Gone when the question goes. Kept in step after every
    /// indicator event, not once a batch, so a question, work and a question in one batch are two questions.
    question_recs: HashMap<String, QuestionRec>,
    /// Tabs whose question state had no record when a plugin read it, and a `question-unread` line said so (rule 1776):
    /// one line a question state. Cleared when the state ends.
    unread_no_record: std::cell::RefCell<HashSet<String>>,
    /// How many questions the hub has seen begin or change, over all tabs (`QuestionRec::seq`).
    question_count: u64,
    /// What each tab's agent hooks last said it is about to ask, and when (question bridge, phase 2,
    /// `convo.question`). Paired with one appearance of the question only (`pending_question::HOOK_PAIR_MS`).
    /// The flag is "mixed": a different report came while one was held, so none of it is given.
    hook_questions: HashMap<String, (u64, crate::pending_question::HookQuestion, bool)>,
    /// Each tab's count of turn edges its hooks said (UserPromptSubmit, Stop, StopFailure): the panels' glow resets on
    /// each one (Max, 2026-12-09), even when the stop and the next prompt land in one batch.
    turn_counts: HashMap<String, u64>,
    /// What was counted in each tab for the automatic messages.
    counts: HashMap<String, TabCounts>,
    /// Each tab's state word for the session list ([`AgentHub::list_word`]) and the wall time it last changed (issue
    /// #61). From the moment the hub first hears of the tab; gone with it.
    states: HashMap<String, (&'static str, u64)>,
    diag: AgentDiag,
    poll: Option<Box<dyn PollCtl>>,
    tx: Sender<PollMsg>,
    rx: Receiver<PollMsg>,
    changed: bool,
}

impl AgentHub {
    pub fn new(deps: HubDeps) -> Self {
        let (tx, rx) = mpsc::channel();
        let diag = AgentDiag::new(Arc::clone(&deps.diag));
        Self {
            deps,
            ind: Indicator::new(),
            arms: ArmMap::default(),
            watches: HashMap::new(),
            form_watches: HashMap::new(),
            tabs: HashSet::new(),
            order: Vec::new(),
            folders: HashMap::new(),
            sessions: HashMap::new(),
            last_sessions: HashMap::new(),
            bridge: HashMap::new(),
            bridge_seq: 0,
            prompt_fresh: HashSet::new(),
            typed_since_start: HashSet::new(),
            end_keys: HashMap::new(),
            prompts_seen: HashMap::new(),
            agent_folders: HashMap::new(),
            agent_start_folders: HashMap::new(),
            polled: HashSet::new(),
            decor_gone: Vec::new(),
            remote: HashSet::new(),
            remote_said: HashMap::new(),
            remote_repeat: HashSet::new(),
            remote_question: HashMap::new(),
            remote_asks: HashMap::new(),
            remote_permission: HashMap::new(),
            remote_kind: HashMap::new(),
            hidden: HashSet::new(),
            chats: HashSet::new(),
            chat_asks: HashMap::new(),
            question_recs: HashMap::new(),
            unread_no_record: std::cell::RefCell::new(HashSet::new()),
            question_count: 0,
            hook_questions: HashMap::new(),
            turn_counts: HashMap::new(),
            counts: HashMap::new(),
            states: HashMap::new(),
            diag,
            poll: None,
            tx,
            rx,
            changed: false,
        }
    }

    fn now(&self) -> u64 {
        (self.deps.now)()
    }

    /// Starts the poll worker. Its answers are queued and the window is woken; `drain_poll`
    /// applies them on the UI thread.
    pub fn start_poll(&mut self, src: PollSource) {
        let tx = self.tx.clone();
        let wake = Arc::clone(&self.deps.wake);
        let diag = Arc::clone(&self.deps.diag);
        let worker = PollWorker::start(
            Duration::from_millis(AGENT_POLL_MIN),
            move |_handle: PollHandle| {
                let send: AgentSend = Box::new(move |id, present, kind| {
                    let _ = tx.send(PollMsg {
                        id: id.to_string(),
                        present,
                        kind,
                    });
                    wake();
                });
                let deps = match src {
                    PollSource::Real(mgr) => real_poll_deps(mgr, diag),
                    PollSource::Fake(make) => make(),
                };
                (send, deps)
            },
        );
        self.poll = Some(Box::new(worker));
    }

    /// Replaces the poll with a recorder.
    #[cfg(test)]
    fn set_poll_ctl(&mut self, ctl: Box<dyn PollCtl>) {
        self.poll = Some(ctl);
    }

    /// A poll answer as the worker would queue it (the tests and the headless scenes).
    pub(crate) fn queue_poll_answer(&self, id: &str, present: bool, kind: Option<DetectedAgent>) {
        let _ = self.tx.send(PollMsg {
            id: id.to_string(),
            present,
            kind,
        });
    }

    /// Window flow tests record what Sonara would be sent and what the diagnostics would write.
    #[cfg(test)]
    pub(crate) fn set_sinks(
        &mut self,
        post_question: Arc<dyn Fn(String, ShownQuestion) + Send + Sync>,
        diag: Arc<dyn DiagSink>,
    ) {
        self.deps.post_question = post_question;
        self.deps.diag = Arc::clone(&diag);
        self.diag = AgentDiag::new(diag);
    }

    fn arm_of(&self, tab: &str) -> AgentArm {
        self.arms.get(tab).unwrap_or_else(|| arm_at_start(None))
    }

    fn apply_arm(&mut self, tab: &str, step: ArmStep) {
        self.arms.insert(tab.to_string(), step.arm);
        if step.gone {
            // The window saves the session with the tab (rule 1286): losing it is a change to save.
            if self.sessions.remove(tab).is_some() {
                self.changed = true;
            }
            self.bridge.remove(tab);
            self.agent_folders.remove(tab);
            self.agent_start_folders.remove(tab);
            (self.deps.reports_off)(tab);
            self.decor_gone
                .push((tab.to_string(), DecorGone::AgentLeft));
        }
        if step.recheck
            && let Some(p) = &self.poll
        {
            p.again(tab);
        }
    }

    /// True for a tab whose shell hides its processes from the poll (a WSL distro, a remote tab).
    fn poll_blind(&self, tab: &str) -> bool {
        self.remote.contains(tab)
            || (self.deps.handle)(tab)
                .and_then(|h| h.shell_id())
                .is_some_and(|s| s.to_ascii_lowercase().starts_with("wsl"))
    }

    fn run_effects(&self, effects: Vec<Effect>) {
        for e in effects {
            match e {
                Effect::AskLook { tab } => {
                    if let Some(p) = &self.poll {
                        // The poll sends only answers that changed: a tab it already reported "no agent"
                        // would never hear it was wrong without being asked about by name.
                        // A WSL tab is the exception: the poll cannot see an agent inside it (arm.rs keeps a
                        // titled agent there for the same reason), so its "no" must not undo a real claim.
                        if !self.poll_blind(&tab) {
                            p.again(&tab);
                        }
                        p.look_now();
                    }
                }
            }
        }
    }

    fn ind_handle(&mut self, now: u64, ev: Event) {
        let tab = match &ev {
            Event::Title { tab, .. }
            | Event::Signal { tab, .. }
            | Event::Status { tab, .. }
            | Event::Output { tab }
            | Event::Key { tab, .. }
            | Event::Poll { tab, .. }
            | Event::Prompt { tab } => tab.clone(),
        };
        let screen = HandleScreen {
            handle: &*self.deps.handle,
            blind: &self.remote,
            said: &self.remote_said,
            chats: &self.chats,
        };
        let effects = self.ind.handle(now, ev, &screen);
        self.run_effects(effects);
        // The question state may begin or end at any event of a batch: kept in step here, not only at `settle`.
        self.sync_questions(now);
        // So may the listed state: a turn that ends and a new one in one batch is a new time.
        self.stamp_state(&tab);
    }

    /// The tab's state in the session list (issue #61): the mark's word in [`tab_state`]'s order with `done` given as
    /// `finished`, `idle` for an agent with no mark, `none` with no agent.
    fn list_word(&self, tab: &str) -> &'static str {
        match tab_state(&self.ind, tab) {
            Some("done") => "finished",
            Some(word) => word,
            None if self.agent_here(tab) => "idle",
            None => "none",
        }
    }

    /// Keeps the tab's listed state: another word takes the wall time of now, the same word keeps its time.
    fn stamp_state(&mut self, tab: &str) {
        let word = self.list_word(tab);
        if self.states.get(tab).is_none_or(|(held, _)| *held != word) {
            let at = (self.deps.wall)();
            self.states.insert(tab.to_string(), (word, at));
        }
    }

    /// The tab's state word (`question`, `failed`, `working`, `finished`, `idle` or `none`) and when it last changed, in
    /// milliseconds since the Unix epoch. None for a tab the hub does not know.
    pub fn listed_state(&self, tab: &str) -> Option<(&'static str, u64)> {
        self.states.get(tab).copied()
    }

    /// Keeps the pending questions' records in step with the question marks: a question that began now gets its start
    /// time, and a hook report older than [`crate::pending_question::HOOK_PAIR_MS`] is dropped then; a question that
    /// went takes its record and its report with it; a report no question followed in time expires. While a question
    /// shows, its words on screen changing to other words (not just wrapping at another place) is the next question: a
    /// new id, and a permission report that came before the old words showed belonged to the old prompt and goes.
    fn sync_questions(&mut self, now: u64) {
        use crate::pending_question::HOOK_PAIR_MS;
        let asking = self.ind.question_ids().clone();
        let gone: Vec<String> = self
            .question_recs
            .keys()
            .filter(|t| !asking.contains(*t))
            .cloned()
            .collect();
        for t in gone {
            self.question_recs.remove(&t);
            self.hook_questions.remove(&t);
        }
        self.unread_no_record
            .get_mut()
            .retain(|t| asking.contains(t));
        for t in &asking {
            if !self.question_recs.contains_key(t) {
                self.question_count += 1;
                self.question_recs.insert(
                    t.clone(),
                    QuestionRec {
                        since: now,
                        seq: self.question_count,
                        words: None,
                        asked: None,
                        given: std::cell::RefCell::default(),
                        unread_logged: std::cell::RefCell::default(),
                    },
                );
                if self
                    .hook_questions
                    .get(t)
                    .is_some_and(|(at, _, _)| now.saturating_sub(*at) > HOOK_PAIR_MS)
                {
                    self.hook_questions.remove(t);
                }
                // What the watch read before the state began may be the last question's: a fresh look is asked for, and
                // until it comes the screen gives nothing (`shown`). A local tab with no watch yet gets one here, so its
                // question is read even if no more output comes (rule 1776).
                if !self.remote.contains(t) && !self.chats.contains(t) {
                    self.watches
                        .entry(t.clone())
                        .or_insert_with(|| QuestionWatch::new(QUESTION_SETTLE_MS))
                        .on_output(now);
                }
            }
            // The tooltip shows the words: other ones, or none, are a change to draw; the same ones wrapped elsewhere are not.
            let asked = self.asked_words(t);
            if let Some(rec) = self.question_recs.get_mut(t) {
                let same = match (&rec.asked, &asked) {
                    (Some(a), Some(b)) => same_but_blanks(a, b),
                    (a, b) => a.is_none() && b.is_none(),
                };
                if !same {
                    rec.asked = asked;
                    self.changed = true;
                }
            }
            let Some(words) = self.shown_words(t) else {
                continue;
            };
            let Some(rec) = self.question_recs.get_mut(t) else {
                continue;
            };
            if let Some(given) = rec.given.take()
                && rec.words.is_none()
            {
                rec.words = Some(given);
            }
            match &rec.words {
                Some((held, _)) if same_but_blanks(held, &words) => {}
                Some((_, seen_at)) => {
                    let seen_at = *seen_at;
                    self.question_count += 1;
                    rec.seq = self.question_count;
                    rec.words = Some((words, now));
                    // A choice report covers all its questions (their words guard their options), so it stays.
                    if self.hook_questions.get(t).is_some_and(|(at, q, _)| {
                        *at <= seen_at
                            && matches!(q, crate::pending_question::HookQuestion::Permission { .. })
                    }) {
                        self.hook_questions.remove(t);
                    }
                }
                None => rec.words = Some((words, now)),
            }
        }
        let mut repeat = std::mem::take(&mut self.remote_repeat);
        repeat.retain(|t| self.remote_out_of_step(t));
        self.remote_repeat = repeat;
        let recs = &self.question_recs;
        self.hook_questions.retain(|t, (at, _, _)| {
            recs.contains_key(t) || now.saturating_sub(*at) <= HOOK_PAIR_MS
        });
    }

    /// What the screen shows of `tab`'s question (question bridge, phase 1). A local tab's screen counts only from a look
    /// taken since its question state began: an older one may show the last question.
    fn shown(&self, tab: &str) -> crate::pending_question::Screen<'_> {
        use crate::pending_question::Screen as Shown;
        // A remote tab's screen is the host's: only the words of its question widget come (rule 294).
        if self.remote.contains(tab) {
            return self
                .remote_question
                .get(tab)
                .map_or(Shown::Unknown, |t| Shown::Choice(t));
        }
        // So is a chat's: the screen is a shell's.
        if self.chats.contains(tab) {
            return match self.chat_asks.get(tab).map(|a| &a.words) {
                Some(ChatWords::Choice(t)) if !t.is_empty() => Shown::Choice(t),
                Some(ChatWords::Permission(l)) if !l.is_empty() => Shown::Permission(l),
                _ => Shown::Unknown,
            };
        }
        let since = self.question_recs.get(tab).map_or(0, |r| r.since);
        let watch = self
            .watches
            .get(tab)
            .filter(|w| w.looked_at().is_some_and(|at| at >= since));
        match watch.and_then(QuestionWatch::current) {
            Some(ShownQuestion::Text(t) | ShownQuestion::Numbered { text: t, .. }) => {
                Shown::Choice(t)
            }
            Some(ShownQuestion::Review) => Shown::Review,
            None => watch
                .and_then(QuestionWatch::permission)
                .map_or(Shown::Unknown, Shown::Permission),
        }
    }

    /// The words that tell one question on screen from the next: the widget's question or the permission prompt's line,
    /// None for the review and when the screen gave nothing (neither of those is another question).
    fn shown_words(&self, tab: &str) -> Option<String> {
        Self::words_of(self.shown(tab))
    }

    fn words_of(screen: crate::pending_question::Screen<'_>) -> Option<String> {
        use crate::pending_question::Screen as Shown;
        match screen {
            Shown::Choice(t) => Some(format!("c:{t}")),
            Shown::Permission(l) => Some(format!("p:{l}")),
            Shown::Review | Shown::Unknown => None,
        }
    }

    /// A state hook other than `question` came for `tab`: a permission report held for it belonged to a prompt that never
    /// showed or is over (answered, or decided by another hook), and goes, whether or not the tab still reads as asking
    /// (the indicator keeps the question while the old prompt is still on screen, and the next prompt may already be
    /// painted with the same line). If the tab still asks with no widget words on screen, what shows next is another
    /// question: a new id. A choice report stays: its `PreToolUse` hook runs beside a `working` one, so either may come
    /// first, and the words on screen guard its options anyway. The cost is safe: a parallel subagent's hook during a
    /// live prompt loses that prompt's preview and renews its id.
    fn on_state_hook_not_question(&mut self, tab: &str) {
        use crate::pending_question::{HookQuestion, Screen as Shown};
        if matches!(
            self.hook_questions.get(tab),
            Some((_, HookQuestion::Permission { .. }, _))
        ) {
            self.hook_questions.remove(tab);
        }
        if !self.ind.question_ids().contains(tab)
            || matches!(self.shown(tab), Shown::Choice(_) | Shown::Review)
        {
            return;
        }
        if let Some(rec) = self.question_recs.get_mut(tab) {
            self.question_count += 1;
            rec.seq = self.question_count;
            rec.words = None;
            rec.given.take();
        }
    }

    /// The agent's own hooks said what it is about to ask in `tab` (question bridge, phase 2, `convo.question`).
    pub fn on_hook_question(&mut self, tab: &str, q: crate::pending_question::HookQuestion) {
        use crate::pending_question::HOOK_PAIR_MS;
        // A chat asks on its own page: the question comes to it from the agent itself.
        if !self.tabs.contains(tab) || self.chats.contains(tab) {
            return;
        }
        let now = self.now();
        // A report held past the pair window with no question begun is no longer anyone's: it neither mixes with this
        // one nor stays.
        let asking = self.question_recs.contains_key(tab);
        if !asking
            && self
                .hook_questions
                .get(tab)
                .is_some_and(|(at, _, _)| now.saturating_sub(*at) > HOOK_PAIR_MS)
        {
            self.hook_questions.remove(tab);
        }
        // A different report while one is still held (two prompts queued, say from parallel tool calls) cannot be told
        // apart from the one on screen: the pair is marked mixed and none of it is given until the question goes. A
        // mixed pair keeps its first time, so a run of reports does not hold it open past the window.
        match self.hook_questions.get_mut(tab) {
            Some((_, held, mixed)) if *held != q => *mixed = true,
            Some((_, _, true)) => {}
            Some(slot) => *slot = (now, q, false),
            None => {
                self.hook_questions.insert(tab.to_string(), (now, q, false));
            }
        }
    }

    /// The question `tab` waits on, as a plugin with `tabs` and `sessions` reads it in `tabs.list` (question bridge,
    /// phases 1 and 2): None unless the tab is in the question state. When the watch has no look since the state began
    /// that gave words, the screen is read now with the same reader (rule 1776): a read is never answered from less
    /// than a verified screen read, so nothing is given that the screen does not show.
    pub fn pending_question(&self, tab: &str) -> Option<serde_json::Value> {
        use crate::pending_question::{Screen as Shown, pending_json};
        if !self.ind.question_ids().contains(tab) {
            return None;
        }
        if let Some(q) = self.remote_asks.get(tab) {
            return Some(q.clone());
        }
        let rec = self.question_recs.get(tab);
        let (since, seq) = rec.map_or((0, 0), |r| (r.since, r.seq));
        let hook = self
            .hook_questions
            .get(tab)
            .filter(|(_, _, mixed)| !mixed)
            .map(|(_, q, _)| q);
        let shown = self.shown(tab);
        let fresh = if shown == Shown::Unknown {
            self.read_now(tab, rec)
        } else {
            None
        };
        let screen = match &fresh {
            Some(FreshRead {
                question: Some(ShownQuestion::Text(t) | ShownQuestion::Numbered { text: t, .. }),
                ..
            }) => Shown::Choice(t),
            Some(FreshRead {
                question: Some(ShownQuestion::Review),
                ..
            }) => Shown::Review,
            Some(FreshRead {
                question: None,
                permission: Some(l),
            }) => Shown::Permission(l),
            _ => shown,
        };
        if screen == Shown::Unknown {
            self.log_unread(tab, fresh.is_some());
        } else if fresh.is_some()
            && let Some(rec) = rec
            && let Some(words) = Self::words_of(screen)
        {
            *rec.given.borrow_mut() = Some((words, self.now()));
        }
        Some(pending_json(tab, since, seq, screen, hook))
    }

    /// The question on `tab`'s screen now, read with the watch's own reader, for a read the watch cannot answer yet (no
    /// watch, no look since the question state began, or a look that is overdue): only a local Claude tab, and only
    /// [`QUESTION_SETTLE_MS`] into the state, as the watch's first look would be (an earlier read may show the last
    /// question). The first read of a question also waits while a look waits for output to settle, since the page may be
    /// half drawn; once its words were seen the screen of the moment is read, so a tab that keeps redrawing can be
    /// answered. None when it may not be read.
    fn read_now(&self, tab: &str, rec: Option<&QuestionRec>) -> Option<FreshRead> {
        let rec = rec?;
        let settling = || {
            rec.words.is_none()
                && rec.given.borrow().is_none()
                && self
                    .watches
                    .get(tab)
                    .and_then(QuestionWatch::next_due)
                    .is_some_and(|due| due > self.now())
        };
        if self.remote.contains(tab)
            || self.chats.contains(tab)
            || !self.is_claude(tab)
            || self.now().saturating_sub(rec.since) < QUESTION_SETTLE_MS
            || settling()
        {
            return None;
        }
        let rows = (self.deps.handle)(tab)?.question_rows();
        Some(FreshRead {
            question: flare_agent::question_widget::extract_question(&rows),
            permission: flare_agent::question::permission_line(&rows),
        })
    }

    /// A plugin read `tab`'s question and the screen gave nothing (`unknown`): a `question-unread` line (one a question
    /// and reason, at most [`UNREAD_LINES`], so a form not yet painted does not hide a later miss) says why (no record of the state, no look since the state began, a look pending, or what the reader found), with
    /// row shapes only (`question_widget::unread_shape`), never words. Only a settled read counts (a look since the
    /// state began and none pending), a stale one ([`UNREAD_STALE_MS`] into the state), one the screen was read for
    /// now (`fresh`), or a state with no record: a read before the form is painted or looked at is no miss.
    /// 2026-12-17: a live form read as `unknown` and no sandbox run could repeat it; this line is how the next one is
    /// explained. Rule 1776: the line reaches `diag.jsonl` (the sink lets its kind through).
    fn log_unread(&self, tab: &str, fresh: bool) {
        if self.remote.contains(tab) {
            return;
        }
        let rec = self.question_recs.get(tab);
        let now = self.now();
        let watch = self.watches.get(tab);
        let looked = watch.and_then(QuestionWatch::looked_at);
        let since = rec.map_or(0, |r| r.since);
        let looked_since = rec.is_some() && looked.is_some_and(|at| at >= since);
        let due = watch.is_some_and(|w| w.next_due().is_some());
        let since_ms = rec.map_or(0, |r| now.saturating_sub(r.since));
        match rec {
            Some(r) => {
                let mut logged = r.unread_logged.borrow_mut();
                if logged.0 != r.seq {
                    *logged = (r.seq, Vec::new());
                }
                if logged.1.len() >= UNREAD_LINES
                    || (!(looked_since && !due) && !fresh && since_ms < UNREAD_STALE_MS)
                {
                    return;
                }
            }
            None => {
                if !self.unread_no_record.borrow_mut().insert(tab.to_string()) {
                    return;
                }
            }
        }
        let handle = (self.deps.handle)(tab);
        let rows = handle
            .as_ref()
            .map(|h| h.question_rows())
            .unwrap_or_default();
        let (why, under) = flare_agent::question_widget::unread_shape(&rows);
        if let Some(r) = rec {
            let mut logged = r.unread_logged.borrow_mut();
            if logged.1.contains(&why) {
                return;
            }
            logged.1.push(why.clone());
        }
        let mut fields = vec![
            ("id", DiagValue::Str(tab.to_string())),
            ("record", DiagValue::Bool(rec.is_some())),
            ("seq", DiagValue::Num(rec.map_or(0, |r| r.seq))),
            ("claude", DiagValue::Bool(self.is_claude(tab))),
            ("watch", DiagValue::Bool(watch.is_some())),
            ("lookedSinceStart", DiagValue::Bool(looked_since)),
            ("lookDue", DiagValue::Bool(due)),
            ("readNow", DiagValue::Bool(fresh)),
            ("handle", DiagValue::Bool(handle.is_some())),
            (
                "altScreen",
                DiagValue::Bool(handle.is_some_and(|h| h.mode().alt_screen)),
            ),
            ("sinceMs", DiagValue::Num(since_ms)),
            ("why", DiagValue::Str(why)),
            ("under", DiagValue::List(under)),
        ];
        if let Some(at) = looked {
            fields.push(("lookMs", DiagValue::Num(now.saturating_sub(at))));
        }
        self.deps
            .diag
            .record("question-unread", &fields, epoch_ms());
    }

    /// Diagnostics for what the indicator just logged, and the mark moves.
    fn settle(&mut self, now: u64) {
        self.sync_questions(now);
        for item in self.ind.drain_log() {
            match item {
                flare_agent::indicator::LogItem::Hook { tab, state, kind } => {
                    self.diag.log_hook(&tab, &state, kind.as_deref(), now);
                }
                flare_agent::indicator::LogItem::Title { tab, state, agent } => {
                    self.diag.log_title(&tab, &state, agent.as_deref(), now);
                }
                flare_agent::indicator::LogItem::Why { tab, why } => {
                    self.diag.note_why(&tab, &why, now);
                }
            }
        }
        if self.ind.take_changed() {
            let sets = MarkSets {
                working: self.ind.working_ids(),
                question: self.ind.question_ids(),
                failed: self.ind.failed_ids(),
                done: self.ind.done_ids(),
            };
            let ind = &self.ind;
            self.diag
                .log_marks(&sets, &|id| ind.agent_kind(id).map(kind_word), now);
            // A look, a deadline and a host's status move marks with no event of the tab.
            for tab in self.order.clone() {
                self.stamp_state(&tab);
            }
            self.changed = true;
        }
    }

    /// The text of the question the tab's agent shows on screen, when the widget is up and the screen was read.
    pub fn question_text(&self, tab: &str) -> Option<String> {
        // A remote tab's screen is the host's: its question's words are the ones the host read (rule 294).
        if self.remote.contains(tab) {
            return self.remote_question.get(tab).cloned();
        }
        if self.chats.contains(tab) {
            return match self.shown(tab) {
                crate::pending_question::Screen::Choice(t) => Some(t.to_string()),
                _ => None,
            };
        }
        match self.watches.get(tab)?.current()? {
            ShownQuestion::Text(t) | ShownQuestion::Numbered { text: t, .. } => Some(t.clone()),
            ShownQuestion::Review => None,
        }
    }

    /// The "Do you want to ...?" line of the permission prompt `tab` shows now, as the last look at its screen read it; a
    /// remote tab's is its host's.
    pub fn permission_text(&self, tab: &str) -> Option<String> {
        if self.remote.contains(tab) {
            return self.remote_permission.get(tab).cloned();
        }
        match self.shown(tab) {
            crate::pending_question::Screen::Permission(l) => Some(l.to_string()),
            _ => None,
        }
    }

    /// The words of what `tab` asks, for its tooltip: its question's, else its permission prompt's line. None when the
    /// screen gave none. The same for a local and a remote tab.
    pub fn asked_words(&self, tab: &str) -> Option<String> {
        match self.shown(tab) {
            crate::pending_question::Screen::Choice(t) => Some(t.to_string()),
            _ => self.permission_text(tab),
        }
    }

    /// A question box is up in the tab: the agent's hooks say so, or the screen's watch has read one.
    pub fn question_up(&self, tab: &str) -> bool {
        self.ind.question_ids().contains(tab)
            || self.watches.get(tab).is_some_and(|w| w.current().is_some())
    }

    /// The tabs whose agent has an open question now (the mark), in the order the hub heard of them.
    /// A hidden session is never one (rule 1304): its question rings on its opener only.
    pub fn question_tabs(&self) -> Vec<String> {
        self.order
            .iter()
            .filter(|t| !self.hidden.contains(*t))
            .filter(|t| self.ind.question_ids().contains(*t) && self.ind.agent_ids().contains(*t))
            .cloned()
            .collect()
    }

    /// The tabs whose agent has stopped out of sight, by their Finished or Failed mark, in the same order. Claude's
    /// failure at its usage limit is one of its own (the same word as rule 1733). A tab that asks or works, work left in
    /// the background too, has not stopped, and a hidden session's end is its opener's to tell (rule 1304).
    pub fn ended_tabs(&self) -> Vec<(String, EndKind)> {
        self.order
            .iter()
            .filter(|t| !self.hidden.contains(*t) && self.ind.agent_ids().contains(*t))
            .filter_map(|t| {
                let kind = match tab_state(&self.ind, t)? {
                    "done" => EndKind::Finished,
                    "failed" if self.ind.failed_kind(t) == Some("rate_limit") => EndKind::Limit,
                    "failed" => EndKind::Failed,
                    _ => return None,
                };
                Some((t.clone(), kind))
            })
            .collect()
    }

    /// The whole drained batch, in order.
    pub fn on_host_events(&mut self, evs: &[HostEvent]) {
        let now = self.now();
        // A flood of Output for one tab costs one pass: an Output straight after an Output of the
        // same tab (nothing between) adds nothing.
        let mut after_output: HashSet<&str> = HashSet::new();
        for ev in evs {
            if let HostEvent::Output { id } = ev {
                if !after_output.insert(id.as_str()) {
                    continue;
                }
            } else if let Some(id) = event_tab(ev) {
                after_output.remove(id);
            }
            if let Some(id) = event_tab(ev) {
                self.note_tab(id);
                if self.chats.contains(id) {
                    self.on_shell_behind_chat(id, ev);
                    continue;
                }
            }
            match ev {
                HostEvent::Title { id, text } => {
                    self.ind_handle(
                        now,
                        Event::Title {
                            tab: id.clone(),
                            text: text.clone(),
                        },
                    );
                    let step = arm_on_title(&self.arm_of(id), text);
                    self.apply_arm(id, step);
                }
                HostEvent::Osc777 { id, data } => {
                    if let Some(on) = parse_bridge(data) {
                        self.bridge_seq += 1;
                        let session = parse_agent_signal(data).and_then(|s| s.session);
                        self.bridge
                            .insert(id.clone(), (session, on, self.bridge_seq));
                    }
                    if let Some(signal) = parse_agent_signal(data) {
                        // A turn's edge: its prompt (the only working signal that names the session) or its end. The
                        // marks may not move (a stop and a queued prompt in one batch), so it is a change of its own.
                        let edge = match signal.state {
                            HookState::Working => signal.session.is_some(),
                            HookState::Done | HookState::Failed => true,
                            HookState::Question => false,
                        };
                        if edge {
                            *self.turn_counts.entry(id.clone()).or_default() += 1;
                            self.changed = true;
                        }
                        if signal.state == HookState::Working && signal.session.is_some() {
                            self.counts.entry(id.clone()).or_default().prompt_hooks += 1;
                        }
                        if let Some(session) = &signal.session {
                            self.last_sessions.insert(id.clone(), session.clone());
                            let old = self.sessions.insert(id.clone(), session.clone());
                            // A session named (or another one) is a change of its own: the window saves it with
                            // the tab (rule 1286). The marks often do not move with it (the title showed the work
                            // before the turn's hook named the session), so they cannot stand for it.
                            if old.as_deref() != Some(session.as_str()) {
                                self.changed = true;
                            }
                            // Another session in the same tab: what the old one put on the tab goes.
                            if old.is_some_and(|o| o != *session) {
                                self.agent_start_folders.remove(id);
                                self.decor_gone
                                    .push((id.clone(), DecorGone::SessionChanged));
                            }
                        }
                        // The agent went on after the key, so the key did not end it. A report may still be on its way
                        // when the key ends the agent: only a new turn counts at once.
                        let new_turn =
                            signal.state == HookState::Working && signal.session.is_some();
                        if let Some(k) = self.end_keys.get_mut(id)
                            && k.1.is_some_and(|at| {
                                new_turn || now.saturating_sub(at) >= LATE_REPORT_MS
                            })
                        {
                            k.1 = None;
                        }
                        let not_asked = signal.state != flare_agent::signal::HookState::Question;
                        self.ind_handle(
                            now,
                            Event::Signal {
                                tab: id.clone(),
                                signal,
                            },
                        );
                        if not_asked {
                            self.on_state_hook_not_question(id);
                        }
                    }
                }
                HostEvent::Osc7501 { id, data } => {
                    if let Some(status) = parse_program_status(data) {
                        self.ind_handle(
                            now,
                            Event::Status {
                                tab: id.clone(),
                                status,
                            },
                        );
                    }
                }
                HostEvent::Cwd { id, path } => {
                    self.folders.insert(id.clone(), path.clone());
                    self.prompt_fresh.insert(id.clone());
                    *self.prompts_seen.entry(id.clone()).or_default() += 1;
                    self.ind.activity.mark_prompt(id, now);
                    self.ind_handle(now, Event::Prompt { tab: id.clone() });
                    let step = arm_on_prompt(&self.arm_of(id));
                    self.apply_arm(id, step);
                }
                HostEvent::Output { id } => {
                    self.ind_handle(now, Event::Output { tab: id.clone() });
                    // A remote tab's screen is the host's: its question is not read here (PR 4 sends its words).
                    if !self.remote.contains(id) {
                        self.watches
                            .entry(id.clone())
                            .or_insert_with(|| QuestionWatch::new(QUESTION_SETTLE_MS))
                            .on_output(now);
                        if let Some((kind, read)) = self.form_reader(id) {
                            let new =
                                || (kind, QuestionWatch::with_reader(QUESTION_SETTLE_MS, read));
                            let w = self.form_watches.entry(id.clone()).or_insert_with(new);
                            if w.0 != kind {
                                *w = new();
                            }
                            w.1.on_output(now);
                        } else {
                            self.form_watches.remove(id);
                        }
                    }
                }
                HostEvent::Typed { id } => {
                    self.prompt_fresh.remove(id);
                    self.typed_since_start.insert(id.clone());
                    let ends = (self.deps.handle)(id).map_or(0, |h| h.end_keys());
                    let last = self.end_keys.entry(id.clone()).or_default();
                    if last.0 != ends {
                        *last = (ends, Some(now));
                    }
                    self.counts.entry(id.clone()).or_default().typed += 1;
                    self.ind.activity.mark_touched(id, now);
                }
                HostEvent::AnswerKey { id, key } => {
                    self.ind_handle(
                        now,
                        Event::Key {
                            tab: id.clone(),
                            key: key.clone(),
                        },
                    );
                }
                HostEvent::Resized { id } => self.ind.activity.suppress(id, now, SUPPRESS_MS),
                HostEvent::Started { .. } => {
                    if let Some(p) = &self.poll {
                        p.soon(START_LOOK_MS);
                    }
                }
                HostEvent::Exited { .. }
                | HostEvent::StartFailed { .. }
                | HostEvent::Bell { .. }
                | HostEvent::ClipboardWrite { .. }
                | HostEvent::Revealed { .. } => {}
            }
        }
        self.settle(now);
    }

    /// What the shell behind a chat said: only where it stands. A title, a mark, output or a key there is no work and no
    /// question of the chat's agent.
    fn on_shell_behind_chat(&mut self, tab: &str, ev: &HostEvent) {
        if let HostEvent::Cwd { path, .. } = ev {
            self.folders.insert(tab.to_string(), path.clone());
            self.prompt_fresh.insert(tab.to_string());
            *self.prompts_seen.entry(tab.to_string()).or_default() += 1;
        }
    }

    /// `tab` is a chat with this agent and session, or a terminal again (None). A chat holds its agent whatever runs
    /// under its shell; a terminal holds none until a look or a title says so.
    pub fn set_chat(&mut self, tab: &str, chat: Option<(DetectedAgent, Option<String>)>) {
        let now = self.now();
        self.note_tab(tab);
        let was = self.chats.remove(tab);
        if chat.is_none() {
            self.chat_asks.remove(tab);
        }
        let gone = |hub: &mut Self| {
            hub.ind_handle(
                now,
                Event::Poll {
                    tab: tab.to_string(),
                    present: false,
                    kind: None,
                },
            );
            hub.ind.set_remote_agent(now, tab, None);
        };
        let session = match chat {
            Some((kind, session)) => {
                if !was {
                    // What the terminal's agent left on the tab goes first.
                    gone(self);
                    if let Some(mut w) = self.watches.remove(tab) {
                        w.dispose();
                    }
                    self.form_watches.remove(tab);
                    self.hook_questions.remove(tab);
                    self.arms.insert(tab.to_string(), arm_at_start(None));
                }
                self.chats.insert(tab.to_string());
                self.ind.set_remote_agent(now, tab, Some(kind));
                session.filter(|s| kind == DetectedAgent::Claude && is_session_id(s))
            }
            None => {
                if was {
                    gone(self);
                }
                None
            }
        };
        match session {
            // The tab is where that session is open: nothing opens it a second time.
            Some(s) => {
                self.last_sessions.insert(tab.to_string(), s.clone());
                self.sessions.insert(tab.to_string(), s);
            }
            None => {
                self.sessions.remove(tab);
            }
        }
        self.changed = true;
        self.settle(now);
        if was {
            self.ask_look(tab);
        }
    }

    /// Called right after `TabHost::spawn`, before any output can be drained.
    pub fn on_spawned(&mut self, tab: &str, cwd: &str, resume: Option<&str>) {
        let now = self.now();
        self.note_tab(tab);
        self.folders.insert(tab.to_string(), cwd.to_string());
        self.agent_folders.remove(tab);
        self.agent_start_folders.remove(tab);
        // A new shell has shown no prompt yet: the old shell's prompt report says nothing about it (rule 1583).
        self.prompt_fresh.remove(tab);
        self.typed_since_start.remove(tab);
        self.end_keys.remove(tab);
        // Nor does the old Claude's Remote Control report, even when the new one resumes its session (rule 1799).
        self.bridge.remove(tab);
        let resumed = valid_resume(resume);
        // A restored Claude tab already has its session: the resume id (only a UUID).
        let old = match resumed {
            Some(r) if agent_of_resume(r) == AgentKind::Claude && is_session_id(r) => {
                self.last_sessions.insert(tab.to_string(), r.to_string());
                self.sessions.insert(tab.to_string(), r.to_string())
            }
            _ => self.sessions.remove(tab),
        };
        if old.as_ref() != self.sessions.get(tab) {
            self.changed = true;
        }
        // A shell started again in a tab that had a session: that session's decor goes.
        if let Some(old) = old
            && self.sessions.get(tab) != Some(&old)
        {
            let why = if self.sessions.contains_key(tab) {
                DecorGone::SessionChanged
            } else {
                DecorGone::AgentLeft
            };
            self.decor_gone.push((tab.to_string(), why));
        }
        self.arms.insert(
            tab.to_string(),
            arm_at_start(resumed.map(|r| DetectedAgent::from(agent_of_resume(r)))),
        );
        if resumed.is_some() {
            // "A claude session from the first moment"; and a resume is not new work (rule 38).
            self.ind.activity.mark_touched(tab, now);
            self.diag.log_restore(tab, Some(cwd), now);
        }
    }

    /// A remote tab (remote sessions PR 3), right after `on_spawned`: the poll is blind to it (its processes are the
    /// host's), its screen is not read for a question, and what it shows when it attaches (a new one or a restored one)
    /// is not new work (rules 38, 289): it counts as touched, as a resumed tab does, and the first output it shows
    /// (the snapshot it attaches with) is not scored as work.
    pub fn on_remote_tab(&mut self, tab: &str) {
        let now = self.now();
        self.note_tab(tab);
        self.remote.insert(tab.to_string());
        if let Some(mut w) = self.watches.remove(tab) {
            w.dispose();
        }
        self.form_watches.remove(tab);
        self.ind.activity.mark_touched(tab, now);
        self.ind.activity.suppress(tab, now, REMOTE_ATTACH_QUIET_MS);
    }

    /// Whether the remote tab's host reports the question it waits on (rule 2111): an older host says its words only.
    pub fn host_reports_question(&self, tab: &str) -> bool {
        self.remote_asks.contains_key(tab)
    }

    /// Whether the hub knows `tab` as a remote tab.
    pub fn is_remote(&self, tab: &str) -> bool {
        self.remote.contains(tab)
    }

    /// `tab` is a hidden session (rule 1302), right after `on_spawned`: its question, badge count and dictation are
    /// its opener's, never this machine's (rule 1304).
    pub fn on_hidden_tab(&mut self, tab: &str) {
        self.hidden.insert(tab.to_string());
    }

    /// The agent a remote tab's host names, idle or not (rule 1305).
    pub fn remote_agent(&self, tab: &str) -> Option<DetectedAgent> {
        self.remote_kind.get(tab).copied()
    }

    /// A remote tab's host said what its agent does (remote sessions PR 4, rule 294): the question's words, the
    /// session, and one state word. The word last applied is skipped while the marks still show it, so a status read
    /// again after a reconnect raises nothing; done and failed are never copied (`Indicator::remote_mark`). The same
    /// word and question while the question mark is out of step is applied when it is heard a second time: one poll can
    /// be older than what the tab's output raised or a key here answered (rule 1814).
    pub fn on_remote_status(&mut self, tab: &str, st: &flare_term::remote_pty::HostStatus) {
        if !self.remote.contains(tab) {
            return;
        }
        let now = self.now();
        // Before any early return: an idle Claude there is still an agent the opener asks about (rule 1305).
        let kind = st.agent.as_deref().and_then(|k| match k {
            "claude" => Some(DetectedAgent::Claude),
            "codex" => Some(DetectedAgent::Codex),
            "agy" => Some(DetectedAgent::Agy),
            _ => None,
        });
        match kind {
            Some(k) => {
                self.remote_kind.insert(tab.to_string(), k);
            }
            None => {
                self.remote_kind.remove(tab);
            }
        }
        // Rule 1390: the host's agent is the tab's (its icon, its prompt keys), idle or not. Applied before the early
        // returns, since a status read again stops there. A tab the host says works or asks with no agent named keeps
        // what `remote_mark` gives it; only another word without an agent takes the agent away, after the mark moved.
        if kind.is_some() {
            self.drive_remote_agent(now, tab, kind);
        }
        let drop_agent = kind.is_none() && !matches!(st.state.as_str(), "working" | "question");
        let question = st
            .question
            .as_deref()
            .filter(|q| !q.trim().is_empty())
            .map(str::to_string);
        match &st.asks {
            Some(q) => self.remote_asks.insert(tab.to_string(), q.clone()),
            None => self.remote_asks.remove(tab),
        };
        let asked_before = self.remote_question.get(tab).cloned();
        match &question {
            Some(q) => {
                self.remote_question.insert(tab.to_string(), q.clone());
            }
            None => {
                self.remote_question.remove(tab);
            }
        }
        if asked_before != question {
            // The notifier reads the words: a change is worth a look.
            self.changed = true;
        }
        let line = st
            .permission
            .as_ref()
            .filter(|p| !p.trim().is_empty())
            .cloned();
        if self.remote_permission.get(tab) != line.as_ref() {
            // The tooltip shows it.
            self.changed = true;
            match line {
                Some(l) => self.remote_permission.insert(tab.to_string(), l),
                None => self.remote_permission.remove(tab),
            };
        }
        if let Some(s) = st.session.as_deref().filter(|s| is_session_id(s)) {
            let old = self.sessions.insert(tab.to_string(), s.to_string());
            if old.as_deref() != Some(s) {
                self.changed = true;
            }
            if old.is_some_and(|o| o != s) {
                self.agent_start_folders.remove(tab);
                self.decor_gone
                    .push((tab.to_string(), DecorGone::SessionChanged));
            }
        }
        // The same word again is skipped only while the marks still show it: a mark this end took down on its own (an
        // answer key read the box gone) is raised again by the host's next word (rule 298).
        let again =
            self.remote_said.get(tab) == Some(&st.state) && self.remote_marks_show(tab, &st.state);
        let first_repeat = self.remote_said.get(tab) == Some(&st.state)
            && asked_before == question
            && self.remote_out_of_step(tab)
            && self.remote_repeat.insert(tab.to_string());
        if !again
            && !first_repeat
            && let Some(mark) = crate::remote_status::mark_of(st)
        {
            self.remote_said.insert(tab.to_string(), st.state.clone());
            self.ind.remote_mark(now, tab, mark, kind);
        }
        if drop_agent {
            self.drive_remote_agent(now, tab, None);
        }
        self.settle(now);
    }

    /// A remote tab's machine stopped answering (rule 1613): its work and its question are taken down with nothing raised,
    /// and whatever the host says next is news. The line the tab shows about it is no work either.
    pub fn on_remote_silent(&mut self, tab: &str) {
        if !self.remote.contains(tab) {
            return;
        }
        let now = self.now();
        self.remote_said.remove(tab);
        self.remote_asks.remove(tab);
        if self.remote_question.remove(tab).is_some() {
            self.changed = true;
        }
        self.remote_permission.remove(tab);
        self.ind.activity.suppress(tab, now, REMOTE_ATTACH_QUIET_MS);
        self.ind.remote_silent(now, tab);
        self.settle(now);
    }

    /// A remote tab holds the agent its host names, or none (rule 1390): the indicator's kind and membership (the
    /// strip's icon), and the arm (Flare's prompt keys: Ctrl+A, Shift and Ctrl+Shift with the arrows, cut). A change
    /// is a change to draw and to save.
    fn drive_remote_agent(&mut self, now: u64, tab: &str, kind: Option<DetectedAgent>) {
        if self.ind.set_remote_agent(now, tab, kind) {
            self.changed = true;
        }
        let before = self.arm_of(tab);
        let step = flare_agent::arm::arm_on_host(&before, kind);
        if step.arm != before || step.gone {
            self.changed = true;
            self.apply_arm(tab, step);
        }
    }

    /// A restored remote tab wears the agent `tabs.json` saved for it until its host speaks (rule 1390): the icon only.
    /// Never an arm, never the host's word (`remote_agent`), never a resume: the host's first status sets or drops it.
    pub fn seed_remote_agent(&mut self, tab: &str, kind: DetectedAgent) {
        if !self.remote.contains(tab) {
            return;
        }
        let now = self.now();
        if self.ind.set_remote_agent(now, tab, Some(kind)) {
            self.changed = true;
        }
        self.settle(now);
    }

    /// Whether the remote tab's marks still show the host word `state`: work and a question as their own mark, any
    /// other word as neither.
    fn remote_marks_show(&self, tab: &str, state: &str) -> bool {
        let working = self.ind.working_ids().contains(tab);
        let asking = self.ind.question_ids().contains(tab);
        match state {
            "working" => working && !asking,
            "question" => asking && !working,
            _ => !working && !asking,
        }
    }

    /// Whether the question mark here differs from the host's last word (rule 1814): that word is then wanted again
    /// (`RemoteLive::want_status_again`). Only the question: an old `idle` said again must raise no Finished.
    pub fn remote_out_of_step(&self, tab: &str) -> bool {
        self.remote_said
            .get(tab)
            .is_some_and(|said| (said == "question") != self.ind.question_ids().contains(tab))
    }

    /// PT `forget`: every record of the tab goes, and its question watch with it.
    pub fn on_closed(&mut self, tab: &str) {
        let now = self.now();
        self.remote.remove(tab);
        self.remote_said.remove(tab);
        self.remote_question.remove(tab);
        self.remote_asks.remove(tab);
        self.remote_permission.remove(tab);
        self.remote_kind.remove(tab);
        self.hidden.remove(tab);
        self.chats.remove(tab);
        self.chat_asks.remove(tab);
        self.question_recs.remove(tab);
        self.hook_questions.remove(tab);
        self.turn_counts.remove(tab);
        self.counts.remove(tab);
        self.states.remove(tab);
        self.ind.forget(tab);
        self.arms.remove(tab);
        if let Some(mut w) = self.watches.remove(tab) {
            w.dispose();
        }
        self.form_watches.remove(tab);
        self.tabs.remove(tab);
        self.order.retain(|t| t != tab);
        self.folders.remove(tab);
        self.sessions.remove(tab);
        self.last_sessions.remove(tab);
        self.bridge.remove(tab);
        self.prompt_fresh.remove(tab);
        self.typed_since_start.remove(tab);
        self.end_keys.remove(tab);
        self.prompts_seen.remove(tab);
        self.agent_folders.remove(tab);
        self.agent_start_folders.remove(tab);
        self.polled.remove(tab);
        self.decor_gone.retain(|(t, _)| t != tab);
        self.diag.forget(tab, now);
        self.settle(now);
    }

    fn note_tab(&mut self, tab: &str) {
        if self.tabs.insert(tab.to_string()) {
            self.order.push(tab.to_string());
            self.stamp_state(tab);
        }
    }

    /// Every tab the hub knows, in the order it heard of them, as the dictation send rules see
    /// them: the folder, the agent the tab runs, its state (`working`, `question`, `done` or
    /// `failed`) and its Claude session (N25, M8 Task 11). The label is the folder's name here;
    /// the window may put the tab's own title over it. `orchestrator` is always false (D9) and
    /// `copy` is the link's to fill.
    /// A hidden session is never one (rule 1302): dictation on this machine never routes words to it.
    /// Nor is a chat: words sent by a tab's name are typed, and a chat's shell takes no typing.
    pub fn send_tabs(&self) -> Vec<SendTab> {
        self.order
            .iter()
            .filter(|tab| !self.hidden.contains(*tab) && !self.chats.contains(*tab))
            .map(|tab| {
                let cwd = self.folders.get(tab).cloned().unwrap_or_default();
                let label = cwd
                    .trim_end_matches(['\\', '/'])
                    .rsplit(['\\', '/'])
                    .next()
                    .filter(|name| !name.is_empty())
                    .unwrap_or(tab)
                    .to_string();
                let agent = self.ind.agent_kind(tab).map(kind_word).or_else(|| {
                    flare_agent::keys::AgentView::armed(&self.arms, tab)
                        .map(|k| k.as_str().to_string())
                });
                let state = tab_state(&self.ind, tab);
                SendTab {
                    id: tab.clone(),
                    tab: tab.clone(),
                    label,
                    cwd,
                    agent,
                    state: state.map(str::to_string),
                    orchestrator: false,
                    session: self.sessions.get(tab).cloned(),
                    copy: None,
                }
            })
            .collect()
    }

    /// `send_tabs`, each named as the strip names it (`flare_tabs::tab_labels`: two "api" tabs read "api - backend"
    /// and "api - web"), so the dictation picker shows the tab's name (2026-12-15 spec, 3.1). `strip` pairs each tab
    /// id with its label; a tab the strip does not name keeps its folder's name.
    pub fn send_tabs_named(&self, strip: &[(String, String)]) -> Vec<SendTab> {
        let mut tabs = self.send_tabs();
        for t in &mut tabs {
            if let Some((_, label)) = strip.iter().find(|(id, l)| *id == t.tab && !l.is_empty()) {
                t.label = label.clone();
            }
        }
        tabs
    }

    pub fn set_looking(&mut self, active: Option<&str>, focused: bool) {
        let now = self.now();
        self.ind.set_looking(now, active, focused);
        self.settle(now);
    }

    /// Applies the poll worker's answers.
    pub fn drain_poll(&mut self) {
        let now = self.now();
        while let Ok(msg) = self.rx.try_recv() {
            if !self.tabs.contains(&msg.id) {
                continue;
            }
            self.polled.insert(msg.id.clone());
            // The chat's agent does not run under this shell: the look finds none, and that says nothing.
            if self.chats.contains(&msg.id) {
                continue;
            }
            let c = self.counts.entry(msg.id.clone()).or_default();
            c.looks += 1;
            c.look_claude = msg.present && msg.kind == Some(DetectedAgent::Claude);
            // The poll sends changes only, so this is rare: the trail behind what `tabs.json` says about the
            // tab's agent (2026-10-25: two Claude tabs came back as plain shells and the log could not say why).
            let kind = msg
                .kind
                .map_or("none".to_string(), |k| format!("{k:?}").to_lowercase());
            self.deps.diag.record(
                "agent-poll",
                &[
                    ("id", DiagValue::Str(msg.id.clone())),
                    ("present", DiagValue::Bool(msg.present)),
                    ("kind", DiagValue::Str(kind)),
                ],
                epoch_ms(),
            );
            self.ind_handle(
                now,
                Event::Poll {
                    tab: msg.id.clone(),
                    present: msg.present,
                    kind: msg.kind,
                },
            );
            let step = arm_on_poll(&self.arm_of(&msg.id), msg.present, msg.kind);
            self.apply_arm(&msg.id, step);
        }
        self.settle(now);
    }

    /// Every deadline that is due: the indicator, the question watches, the diagnostics sweep.
    pub fn tick(&mut self) {
        let now = self.now();
        let screen = HandleScreen {
            handle: &*self.deps.handle,
            blind: &self.remote,
            said: &self.remote_said,
            chats: &self.chats,
        };
        let effects = self.ind.tick(now, &screen);
        self.run_effects(effects);

        let due: Vec<String> = self
            .watches
            .iter()
            .filter(|(_, w)| w.next_due().is_some_and(|d| d <= now))
            .map(|(id, _)| id.clone())
            .collect();
        for tab in due {
            // Not Claude (yet): the screen is not read, and nothing is remembered as shown, so a
            // question that is still up when Claude is recognised is posted then.
            if !self.is_claude(&tab) {
                self.watches.remove(&tab);
                continue;
            }
            let Some(handle) = (self.deps.handle)(&tab) else {
                self.watches.remove(&tab);
                continue;
            };
            let shown = self
                .watches
                .get_mut(&tab)
                .and_then(|w| w.poll(now, &HandleRows(&handle)));
            self.post_shown(&tab, shown);
        }
        let due: Vec<(String, DetectedAgent)> = self
            .form_watches
            .iter()
            .filter(|(_, (_, w))| w.next_due().is_some_and(|d| d <= now))
            .map(|(id, (kind, _))| (id.clone(), *kind))
            .collect();
        for (tab, kind) in due {
            // The agent left the tab: its screen is not read, and nothing is remembered as shown.
            let handle = (self.ind.agent_kind(&tab) == Some(kind))
                .then(|| (self.deps.handle)(&tab))
                .flatten();
            let Some(handle) = handle else {
                self.form_watches.remove(&tab);
                continue;
            };
            let shown = self
                .form_watches
                .get_mut(&tab)
                .and_then(|(_, w)| w.poll(now, &ScreenRows(&handle)));
            self.post_shown(&tab, shown);
        }
        self.diag.tick(now);
        self.settle(now);
    }

    /// Tells Sonara which question `tab` shows now.
    fn post_shown(&self, tab: &str, shown: Option<ShownQuestion>) {
        // A hidden session's question is read (its opener hears the words through `remote.status`) but never said
        // on this machine (rule 1304).
        if let Some(q) = shown
            && !self.hidden.contains(tab)
            && let Some(token) = (self.deps.token)(tab)
        {
            (self.deps.post_question)(token, q);
        }
    }

    /// What reads the question form of the agent `tab` runs, for agy and Codex. By its detected kind only: what is on the
    /// screen never says so (rules 1823, 1980).
    fn form_reader(&self, tab: &str) -> Option<(DetectedAgent, Reader)> {
        let kind = self.ind.agent_kind(tab)?;
        let read: Reader = match kind {
            DetectedAgent::Agy => flare_agent::agy_question::extract_agy_question,
            DetectedAgent::Codex => flare_agent::codex_question::extract_codex_question,
            DetectedAgent::Claude | DetectedAgent::Other => return None,
        };
        Some((kind, read))
    }

    /// A tab that runs Claude Code (known by the poll or the title, or armed): only Claude asks through
    /// the question widget, so only its screen is believed (audit L22).
    fn is_claude(&self, tab: &str) -> bool {
        self.ind.agent_kind(tab) == Some(DetectedAgent::Claude)
            || flare_agent::keys::AgentView::armed(&self.arms, tab) == Some(AgentKind::Claude)
    }

    pub fn next_due(&self) -> Option<u64> {
        [
            self.ind.next_due(),
            self.watches.values().filter_map(|w| w.next_due()).min(),
            self.form_watches
                .values()
                .filter_map(|(_, w)| w.next_due())
                .min(),
            self.diag.next_due(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// The arm state as the keyboard path's `AgentView` (it follows the hub without borrowing it).
    pub fn view(&self) -> Rc<dyn flare_agent::keys::AgentView> {
        Rc::new(self.arms.clone())
    }

    /// True once after the marks, an agent kind, a failed kind or a tab's Claude session changed.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// The tabs whose agent badges and progress must go since the last take: the session changed or the agent
    /// left (plugins phase 1).
    pub fn take_decor_gone(&mut self) -> Vec<(String, DecorGone)> {
        std::mem::take(&mut self.decor_gone)
    }

    pub fn indicator(&self) -> &Indicator {
        &self.ind
    }

    pub fn agent_kind(&self, tab: &str) -> Option<DetectedAgent> {
        self.ind.agent_kind(tab)
    }

    /// The agent `tabs.json` saves for the tab: present AND resumable.
    pub fn saved_agent(&self, tab: &str) -> Option<AgentKind> {
        if !self.agent_here(tab) {
            return None;
        }
        self.ind.agent_kind(tab).and_then(DetectedAgent::resumable)
    }

    /// The Claude session the tab's agent is in, when the hooks (or a resume) named one and the tab's agent is not
    /// Codex or agy. Only Claude's `flare-status` hooks carry a session, so a session here is Claude's. Gone with the agent.
    pub fn claude_session(&self, tab: &str) -> Option<&str> {
        if matches!(
            self.ind.agent_kind(tab),
            Some(DetectedAgent::Codex | DetectedAgent::Agy)
        ) {
            return None;
        }
        self.sessions.get(tab).map(String::as_str)
    }

    /// The tab's last Remote Control report from its turn hooks (rule 1521): connected or not, and the report's number.
    /// Only a report made in the Claude session the tab is in now counts (none once the agent left or another session
    /// took its place).
    pub fn rc_hook(&self, tab: &str) -> Option<(bool, u64)> {
        let now = self.claude_session(tab)?;
        let (session, on, seq) = self.bridge.get(tab)?;
        (session.as_deref() == Some(now)).then_some((*on, *seq))
    }

    /// The tab's last Claude session (rule 1381): the one its agent is in, or the one it was in before it left. None
    /// while Codex or agy is the tab's agent, and for a tab that never named one.
    pub fn last_claude_session(&self, tab: &str) -> Option<&str> {
        if matches!(
            self.ind.agent_kind(tab),
            Some(DetectedAgent::Codex | DetectedAgent::Agy)
        ) {
            return None;
        }
        self.sessions
            .get(tab)
            .or_else(|| self.last_sessions.get(tab))
            .map(String::as_str)
    }

    /// The tab's shell reported its prompt after the last key typed in the tab (rule 1381): it waits there, nothing
    /// half typed and no command started since.
    pub fn at_prompt(&self, tab: &str) -> bool {
        self.prompt_fresh.contains(tab)
    }

    /// Something was typed or pasted in the tab since its shell started (rule 1608).
    pub fn typed_since_start(&self, tab: &str) -> bool {
        self.typed_since_start.contains(tab)
    }

    /// The person (or a row of Flare's) ended the tab's agent that just left, as far as the keys say: a line, Ctrl+C or
    /// Ctrl+D was typed at most [`END_KEY_MS`] ago and the agent did not work after it.
    pub fn ended_by_key(&self, tab: &str) -> bool {
        let at = self.end_keys.get(tab).and_then(|k| k.1);
        at.is_some_and(|at| self.now().saturating_sub(at) <= END_KEY_MS)
    }

    /// How many prompt reports the tab's shell has made.
    pub fn prompts_seen(&self, tab: &str) -> u64 {
        self.prompts_seen.get(tab).copied().unwrap_or(0)
    }

    /// The tab's agent is armed (its keys are an agent's): a title or the restore said so before the poll did.
    pub fn armed_agent(&self, tab: &str) -> Option<AgentKind> {
        flare_agent::keys::AgentView::armed(&self.arms, tab)
    }

    /// Asks the poll to look again soon (an agent was asked to end, or started).
    pub fn look_soon(&self) {
        if let Some(p) = &self.poll {
            p.soon(START_LOOK_MS);
        }
    }

    fn counts_of(&self, tab: &str) -> TabCounts {
        self.counts.get(tab).copied().unwrap_or_default()
    }

    /// A line of Flare's own went to the chat `tab`: it counts as its words and its Enter do in a terminal.
    pub fn chat_line_sent(&mut self, tab: &str) {
        self.counts.entry(tab.to_string()).or_default().typed += 2;
    }

    /// A message began a turn in the chat `tab`, as the prompt hook says in a terminal. `person`: the person sent it, so
    /// it also counts as typed.
    // The chat's own code calls it for each message.
    #[cfg(any(test, feature = "chat"))]
    pub fn on_chat_message(&mut self, tab: &str, person: bool) {
        let c = self.counts.entry(tab.to_string()).or_default();
        c.prompt_hooks += 1;
        c.typed += u64::from(person);
        *self.turn_counts.entry(tab.to_string()).or_default() += 1;
        self.changed = true;
    }

    /// The chat `tab` says what its agent does now, and what it asks. Only a chat's word counts here: a tab that is a
    /// terminal has the marks of its hooks and its screen.
    #[cfg(any(test, feature = "chat"))]
    pub fn on_chat_state(
        &mut self,
        tab: &str,
        mark: flare_agent::indicator::ChatMark,
        ask: Option<ChatAsk>,
    ) {
        use flare_agent::indicator::ChatMark;
        if !self.chats.contains(tab) {
            return;
        }
        let now = self.now();
        let mark = match mark {
            // The word goes to the log and to the tooltip.
            ChatMark::Failed { kind } => ChatMark::Failed {
                kind: kind.filter(|k| flare_agent::signal::is_plain_kind(k)),
            },
            m => m,
        };
        if !matches!(mark, ChatMark::Working | ChatMark::Question) {
            *self.turn_counts.entry(tab.to_string()).or_default() += 1;
        }
        let had = match ask {
            Some(a) => {
                let id = a.id.clone();
                let had = self.chat_asks.insert(tab.to_string(), a);
                had.filter(|h| h.id != id)
            }
            None => self.chat_asks.remove(tab),
        };
        // The next question is another one, also with the same words.
        if had.is_some() {
            self.question_recs.remove(tab);
        }
        self.ind.chat_mark(now, tab, mark);
        self.stamp_state(tab);
        self.changed = true;
        self.settle(now);
    }

    /// The shell behind the chat `tab` was started again in `cwd`: it has shown no prompt yet, and nothing of the chat
    /// went with the old one.
    #[cfg(any(test, feature = "chat"))]
    pub fn on_chat_shell(&mut self, tab: &str, cwd: &str) {
        self.folders.insert(tab.to_string(), cwd.to_string());
        self.prompt_fresh.remove(tab);
        self.typed_since_start.remove(tab);
    }

    /// How many times something was typed in the tab, Flare's own typing included.
    pub fn typed_count(&self, tab: &str) -> u64 {
        self.counts_of(tab).typed
    }

    /// How long ago something was last typed in the tab (ms); None: never.
    pub fn typed_ago(&self, tab: &str) -> Option<u64> {
        let at = self.ind.activity.last_input(tab)?;
        Some(self.now().saturating_sub(at))
    }

    /// Flare typed one key or word in the tab to give Remote Control back (rule 2232): no use of the session.
    pub fn note_own_key(&mut self, tab: &str) {
        self.counts.entry(tab.to_string()).or_default().own += 1;
    }

    /// `typed` (a count of [`AgentHub::typed_count`]) without those keys.
    pub fn without_own_keys(&self, tab: &str, typed: u64) -> u64 {
        typed.saturating_sub(self.counts_of(tab).own)
    }

    /// How many prompts the tab's agent hooks have reported.
    pub fn prompt_hooks(&self, tab: &str) -> u64 {
        self.counts_of(tab).prompt_hooks
    }

    /// How many answers the process poll gave for the tab, and whether the last one says Claude runs there.
    pub fn looks(&self, tab: &str) -> (u64, bool) {
        let c = self.counts_of(tab);
        (c.looks, c.look_claude)
    }

    /// Asks the poll for a new answer about this tab, changed or not ([`AgentHub::looks`] counts it). Not where the
    /// poll is blind (WSL, a remote tab): its "no agent" there would undo a real claim.
    pub fn ask_look(&self, tab: &str) {
        if self.poll_blind(tab) {
            return;
        }
        if let Some(p) = &self.poll {
            p.again(tab);
            p.soon(START_LOOK_MS);
        }
    }

    /// The agent's hooks named the folder its session works in: the latest wins.
    pub fn set_agent_folder(&mut self, tab: &str, folder: &str) {
        // The first folder named is the session's start folder (rule 1248).
        self.agent_start_folders
            .entry(tab.to_string())
            .or_insert_with(|| folder.to_string());
        self.agent_folders
            .insert(tab.to_string(), folder.to_string());
    }

    /// The folder the tab's agent works in, while its hooks have named one and the agent has not left the tab.
    pub fn agent_folder(&self, tab: &str) -> Option<&str> {
        self.agent_folders.get(tab).map(String::as_str)
    }

    /// The folder the tab's agent session first named (rule 1248): a relative file link its agent folder lacks is
    /// tried there next. Gone with the agent, and forgotten when another session starts in the tab.
    pub fn agent_start_folder(&self, tab: &str) -> Option<&str> {
        self.agent_start_folders.get(tab).map(String::as_str)
    }

    /// True once the process poll has answered for the tab (the first word is said once).
    pub fn polled(&self, tab: &str) -> bool {
        self.polled.contains(tab)
    }

    pub fn agent_here(&self, tab: &str) -> bool {
        self.ind.agent_ids().contains(tab)
    }

    pub fn working(&self, tab: &str) -> bool {
        self.ind.working_ids().contains(tab)
    }

    /// The tabs whose agent is in a turn: from the prompt to the stop (its hooks), working or asking the person. The
    /// browser and device panels' glow follows it.
    /// Each tab carries its hooks' turn count when its agent has hooks (`turn_counts`), so a stop and the
    /// next prompt in one batch still read as a new turn. A hooked tab out of a turn is listed too (`on` false), so
    /// its stop's new count is seen as it leaves.
    pub fn turn_ids(&self) -> flare_surfaces::agent_glow::Turns {
        use flare_surfaces::agent_glow::Turn;
        let on: HashSet<&String> = self
            .ind
            .working_ids()
            .union(self.ind.question_ids())
            .collect();
        let count = |t: &str| {
            // A chat counts its turns itself.
            (self.ind.is_hooked(t) || self.chats.contains(t))
                .then(|| self.turn_counts.get(t).copied().unwrap_or(0))
        };
        let mut turns: flare_surfaces::agent_glow::Turns = self
            .turn_counts
            .keys()
            .filter(|t| !on.contains(t))
            .filter_map(|t| {
                let count = count(t.as_str())?;
                Some((
                    t.clone(),
                    Turn {
                        on: false,
                        count: Some(count),
                        asking: false,
                    },
                ))
            })
            .collect();
        for t in on {
            let count = count(t.as_str());
            let asking = self.ind.question_ids().contains(t);
            turns.insert(
                t.clone(),
                Turn {
                    on: true,
                    count,
                    asking,
                },
            );
        }
        turns
    }

    /// How many turn edges (a prompt hook, a stop or failure hook) the tab's hooks have said.
    #[cfg(test)]
    pub fn turn_count(&self, tab: &str) -> u64 {
        self.turn_counts.get(tab).copied().unwrap_or(0)
    }

    pub fn working_for(&self, tab: &str) -> Option<u64> {
        self.ind.working_for(tab, self.now())
    }

    pub fn failed_kind(&self, tab: &str) -> Option<&str> {
        self.ind.failed_kind(tab)
    }

    /// The tabs that want a look (the taskbar badge): hidden sessions never count (rule 1304).
    pub fn attention(&self, sw: &Switches) -> Attention {
        let seen = |s: &HashSet<String>| -> HashSet<String> {
            s.iter()
                .filter(|t| !self.hidden.contains(*t))
                .cloned()
                .collect()
        };
        let (done, question, working, failed) = (
            seen(self.ind.done_ids()),
            seen(self.ind.question_ids()),
            seen(self.ind.working_ids()),
            seen(self.ind.failed_ids()),
        );
        attention_count(&AttentionIn {
            done: &done,
            question: &question,
            working: &working,
            failed: Some(&failed),
            done_on: sw.done_on,
            question_on: sw.question_on,
            failed_on: sw.failed_on,
        })
    }

    /// Tabs whose agent is working, for the window-close question.
    pub fn working_count(&self) -> usize {
        self.ind
            .working_ids()
            .iter()
            .filter(|id| self.ind.agent_ids().contains(*id))
            .count()
    }
}

impl flare_agent::keys::AgentView for AgentHub {
    fn armed(&self, tab: &str) -> Option<AgentKind> {
        flare_agent::keys::AgentView::armed(&self.arms, tab)
    }
}

/// The arm state of every tab. Shared (the keyboard path holds a clone as its `AgentView`), so it
/// reads the hub's state without borrowing the hub.
#[derive(Clone, Default)]
pub struct ArmMap(Rc<RefCell<HashMap<String, AgentArm>>>);

impl ArmMap {
    fn get(&self, tab: &str) -> Option<AgentArm> {
        self.0.borrow().get(tab).cloned()
    }

    fn insert(&self, tab: String, arm: AgentArm) {
        self.0.borrow_mut().insert(tab, arm);
    }

    fn remove(&self, tab: &str) {
        self.0.borrow_mut().remove(tab);
    }

    #[cfg(test)]
    fn contains_key(&self, tab: &str) -> bool {
        self.0.borrow().contains_key(tab)
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.0.borrow().is_empty()
    }
}

impl flare_agent::keys::AgentView for ArmMap {
    fn armed(&self, tab: &str) -> Option<AgentKind> {
        let arm = self.get(tab)?;
        if !arm.here {
            return None;
        }
        arm.kind.and_then(DetectedAgent::resumable)
    }
}

/// The tab an event is about.
fn event_tab(ev: &HostEvent) -> Option<&str> {
    match ev {
        HostEvent::Cwd { id, .. }
        | HostEvent::Exited { id, .. }
        | HostEvent::Started { id }
        | HostEvent::StartFailed { id }
        | HostEvent::Title { id, .. }
        | HostEvent::Bell { id }
        | HostEvent::ClipboardWrite { id, .. }
        | HostEvent::Osc777 { id, .. }
        | HostEvent::Osc7501 { id, .. }
        | HostEvent::Output { id }
        | HostEvent::Typed { id }
        | HostEvent::AnswerKey { id, .. }
        | HostEvent::Resized { id }
        | HostEvent::Revealed { id } => Some(id.as_str()),
    }
}

/// Milliseconds since the Unix epoch: the stamp a diag record carries, and the hub's wall clock.
pub(crate) fn epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// BLOCKING (a worker). The process rows the agent detection reads for the tabs whose shells are
/// `shells`: the native snapshot, command lines read under those shells only. On macOS each tab's
/// terminal foreground job (`tcgetpgrp`) is read too, and adopted under its shell when its parent is
/// gone (`flare_agent::detect::adopt_foreground`); Windows has no foreground job to ask (ConPTY), so
/// there it is the snapshot alone. None when the snapshot cannot be taken.
pub(crate) fn tab_process_rows(mgr: &SessionManager, shells: &[u32]) -> Option<Vec<ProcRow>> {
    // (shell, foreground leader) of every tab whose shell is asked about and whose foreground is another
    // process. Always empty on Windows (`foreground_pid` is None there).
    let fg: Vec<(u32, u32)> = mgr
        .live_pids()
        .into_iter()
        .filter(|(_, pid)| shells.contains(pid))
        .filter_map(|(id, pid)| mgr.foreground_pid(&id).map(|f| (pid, f)))
        .filter(|(pid, f)| *f != 0 && f != pid)
        .collect();
    let mut roots = shells.to_vec();
    roots.extend(fg.iter().map(|(_, f)| *f).filter(|f| !shells.contains(f)));
    let mut rows: Vec<ProcRow> =
        flare_win::procs::snapshot_processes(&roots, &flare_agent::detect::prefilter)?
            .into_iter()
            .map(|e| ProcRow {
                pid: e.pid,
                ppid: e.ppid,
                cmd: e.cmd,
            })
            .collect();
    for (shell, f) in fg {
        flare_agent::detect::adopt_foreground(&mut rows, shell, f);
    }
    Some(rows)
}

/// The poll's world over the real session manager and the native process snapshot. Built on the
/// worker thread.
fn real_poll_deps(mgr: Arc<SessionManager>, diag: Arc<dyn DiagSink>) -> PollDeps {
    let started = Instant::now();
    let for_pids = Arc::clone(&mgr);
    let for_query = Arc::clone(&mgr);
    let for_ticks = mgr;
    PollDeps {
        pids: Box::new(move || for_pids.live_pids()),
        ticks: Box::new(move || for_ticks.output_ticks()),
        query: Box::new(move |roots| tab_process_rows(&for_query, roots)),
        now: Box::new(move || started.elapsed().as_millis() as u64),
        failing: Some(Box::new(move || {
            log::warn!("the agent poll's process query failed three times");
            // The log reader's problems list shows it: stderr has no console in a GUI app, so without
            // this record nothing could say why the agent marks went missing (review #103).
            diag.record(
                "agent-poll-failing",
                &[("fails", DiagValue::Num(3))],
                epoch_ms(),
            );
        })),
    }
}

/// The state word a send tab reports, in Prism Terminal's `ledgerState` order: question, failed,
/// working, done. The sets can overlap (a Background phase keeps `working` while a question
/// mark is set), and a tab with an open question must never read as working, or dictated text
/// would land in the question box as its answer.
fn tab_state(ind: &Indicator, tab: &str) -> Option<&'static str> {
    state_word(
        ind.question_ids().contains(tab),
        ind.failed_ids().contains(tab),
        ind.working_ids().contains(tab),
        ind.done_ids().contains(tab),
    )
}

fn state_word(question: bool, failed: bool, working: bool, done: bool) -> Option<&'static str> {
    if question {
        Some("question")
    } else if failed {
        Some("failed")
    } else if working {
        Some("working")
    } else if done {
        Some("done")
    } else {
        None
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_host::TabHost;
    use flare_agent::keys::AgentView;
    use flare_agent::tab_mark::Indicator as MarkWord;
    use flare_diag::agent_diag::{DiagValue, MemorySink};
    use flare_settings::kv::PrefStore;
    use flare_term::fake::{FakeShells, FakeSpawner};
    use serde_json::Value;
    use std::cell::{Cell, RefCell};
    use std::sync::Mutex;

    const CLAUDE_TITLE: &str = "✳ Claude Code";
    /// The rig's wall clock at the start (ms since the Unix epoch).
    const WALL: u64 = 1_766_000_000_000;

    #[derive(Default)]
    struct Rec {
        looks: Cell<usize>,
        soons: RefCell<Vec<u64>>,
        agains: RefCell<Vec<String>>,
    }

    struct RecPoll(Rc<Rec>);

    impl PollCtl for RecPoll {
        fn look_now(&self) {
            self.0.looks.set(self.0.looks.get() + 1);
        }
        fn soon(&self, ms: u64) {
            self.0.soons.borrow_mut().push(ms);
        }
        fn again(&self, id: &str) {
            self.0.agains.borrow_mut().push(id.to_string());
        }
    }

    struct Rig {
        host: Rc<RefCell<TabHost>>,
        sp: Arc<FakeSpawner>,
        hub: AgentHub,
        clock: Rc<Cell<u64>>,
        wall: Rc<Cell<u64>>,
        sink: Arc<MemorySink>,
        posts: Arc<Mutex<Vec<(String, ShownQuestion)>>>,
        off: Rc<RefCell<Vec<String>>>,
        rec: Rc<Rec>,
        handle_calls: Rc<Cell<usize>>,
        no_token: Rc<RefCell<HashSet<String>>>,
        remote: Arc<flare_term::fake::FakeRemote>,
    }

    fn sw() -> Switches {
        Switches {
            indicator: MarkWord::Ring,
            done_on: true,
            question_on: true,
            failed_on: true,
            rainbow: true,
        }
    }

    impl Rig {
        fn new() -> Self {
            Self::build(false)
        }

        /// The saved shell is a WSL distro.
        fn new_with_wsl() -> Self {
            Self::build(true)
        }

        fn build(wsl: bool) -> Self {
            let sp = FakeSpawner::new();
            let prefs = PrefStore::memory();
            if wsl {
                prefs.set("flare.term.shell", "wsl-Ubuntu");
            }
            let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
            let shells = if wsl {
                FakeShells::with(vec![
                    flare_shells::list::ShellDef {
                        id: "pwsh".into(),
                        name: "PowerShell 7".into(),
                        exe: "pwsh.exe".into(),
                        args: Vec::new(),
                    },
                    flare_shells::list::ShellDef {
                        id: "wsl-Ubuntu".into(),
                        name: "Ubuntu".into(),
                        exe: "wsl.exe".into(),
                        args: Vec::new(),
                    },
                ])
            } else {
                FakeShells::new()
            };
            let remote = flare_term::fake::FakeRemote::new();
            let spawner = Arc::new(flare_term::pty::RoutingSpawner {
                local: sp.clone(),
                remote: remote.clone(),
            });
            let mut host = TabHost::new(spawner, shells, prefs.clone(), waker, None);
            host.set_dims(200, 60, None);
            let mgr = host.manager();
            let host = Rc::new(RefCell::new(host));
            let clock = Rc::new(Cell::new(1_000_000u64));
            let wall = Rc::new(Cell::new(WALL));
            let sink = Arc::new(MemorySink::default());
            let posts: Arc<Mutex<Vec<(String, ShownQuestion)>>> = Arc::new(Mutex::new(Vec::new()));
            let off = Rc::new(RefCell::new(Vec::new()));
            let handle_calls = Rc::new(Cell::new(0usize));
            let no_token: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));
            let (h2, c2, nt) = (
                Rc::clone(&host),
                Rc::clone(&handle_calls),
                Rc::clone(&no_token),
            );
            let posts2 = Arc::clone(&posts);
            let off2 = Rc::clone(&off);
            let clock2 = Rc::clone(&clock);
            let wall2 = Rc::clone(&wall);
            let deps = HubDeps {
                now: Rc::new(move || clock2.get()),
                wall: Rc::new(move || wall2.get()),
                handle: Rc::new(move |id| {
                    c2.set(c2.get() + 1);
                    h2.borrow().handle(id)
                }),
                token: Rc::new(move |id| {
                    if nt.borrow().contains(id) {
                        None
                    } else {
                        mgr.tab_token(id)
                    }
                }),
                post_question: Arc::new(move |t, q| posts2.lock().unwrap().push((t, q))),
                diag: sink.clone(),
                wake: Arc::new(|| {}),
                reports_off: Rc::new(move |id| off2.borrow_mut().push(id.to_string())),
            };
            let mut hub = AgentHub::new(deps);
            let rec = Rc::new(Rec::default());
            hub.set_poll_ctl(Box::new(RecPoll(Rc::clone(&rec))));
            Self {
                host,
                sp,
                hub,
                clock,
                wall,
                sink,
                posts,
                off,
                rec,
                handle_calls,
                no_token,
                remote,
            }
        }

        /// A remote tab, as the window opens one (remote sessions PR 3).
        fn open_remote(&mut self, id: &str) {
            self.host.borrow_mut().spawn_remote(
                id,
                flare_term::remote_pty::RemoteSpec {
                    machine: "mac".into(),
                    folder: "/Users/max/proj".into(),
                    resume: None,
                    past: None,
                    live: flare_term::remote_pty::RemoteLive::default(),
                },
            );
            self.hub.on_spawned(id, "/Users/max/proj", None);
            self.hub.on_remote_tab(id);
            wait("the remote spawn", || {
                self.host.borrow().manager().is_remote(id)
            });
        }

        /// What the link pushes into a remote tab, pumped until its Output was handled.
        fn push_remote(&mut self, bytes: &[u8]) {
            let io = self.remote.made().last().expect("a remote tab").1.clone();
            io.push_output(bytes);
            let t = Instant::now();
            loop {
                let evs = self.host.borrow().drain_events();
                let got = evs.iter().any(|e| matches!(e, HostEvent::Output { .. }));
                self.hub.on_host_events(&evs);
                if got {
                    return;
                }
                assert!(t.elapsed() < Duration::from_secs(3), "no output event");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn open(&mut self, id: &str, resume: Option<&str>) {
            self.host.borrow_mut().spawn(id, "C:\\proj", resume);
            self.hub.on_spawned(id, "C:\\proj", resume);
            let n = self.host.borrow().live_ids().len();
            wait("the spawn", || self.sp.made().len() >= n);
            wait("started", || {
                self.host.borrow().manager().live_pids().len() >= n
            });
        }

        fn pty(&self, id: &str) -> Arc<flare_term::fake::FakeState> {
            let idx = self
                .host
                .borrow()
                .live_ids()
                .iter()
                .position(|x| x == id)
                .unwrap();
            self.sp.made()[idx].clone()
        }

        /// Drains the host and feeds the hub; true when something came.
        fn pump(&mut self) -> bool {
            let evs = self.host.borrow().drain_events();
            let any = !evs.is_empty();
            self.hub.on_host_events(&evs);
            any
        }

        fn pump_until(&mut self, what: &str, f: impl Fn(&AgentHub) -> bool) {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(3) {
                self.pump();
                if f(&self.hub) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("timed out waiting for {what}");
        }

        /// Feeds bytes and pumps until the Output event has come and been handled.
        fn print(&mut self, id: &str, bytes: &[u8]) {
            self.pty(id).feed(bytes);
            let t = Instant::now();
            loop {
                let evs = self.host.borrow().drain_events();
                let got = evs.iter().any(|e| matches!(e, HostEvent::Output { .. }));
                self.hub.on_host_events(&evs);
                if got {
                    return;
                }
                assert!(t.elapsed() < Duration::from_secs(3), "no output event");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn advance(&mut self, ms: u64) {
            self.clock.set(self.clock.get() + ms);
            self.hub.tick();
        }

        fn ev(&mut self, ev: HostEvent) {
            self.hub.on_host_events(&[ev]);
        }

        fn title(&mut self, id: &str, text: &str) {
            self.ev(HostEvent::Title {
                id: id.into(),
                text: text.into(),
            });
        }

        fn lines(&self, k: &str) -> Vec<flare_diag::agent_diag::Line> {
            self.sink.lines().into_iter().filter(|l| l.k == k).collect()
        }
    }

    fn wait(what: &str, mut f: impl FnMut() -> bool) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(3) {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for {what}");
    }

    fn osc(state: &str) -> Vec<u8> {
        format!("\x1b]777;flare-agent;state={state}\x07").into_bytes()
    }

    fn screens(name: &str) -> Vec<String> {
        let all: Value = serde_json::from_str(include_str!(
            "../../flare-agent/tests/fixtures/question_widget_screens.json"
        ))
        .expect("fixture parses");
        all[name]
            .as_array()
            .expect("array")
            .iter()
            .map(|v| v.as_str().expect("row").to_string())
            .collect()
    }

    fn paint(rows: &[String]) -> Vec<u8> {
        // Clear the screen and home, then the rows.
        let mut s = String::from("\x1b[2J\x1b[H");
        s.push_str(&rows.join("\r\n"));
        s.into_bytes()
    }

    fn box_rows() -> Vec<String> {
        [
            "● Which colour do you prefer?",
            "",
            "  ❯ 1. Red",
            "    2. Blue",
            "    3. Type something.",
            "",
            "Enter to select · ↑/↓ to navigate · Esc to cancel",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    const ID: &str = "5a1d0c2e-1111-4222-8333-94445555a666";

    #[test]
    fn a_hook_signal_marks_a_background_tab_and_nothing_else_does() {
        let mut r = Rig::new();
        r.open("a", None);
        r.open("b", None);
        r.hub.set_looking(Some("b"), true);
        r.print("a", &osc("working"));
        r.print("a", &osc("done"));
        r.pump_until("a done", |h| h.indicator().done_ids().contains("a"));
        assert!(r.hub.agent_here("a"));
        assert!(!r.hub.indicator().done_ids().contains("b"));

        // Another program's OSC 777 changes nothing.
        r.print("b", b"\x1b]777;notify;Build;done\x07");
        assert!(!r.hub.agent_here("b"));
        assert!(r.hub.indicator().done_ids().len() == 1);
    }

    #[test]
    fn an_agy_tab_is_marked_from_its_osc_7501_reports() {
        let mut r = Rig::new();
        r.open("a", None);
        r.open("b", None);
        r.hub.set_looking(Some("b"), true);
        r.hub.queue_poll_answer("a", true, Some(DetectedAgent::Agy));
        r.hub.drain_poll();
        assert_eq!(r.hub.saved_agent("a"), Some(AgentKind::Agy));
        r.print("a", b"\x1b]7501;state=working:app=agy\x1b\\");
        r.pump_until("a working", |h| h.working("a"));
        r.print("a", b"\x1b]7501;app=agy:kind=permission:state=blocked\x07");
        r.pump_until("a asking", |h| h.question_tabs() == ["a"]);
        r.print("a", b"\x1b]7501;state=done:app=agy\x1b\\");
        r.pump_until("a done", |h| h.indicator().done_ids().contains("a"));
        assert!(r.hub.question_tabs().is_empty());
        assert_eq!(tab_of(&r.hub, "a").agent.as_deref(), Some("agy"));
        assert_eq!(r.hub.claude_session("a"), None);
        // A plain shell that reports lights nothing until something finds an agent there.
        r.print("b", b"\x1b]7501;state=working:app=cargo\x1b\\");
        r.advance(50);
        assert!(!r.hub.agent_here("b"));
    }

    const SID: &str = "b44e954e-a9cf-4ba9-a3c0-99ec6795d1d9";

    fn osc_session(state: &str, session: &str) -> Vec<u8> {
        format!("\x1b]777;flare-agent;state={state};session={session}\x07").into_bytes()
    }

    fn tab_of(hub: &AgentHub, id: &str) -> flare_dictation::route::SendTab {
        hub.send_tabs()
            .into_iter()
            .find(|t| t.tab == id)
            .unwrap_or_else(|| panic!("no send tab {id}"))
    }

    /// Rule 1381: the tab's last Claude session outlives the agent (Start Claude resumes it) and goes with the tab;
    /// `claude_session` still goes with the agent.
    #[test]
    fn the_last_session_outlives_the_agent_and_goes_with_the_tab() {
        let mut r = Rig::new();
        r.open("a", None);
        assert_eq!(r.hub.last_claude_session("a"), None);
        r.print("a", &osc_session("working", SID));
        r.title("a", "\u{2733} Claude Code");
        assert_eq!(r.hub.last_claude_session("a"), Some(SID));
        // The agent leaves (its title goes and the shell is back at its prompt).
        r.title("a", "");
        r.ev(HostEvent::Cwd {
            id: "a".into(),
            path: "C:\\proj".into(),
        });
        assert_eq!(r.hub.claude_session("a"), None);
        assert_eq!(r.hub.last_claude_session("a"), Some(SID));
        r.hub.on_closed("a");
        assert_eq!(r.hub.last_claude_session("a"), None);
        // A restored tab's resume id is its last session too.
        r.open("b", Some(SID));
        assert_eq!(r.hub.last_claude_session("b"), Some(SID));
    }

    /// Rule 1521: a turn hook's Remote Control flag is the tab's report, numbered so a newer one is told apart; it
    /// counts only in the session it came from, and goes with the agent and the tab.
    #[test]
    fn the_hook_reports_remote_control_for_its_own_session_only() {
        const OTHER: &str = "c55e954e-a9cf-4ba9-a3c0-99ec6795d1d9";
        let mut r = Rig::new();
        r.open("a", None);
        let rc = |state: &str, session: &str, on: u8| {
            format!("\x1b]777;flare-agent;state={state};session={session};rc={on}\x07").into_bytes()
        };
        assert_eq!(r.hub.rc_hook("a"), None);
        r.print("a", &rc("working", SID, 1));
        r.title("a", "\u{2733} Claude Code");
        let (on, first) = r.hub.rc_hook("a").expect("a report");
        assert!(on);
        r.print("a", &rc("done", SID, 0));
        let (on, second) = r.hub.rc_hook("a").expect("a report");
        assert!(!on && second > first, "the newer report");
        // A hook with no flag (a question) leaves the report as it was.
        r.print("a", b"\x1b]777;flare-agent;state=question\x07");
        assert_eq!(r.hub.rc_hook("a"), Some((false, second)));
        // Another session in the tab: its own report only.
        r.print("a", &osc_session("working", OTHER));
        assert_eq!(
            r.hub.rc_hook("a"),
            None,
            "the old session's report is not this one's"
        );
        r.print("a", &rc("done", OTHER, 1));
        assert_eq!(r.hub.rc_hook("a").map(|x| x.0), Some(true));
        // The agent leaves: no report.
        r.title("a", "");
        r.ev(HostEvent::Cwd {
            id: "a".into(),
            path: "C:\\proj".into(),
        });
        assert_eq!(r.hub.rc_hook("a"), None);
        // The same session again, in a new Claude: the old one's report does not count (rule 1799).
        r.print("a", &osc_session("working", OTHER));
        assert_eq!(r.hub.claude_session("a"), Some(OTHER));
        assert_eq!(r.hub.rc_hook("a"), None, "left and resumed");
        r.print("a", &rc("done", OTHER, 1));
        assert!(r.hub.rc_hook("a").is_some());
        r.hub.on_spawned("a", "C:\\proj", Some(OTHER));
        assert_eq!(r.hub.claude_session("a"), Some(OTHER));
        assert_eq!(r.hub.rc_hook("a"), None, "a new shell that resumes it");
    }

    /// Rule 1381: a tab is at its prompt after a prompt report, and no longer once a key is typed there; each report
    /// is counted.
    #[test]
    fn a_prompt_report_after_the_last_key_is_the_prompt() {
        let mut r = Rig::new();
        r.open("a", None);
        assert!(!r.hub.at_prompt("a"), "no prompt yet");
        let cwd = || HostEvent::Cwd {
            id: "a".into(),
            path: "C:\\proj".into(),
        };
        r.ev(cwd());
        assert!(r.hub.at_prompt("a"));
        assert_eq!(r.hub.prompts_seen("a"), 1);
        r.ev(HostEvent::Typed { id: "a".into() });
        assert!(
            !r.hub.at_prompt("a"),
            "something typed or a command started"
        );
        r.ev(HostEvent::Output { id: "a".into() });
        assert!(!r.hub.at_prompt("a"));
        r.ev(cwd());
        assert!(r.hub.at_prompt("a"));
        assert_eq!(r.hub.prompts_seen("a"), 2);
        // In one batch, the order decides.
        r.hub
            .on_host_events(&[cwd(), HostEvent::Typed { id: "a".into() }]);
        assert!(!r.hub.at_prompt("a"));
        r.hub
            .on_host_events(&[HostEvent::Typed { id: "a".into() }, cwd()]);
        assert!(r.hub.at_prompt("a"));
        r.hub.on_closed("a");
        assert!(!r.hub.at_prompt("a"));
        assert_eq!(r.hub.prompts_seen("a"), 0);
    }

    /// The automatic messages' counts: every typed event, every prompt hook (not a tool's), every poll answer with its
    /// word, and all of them gone with the tab.
    #[test]
    fn typing_prompts_and_looks_are_counted_and_go_with_the_tab() {
        let mut r = Rig::new();
        r.open("a", None);
        assert_eq!((r.hub.typed_count("a"), r.hub.typed_ago("a")), (0, None));
        let typed = || HostEvent::Typed { id: "a".into() };
        r.hub.on_host_events(&[typed(), typed()]);
        r.advance(4_000);
        assert_eq!(
            (r.hub.typed_count("a"), r.hub.typed_ago("a")),
            (2, Some(4_000))
        );
        r.print("a", &osc_session("working", SID));
        r.print("a", &osc("working"));
        r.print("a", &osc_session("done", SID));
        assert_eq!(r.hub.prompt_hooks("a"), 1, "the prompt only");
        let first = r.hub.looks("a").0;
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Claude));
        r.hub.drain_poll();
        assert_eq!(r.hub.looks("a"), (first + 1, true));
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Codex));
        r.hub.drain_poll();
        assert_eq!(r.hub.looks("a"), (first + 2, false));
        r.rec.agains.borrow_mut().clear();
        r.hub.ask_look("a");
        assert_eq!(*r.rec.agains.borrow(), ["a"]);
        assert_eq!(r.rec.soons.borrow().last(), Some(&START_LOOK_MS));
        r.hub.on_closed("a");
        assert_eq!((r.hub.typed_count("a"), r.hub.typed_ago("a")), (0, None));
        assert_eq!((r.hub.prompt_hooks("a"), r.hub.looks("a")), (0, (0, false)));
    }

    /// The poll cannot see an agent inside WSL: no look is asked for there.
    #[test]
    fn no_look_is_asked_for_in_a_wsl_tab() {
        let mut r = Rig::new_with_wsl();
        r.open("a", None);
        wait("the shell id", || {
            r.host
                .borrow()
                .handle("a")
                .and_then(|h| h.shell_id())
                .is_some()
        });
        r.rec.agains.borrow_mut().clear();
        r.hub.ask_look("a");
        assert!(r.rec.agains.borrow().is_empty());
    }

    /// N25: the turn's own two hooks name the Claude session; the hub keeps it per tab and
    /// exposes it to the dictation rules.
    #[test]
    fn a_tab_learns_its_session_from_the_turn_hooks() {
        let mut r = Rig::new();
        r.open("a", None);
        r.open("b", None);
        assert_eq!(tab_of(&r.hub, "a").session, None);
        r.print("a", &osc_session("working", SID));
        let a = tab_of(&r.hub, "a");
        assert_eq!(a.session.as_deref(), Some(SID));
        assert_eq!(a.state.as_deref(), Some("working"));
        assert_eq!(a.cwd, "C:\\proj");
        assert!(!a.orchestrator);
        assert_eq!(a.copy, None);
        // The neighbour is untouched.
        assert_eq!(tab_of(&r.hub, "b").session, None);
        // A hook with no session (a tool's) keeps the one the turn named.
        r.print("a", &osc("working"));
        assert_eq!(tab_of(&r.hub, "a").session.as_deref(), Some(SID));
        // A session that is not a UUID is never taken, the state stands.
        r.print("b", &osc_session("working", "..\\x"));
        let b = tab_of(&r.hub, "b");
        assert_eq!(b.session, None);
        assert_eq!(b.state.as_deref(), Some("working"));
        // The session of a later turn replaces the old one.
        let next = "11111111-2222-4333-8444-555555555555";
        r.print("a", &osc_session("done", next));
        let a = tab_of(&r.hub, "a");
        assert_eq!(a.session.as_deref(), Some(next));
        assert_eq!(a.state.as_deref(), Some("done"));
    }

    /// Rule 1393 (review of PR 379): each prompt, stop and failure hook moves the tab's turn count, a tool's working
    /// hook and a question do not, and a stop with the next prompt in one batch is a change though no mark moves. The
    /// turns the panels get carry the count, and a hooked tab out of a turn is listed with it.
    #[test]
    fn the_hooks_turn_edges_move_the_turn_count() {
        let mut r = Rig::new();
        r.open("a", None);
        r.title("a", CLAUDE_TITLE);
        r.print("a", &osc_session("working", SID));
        r.pump_until("a working", |h| h.working("a"));
        assert_eq!(r.hub.turn_count("a"), 1);
        r.print("a", &osc("working"));
        r.print("a", &osc("question"));
        assert_eq!(
            r.hub.turn_count("a"),
            1,
            "a tool's hook and a question are no edge"
        );
        let t = r.hub.turn_ids();
        assert_eq!(t["a"].count, Some(1));
        assert!(t["a"].on);
        let _ = r.hub.take_changed();
        r.print(
            "a",
            &[osc_session("done", SID), osc_session("working", SID)].concat(),
        );
        assert_eq!(r.hub.turn_count("a"), 3);
        assert!(
            r.hub.take_changed(),
            "a change though the tab stays working"
        );
        assert_eq!(r.hub.turn_ids()["a"].count, Some(3));
        r.print("a", &osc_session("done", SID));
        r.pump_until("a done", |h| !h.working("a"));
        let t = r.hub.turn_ids();
        assert_eq!(
            t["a"].count,
            Some(4),
            "the stop's count is seen as the tab leaves"
        );
        assert!(!t["a"].on);
    }

    /// Rule 1286, 2026-11-19: a session the hooks name is a change the window saves, also when no mark moves with it.
    /// Claude's title shows the work about 25 ms before the turn's UserPromptSubmit hook names the session, so the
    /// mark is already "working" when the id lands; the window syncs `tabs.json` only on `take_changed`, so the tab
    /// kept saving `new` and came back as a new blank Claude.
    #[test]
    fn a_named_session_is_a_change_even_when_no_mark_moves() {
        let mut r = Rig::new();
        r.open("a", None);
        r.title("a", CLAUDE_TITLE);
        r.print("a", &osc("working"));
        r.pump_until("a working", |h| h.working("a"));
        let _ = r.hub.take_changed();
        r.print("a", &osc_session("working", SID));
        assert!(r.hub.indicator().working_ids().contains("a"));
        assert!(r.hub.take_changed(), "the session named is a change");
        // The same session again is the next prompt of it: no new session, but a new turn, which the panels' glow
        // needs to hear of (rule 1393).
        let n = r.hub.turn_count("a");
        r.print("a", &osc_session("working", SID));
        assert_eq!(r.hub.turn_count("a"), n + 1);
        assert!(r.hub.take_changed(), "the next prompt is a turn edge");
        let next = "11111111-2222-4333-8444-555555555555";
        r.print("a", &osc_session("working", next));
        assert!(r.hub.take_changed(), "another session is a change");
        // The agent leaving takes the session: a change too.
        r.title("a", "");
        assert_eq!(r.hub.claude_session("a"), None);
        assert!(r.hub.take_changed());
    }

    #[test]
    fn a_session_goes_when_the_agent_leaves_or_the_tab_closes() {
        let mut r = Rig::new();
        r.open("a", None);
        r.open("b", None);
        r.title("a", CLAUDE_TITLE);
        r.print("a", &osc_session("done", SID));
        r.print("b", &osc_session("done", SID));
        assert_eq!(tab_of(&r.hub, "a").session.as_deref(), Some(SID));
        // The title goes empty: the agent left the tab.
        r.title("a", "");
        assert_eq!(tab_of(&r.hub, "a").session, None);
        r.hub.on_closed("b");
        assert!(r.hub.send_tabs().iter().all(|t| t.tab != "b"));
    }

    /// Rule 1248: the start folder is the first folder the session named; a later one moves only the agent folder.
    /// Another session, the agent leaving and the tab closing forget it.
    #[test]
    fn the_start_folder_is_the_first_folder_named_and_goes_with_the_agent() {
        let mut r = Rig::new();
        r.open("a", None);
        r.title("a", CLAUDE_TITLE);
        r.print("a", &osc_session("working", SID));
        assert_eq!(r.hub.agent_start_folder("a"), None);
        r.hub.set_agent_folder("a", "C:\\repo");
        r.hub.set_agent_folder("a", "C:\\repo\\sub");
        assert_eq!(r.hub.agent_folder("a"), Some("C:\\repo\\sub"));
        assert_eq!(r.hub.agent_start_folder("a"), Some("C:\\repo"));
        // Another session: its first folder is the new start.
        let next = "11111111-2222-4333-8444-555555555555";
        r.print("a", &osc_session("working", next));
        assert_eq!(r.hub.agent_start_folder("a"), None);
        r.hub.set_agent_folder("a", "C:\\other");
        assert_eq!(r.hub.agent_start_folder("a"), Some("C:\\other"));
        // The agent leaves.
        r.title("a", "");
        assert_eq!(r.hub.agent_start_folder("a"), None);
        // The tab closes.
        r.hub.set_agent_folder("a", "C:\\x");
        r.hub.on_closed("a");
        assert_eq!(r.hub.agent_start_folder("a"), None);
    }

    /// Plugins phase 1: the agent's decor belongs to its session. A first session is no change; another session,
    /// the agent leaving and a shell started again over a session each report the tab once.
    #[test]
    fn the_agent_decor_goes_when_the_session_changes_or_the_agent_leaves() {
        let mut r = Rig::new();
        r.open("a", None);
        r.title("a", CLAUDE_TITLE);
        r.print("a", &osc_session("working", SID));
        assert!(
            r.hub.take_decor_gone().is_empty(),
            "a first session clears nothing"
        );
        r.print("a", &osc_session("done", SID));
        assert!(
            r.hub.take_decor_gone().is_empty(),
            "the same session again clears nothing"
        );
        let next = "11111111-2222-4333-8444-555555555555";
        r.print("a", &osc_session("working", next));
        assert_eq!(
            r.hub.take_decor_gone(),
            [("a".to_string(), DecorGone::SessionChanged)]
        );
        // The title goes empty: the agent left the tab.
        r.title("a", "");
        assert_eq!(
            r.hub.take_decor_gone(),
            [("a".to_string(), DecorGone::AgentLeft)]
        );
        assert!(r.hub.take_decor_gone().is_empty(), "taken once");
        // A closed tab's reports go with it (the window clears a closed tab itself).
        r.open("b", None);
        r.title("b", CLAUDE_TITLE);
        r.print("b", &osc_session("working", SID));
        r.print("b", &osc_session("working", next));
        r.hub.on_closed("b");
        assert!(r.hub.take_decor_gone().is_empty());
    }

    #[test]
    fn a_restored_tab_takes_its_session_from_the_resume_id() {
        let mut r = Rig::new();
        r.open("a", Some(ID));
        let a = tab_of(&r.hub, "a");
        assert_eq!(a.session.as_deref(), Some(ID));
        assert_eq!(a.agent.as_deref(), Some("claude"));
        // Only a UUID, and not Codex's marker.
        r.open("b", Some("abcdef12"));
        assert_eq!(tab_of(&r.hub, "b").session, None);
        r.open("c", Some(flare_agent::kinds::CODEX_RESUME));
        assert_eq!(tab_of(&r.hub, "c").session, None);
        // The tabs come in the order they opened.
        let order: Vec<String> = r.hub.send_tabs().into_iter().map(|t| t.tab).collect();
        assert_eq!(order, vec!["a", "b", "c"]);
    }

    /// The dictation picker names a tab as the strip does (2026-12-15 spec, 3.1).
    #[test]
    fn the_send_tabs_take_the_strips_names() {
        let mut r = Rig::new();
        r.open("a", Some(ID));
        r.open("b", None);
        let strip = vec![
            ("a".to_string(), "api - backend".to_string()),
            ("b".to_string(), String::new()),
        ];
        let tabs = r.hub.send_tabs_named(&strip);
        assert_eq!(tabs[0].label, "api - backend");
        assert_eq!(
            tabs[1].label,
            tab_of(&r.hub, "b").label,
            "an empty strip name keeps the folder's"
        );
    }

    /// Rule 1286: a tab started as a new blank Claude (`claude:new`) is a Claude tab from its first moment, holds no
    /// session until its hooks name one (the marker is not a session id), and, like a resume, is not new work (rule 38).
    #[test]
    fn a_new_blank_claude_is_claude_with_no_session_and_not_new_work() {
        let mut r = Rig::new();
        r.open("a", Some(flare_agent::kinds::CLAUDE_NEW));
        let a = tab_of(&r.hub, "a");
        assert_eq!(a.session, None);
        assert_eq!(a.agent.as_deref(), Some("claude"));
        assert_eq!(r.hub.claude_session("a"), None);
        assert!(r.hub.indicator().activity.is_touched("a"));
    }

    #[test]
    fn a_polled_claude_tab_names_its_agent_and_a_question_its_state() {
        let mut r = Rig::new();
        r.open("a", None);
        assert_eq!(tab_of(&r.hub, "a").agent, None);
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Claude));
        r.hub.drain_poll();
        r.print("a", &osc("question"));
        let a = tab_of(&r.hub, "a");
        assert_eq!(a.agent.as_deref(), Some("claude"));
        assert_eq!(a.state.as_deref(), Some("question"));
    }

    #[test]
    fn a_tab_in_several_sets_reports_question_then_failed_then_working_then_done() {
        // PT ledgerState order; the sets overlap (Background keeps working under a question).
        assert_eq!(state_word(true, false, true, false), Some("question"));
        assert_eq!(state_word(true, true, true, true), Some("question"));
        assert_eq!(state_word(false, true, true, false), Some("failed"));
        assert_eq!(state_word(false, true, false, true), Some("failed"));
        assert_eq!(state_word(false, false, true, true), Some("working"));
        assert_eq!(state_word(false, false, false, true), Some("done"));
        assert_eq!(state_word(false, false, false, false), None);
    }

    #[test]
    fn a_failed_turn_reports_failed_though_it_is_also_done() {
        let mut r = Rig::new();
        r.open("a", None);
        r.open("b", None);
        r.hub.set_looking(Some("b"), true);
        r.print("a", &osc("working"));
        r.print("a", &osc("failed"));
        r.pump_until("a failed", |h| h.indicator().failed_ids().contains("a"));
        assert_eq!(tab_of(&r.hub, "a").state.as_deref(), Some("failed"));
    }

    /// An agent that stopped is one of three ends, by its mark; one that asks, still works in the background, was looked
    /// at or runs hidden is none.
    #[test]
    fn ended_tabs_are_the_marks_and_never_a_tab_that_asks_works_or_is_hidden() {
        use EndKind::{Failed, Finished, Limit};
        let mut r = Rig::new();
        for id in [
            "front", "done", "limit", "error", "bare", "asks", "behind", "h",
        ] {
            r.open(id, None);
        }
        r.hub.on_hidden_tab("h");
        r.hub.set_looking(Some("front"), true);
        let rule = "\u{2500}".repeat(40);
        let screen = [
            "\u{273b} Churned for 8s \u{b7} done 7:49 \u{b7} 1 shell still running",
            rule.as_str(),
            "\u{276f} ",
            rule.as_str(),
        ];
        r.print("behind", &paint(&screen.map(str::to_string)));
        for id in ["done", "limit", "error", "bare", "asks", "behind", "h"] {
            r.ev(signal(id, "working"));
        }
        assert!(r.hub.ended_tabs().is_empty(), "all of them work");
        r.ev(signal("done", "done"));
        r.ev(signal("limit", "failed;kind=rate_limit"));
        r.ev(signal("error", "failed;kind=server_error"));
        r.ev(signal("bare", "failed"));
        r.ev(signal("asks", "done"));
        r.ev(signal("behind", "done"));
        r.ev(signal("h", "done"));
        let ends = |r: &Rig| r.hub.ended_tabs();
        let of = |id: &str, kind| (id.to_string(), kind);
        assert_eq!(
            ends(&r),
            [
                of("done", Finished),
                of("limit", Limit),
                of("error", Failed),
                of("bare", Failed),
                of("asks", Finished),
            ]
        );
        assert!(r.hub.working("behind"), "its shell still runs");
        assert!(r.hub.indicator().done_ids().contains("h"), "marked, hidden");
        // The question goes over the mark that stands.
        r.ev(signal("asks", "question"));
        assert!(r.hub.indicator().done_ids().contains("asks"));
        r.ev(signal("bare", "working"));
        r.hub.set_looking(Some("done"), true);
        r.hub.set_looking(Some("front"), true);
        assert_eq!(ends(&r), [of("limit", Limit), of("error", Failed)]);
    }

    #[test]
    fn the_neighbours_agent_signal_is_not_accepted() {
        let mut r = Rig::new();
        r.open("a", None);
        r.open("b", None);
        r.hub.set_looking(Some("b"), true);
        let other = ["pri", "sm"].concat();
        r.print(
            "a",
            format!("\x1b]777;{other}-agent;state=working\x07").as_bytes(),
        );
        r.print(
            "a",
            format!("\x1b]777;{other}-agent;state=done\x07").as_bytes(),
        );
        assert!(!r.hub.agent_here("a"));
        assert!(r.hub.indicator().working_ids().is_empty());
        assert!(r.hub.indicator().done_ids().is_empty());
    }

    #[test]
    fn a_claude_title_asks_the_poll_to_look() {
        let mut r = Rig::new();
        r.open("a", None);
        r.title("a", CLAUDE_TITLE);
        assert_eq!(r.rec.looks.get(), 1);
        r.advance(5_000);
        r.title("a", "✳ Claude Code ");
        r.title("a", CLAUDE_TITLE);
        assert_eq!(r.rec.looks.get(), 1);
    }

    #[test]
    fn a_hook_claim_asks_one_look_by_name_and_a_no_agent_answer_takes_it_back() {
        let mut r = Rig::new();
        r.open("a", None);
        // The poll already said "no agent" for this tab; a stray hook line then claims it.
        r.hub.queue_poll_answer("a", false, None);
        r.hub.drain_poll();
        r.rec.agains.borrow_mut().clear();
        let looks = r.rec.looks.get();
        r.print("a", &osc("question"));
        assert_eq!(*r.rec.agains.borrow(), vec!["a".to_string()]);
        assert_eq!(r.rec.looks.get(), looks + 1);
        // A second claim inside the gap asks for nothing more.
        r.print("a", &osc("working"));
        assert_eq!(r.rec.agains.borrow().len(), 1);
        assert_eq!(r.rec.looks.get(), looks + 1);
        // The one look answers "no agent" (forced, so it is sent though unchanged): the claim goes.
        r.hub.queue_poll_answer("a", false, None);
        r.hub.drain_poll();
        assert!(!r.hub.agent_here("a"));
        assert!(r.hub.indicator().question_ids().is_empty());
        assert!(r.hub.indicator().working_ids().is_empty());
    }

    #[test]
    fn a_wsl_tab_keeps_its_claim_because_no_one_asks_the_poll_about_it() {
        let mut r = Rig::new_with_wsl();
        r.open("a", None);
        wait("the shell id", || {
            r.host
                .borrow()
                .handle("a")
                .and_then(|h| h.shell_id())
                .is_some()
        });
        r.hub.queue_poll_answer("a", false, None);
        r.hub.drain_poll();
        r.rec.agains.borrow_mut().clear();
        let looks = r.rec.looks.get();
        r.print("a", &osc("question"));
        assert!(r.rec.agains.borrow().is_empty(), "no forced no for WSL");
        assert_eq!(r.rec.looks.get(), looks + 1);
        assert!(r.hub.agent_here("a"));
        assert!(!r.hub.indicator().question_ids().is_empty());
    }

    #[test]
    fn the_poll_arms_and_disarms_the_keys() {
        let mut r = Rig::new();
        r.open("a", None);
        assert_eq!(r.hub.armed("a"), None);
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Claude));
        r.hub.drain_poll();
        assert_eq!(r.hub.armed("a"), Some(AgentKind::Claude));
        // The prompt comes back: nothing runs in front of it.
        r.ev(HostEvent::Cwd {
            id: "a".into(),
            path: "C:\\proj".into(),
        });
        assert_eq!(r.hub.armed("a"), None);
        assert_eq!(*r.rec.agains.borrow(), vec!["a".to_string()]);
    }

    #[test]
    fn the_poll_has_said_its_first_word_once_an_answer_is_applied() {
        let mut r = Rig::new();
        r.open("a", None);
        assert!(!r.hub.polled("a"), "nothing was said yet");
        r.hub.queue_poll_answer("a", false, None);
        r.hub.drain_poll();
        assert!(r.hub.polled("a"), "a no-agent verdict is a word too");
        assert!(!r.hub.polled("b"), "another tab has heard nothing");
        r.hub.on_closed("a");
        assert!(!r.hub.polled("a"), "a closed tab is forgotten");
    }

    #[test]
    fn a_title_armed_agent_is_armed_before_the_poll_and_leaves_with_its_title() {
        let mut r = Rig::new();
        r.open("a", None);
        r.title("a", CLAUDE_TITLE);
        assert_eq!(r.hub.armed("a"), Some(AgentKind::Claude));
        assert!(r.off.borrow().is_empty());
        r.title("a", "");
        assert_eq!(r.hub.armed("a"), None);
        assert_eq!(*r.off.borrow(), vec!["a".to_string()]);
        // Asked about by name twice: once when the title claimed the tab (review #47), once when it left.
        assert_eq!(
            *r.rec.agains.borrow(),
            vec!["a".to_string(), "a".to_string()]
        );
    }

    #[test]
    fn a_resume_arms_at_start_and_the_first_no_agent_is_doubted() {
        let mut r = Rig::new();
        r.open("a", Some(ID));
        assert_eq!(r.hub.armed("a"), Some(AgentKind::Claude));
        r.hub.queue_poll_answer("a", false, None);
        r.hub.drain_poll();
        assert_eq!(r.hub.armed("a"), Some(AgentKind::Claude));
        assert_eq!(*r.rec.agains.borrow(), vec!["a".to_string()]);
        r.hub.queue_poll_answer("a", false, None);
        r.hub.drain_poll();
        assert_eq!(r.hub.armed("a"), None);
    }

    #[test]
    fn a_resume_is_not_new_work() {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", Some(ID));
        r.hub.set_looking(Some("front"), true);
        r.title("a", CLAUDE_TITLE);
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Claude));
        r.hub.drain_poll();
        r.advance(3_000);
        let ind = r.hub.indicator();
        assert!(ind.done_ids().is_empty());
        assert!(ind.question_ids().is_empty());
        assert!(ind.failed_ids().is_empty());
        let restores = r.lines("agent-restore");
        assert_eq!(restores.len(), 1);
        assert_eq!(restores[0].text("cwd"), Some("C:\\proj"));
    }

    #[test]
    fn a_resume_painting_its_startup_is_not_work_and_a_real_prompt_is() {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", Some(ID));
        r.open("b", None);
        r.hub.set_looking(Some("front"), true);
        // The real resume timeline in the background tab: the bare name, a loading spinner, then
        // the idle star, with the agent's paint (output) around each.
        r.title("a", "claude");
        r.ev(HostEvent::Output { id: "a".into() });
        r.advance(400);
        r.title("a", "\u{2802} Claude Code");
        r.ev(HostEvent::Output { id: "a".into() });
        r.advance(900);
        r.ev(HostEvent::Output { id: "a".into() });
        r.title("a", CLAUDE_TITLE);
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Claude));
        r.hub.drain_poll();
        r.advance(3_000);
        let ind = r.hub.indicator();
        assert!(
            !ind.working_ids().contains("a"),
            "a startup paint is not work"
        );
        assert!(ind.done_ids().is_empty(), "nothing finished");
        assert!(ind.question_ids().is_empty());
        assert!(ind.failed_ids().is_empty());
        // The control: the same shape of tab, one that really answered a prompt, does finish.
        r.print("b", &osc("working"));
        r.print("b", &osc("done"));
        r.pump_until("b done", |h| h.indicator().done_ids().contains("b"));
        assert!(!r.hub.indicator().done_ids().contains("a"));
    }

    #[test]
    fn typing_and_a_refit_shape_the_scoring() {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", None);
        r.hub.set_looking(Some("front"), true);
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Claude));
        r.hub.drain_poll();
        // Typed then output right behind it: an echo, not work.
        r.advance(10_000);
        r.ev(HostEvent::Typed { id: "a".into() });
        r.advance(100);
        r.ev(HostEvent::Output { id: "a".into() });
        r.advance(1_300);
        r.ev(HostEvent::Output { id: "a".into() });
        assert!(!r.hub.working("a"));
        // A refit, then output inside 800 ms: not work either.
        r.advance(5_000);
        r.ev(HostEvent::Resized { id: "a".into() });
        r.advance(100);
        r.ev(HostEvent::Output { id: "a".into() });
        r.advance(600);
        r.ev(HostEvent::Output { id: "a".into() });
        assert!(!r.hub.working("a"));
    }

    #[test]
    fn an_answer_key_clears_a_question_when_the_box_is_gone() {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", None);
        r.hub.set_looking(Some("front"), true);
        r.print("a", &paint(&box_rows()));
        r.print("a", &osc("question"));
        assert!(r.hub.indicator().question_ids().contains("a"));
        r.ev(HostEvent::AnswerKey {
            id: "a".into(),
            key: "\r".into(),
        });
        // The box is removed from the screen.
        r.print("a", b"\x1b[H\x1b[Jdone");
        r.advance(2_500);
        r.advance(100);
        assert!(!r.hub.indicator().question_ids().contains("a"));
    }

    #[test]
    fn a_plain_shell_cannot_forge_a_question_shown_post() {
        // Anything a program prints is on the screen: a shell tab that paints the question widget is not
        // Claude asking, so nothing reaches Sonara (audit L22).
        let mut r = Rig::new();
        r.open("a", None);
        r.print("a", &paint(&screens("run2-01-question-1")));
        r.advance(150);
        assert!(r.posts.lock().unwrap().is_empty());
        // A Codex tab asks nothing through AskUserQuestion either (its own form: rule 1980).
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Codex));
        r.hub.drain_poll();
        r.print("a", &paint(&screens("run2-02-right")));
        r.advance(150);
        assert!(r.posts.lock().unwrap().is_empty());
    }

    #[test]
    fn the_posts_of_many_questions_share_one_worker_thread() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_string_lossy().into_owned();
        let started = Arc::new(AtomicUsize::new(0));
        let post = threaded_post_counted(
            Arc::new(move |k| (k == "SONARA_HOME").then(|| home.clone())),
            Duration::from_millis(50),
            Arc::clone(&started),
        );
        for i in 0..40 {
            post(format!("tab-{i}"), ShownQuestion::Text("Pick?".into()));
        }
        assert_eq!(started.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_question_widget_is_posted_once_per_change_with_the_tab_token() {
        let mut r = Rig::new();
        r.open("a", None);
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Claude));
        r.hub.drain_poll();
        let token = r.host.borrow().manager().tab_token("a").expect("a token");
        r.print("a", &paint(&screens("run2-01-question-1")));
        r.advance(150);
        r.print("a", &paint(&screens("run2-02-right")));
        r.advance(150);
        // A redraw of the same question posts nothing.
        r.print("a", &paint(&screens("run2-02-right")));
        r.advance(150);
        let posts = r.posts.lock().unwrap().clone();
        assert_eq!(
            posts,
            vec![
                (token.clone(), ShownQuestion::Text("Pick a colour?".into())),
                (token, ShownQuestion::Text("Pick a size?".into())),
            ]
        );
        // A tab with no token posts nothing.
        r.open("b", None);
        r.hub
            .queue_poll_answer("b", true, Some(DetectedAgent::Claude));
        r.hub.drain_poll();
        r.no_token.borrow_mut().insert("b".into());
        r.print("b", &paint(&screens("run2-01-question-1")));
        r.advance(150);
        assert_eq!(r.posts.lock().unwrap().len(), 2);
    }

    /// A page of agy's question form as recorded from the real program (rule 1823).
    fn agy_page(name: &str) -> Vec<u8> {
        form_page("agy", name)
    }

    /// Question `n` of a form of three of Codex's.
    fn of_three(n: usize, text: &str) -> ShownQuestion {
        ShownQuestion::Numbered {
            index: n - 1,
            size: 3,
            text: text.into(),
        }
    }

    /// The same of Codex's (rule 1980).
    fn codex_page(name: &str) -> Vec<u8> {
        form_page("codex", name)
    }

    fn form_page(agent: &str, name: &str) -> Vec<u8> {
        paint(&form_rows(agent, name, 40))
    }

    fn form_rows(agent: &str, name: &str, rows: usize) -> Vec<String> {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../flare-term/tests/fixtures/{agent}_box/question-{name}.raw"
        ));
        let mut e = flare_term::emulator::Emulator::new(120, rows);
        e.feed(&std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())));
        e.release_sync();
        e.screen_rows()
    }

    /// Rule 1823: each page of agy's form is told to Sonara once, and again after going back, and nothing else of the
    /// hub hears its words.
    #[test]
    fn agys_question_is_posted_once_per_change_and_goes_to_sonara_only() {
        let mut r = Rig::new();
        r.open("a", None);
        r.hub.queue_poll_answer("a", true, Some(DetectedAgent::Agy));
        r.hub.drain_poll();
        let token = r.host.borrow().manager().tab_token("a").expect("a token");
        for page in ["1", "2", "2-own", "1-back", "2-own-back", "3-ticked"] {
            r.print("a", &agy_page(page));
            assert!(
                r.hub.next_due().is_some_and(|d| d <= r.clock.get() + 150),
                "{page}: a look is due"
            );
            r.advance(150);
            assert_eq!(r.hub.question_text("a"), None, "{page}");
            assert!(!r.hub.question_up("a"), "{page}");
            assert_eq!(r.hub.pending_question("a"), None, "{page}");
        }
        let service = "When the installer finds the search service already running from an earlier version, which of \
                       these steps should it take before it replaces the files on the disk?";
        let want: Vec<_> = [
            "Pick a colour?",
            service,
            "Pick a colour?",
            service,
            "Which days work for you?",
        ]
        .iter()
        .map(|q| (token.clone(), ShownQuestion::Text((*q).into())))
        .collect();
        assert_eq!(r.posts.lock().unwrap().clone(), want);
        // With agy's own report the tab asks, and still no words of the screen are given.
        r.print(
            "a",
            b"\x1b]7501;state=blocked:kind=question:app=antigravity\x07",
        );
        r.advance(150);
        assert!(r.hub.question_up("a"));
        assert_eq!(r.hub.question_text("a"), None);
        let given = r.hub.pending_question("a").expect("a question").to_string();
        assert!(!given.contains("Which days"), "{given}");
        assert_eq!(r.posts.lock().unwrap().len(), 5, "no second post");
        // The same question asked again after the form went is a new one.
        r.print("a", &agy_page("done"));
        r.advance(150);
        r.print("a", &agy_page("3-ticked"));
        r.advance(150);
        assert_eq!(r.posts.lock().unwrap().len(), 6);
        // The tab closed: nothing waits for it.
        r.print("a", &agy_page("1"));
        r.hub.on_closed("a");
        assert!(r.hub.form_watches.is_empty());
    }

    /// Rule 1823: the reader goes by the agent the tab runs, never by what the screen shows.
    #[test]
    fn agys_form_counts_in_an_agy_tab_only_and_claudes_form_not_there() {
        let mut r = Rig::new();
        r.open("a", None);
        for kind in [
            None,
            Some(DetectedAgent::Codex),
            Some(DetectedAgent::Claude),
            Some(DetectedAgent::Other),
        ] {
            r.hub.queue_poll_answer("a", kind.is_some(), kind);
            r.hub.drain_poll();
            r.print("a", &agy_page("1"));
            r.advance(150);
            assert!(r.posts.lock().unwrap().is_empty(), "{kind:?}");
        }
        r.open("b", None);
        r.hub.queue_poll_answer("b", true, Some(DetectedAgent::Agy));
        r.hub.drain_poll();
        r.print("b", &paint(&screens("run2-01-question-1")));
        r.advance(150);
        assert!(r.posts.lock().unwrap().is_empty(), "a form of Claude's");
        // agy left before the look: its last page is not read.
        r.print("b", &agy_page("1"));
        r.hub.queue_poll_answer("b", false, None);
        r.hub.drain_poll();
        r.advance(150);
        assert!(r.posts.lock().unwrap().is_empty(), "agy is gone");
        assert!(r.hub.form_watches.is_empty());
        // A hidden session's question is its opener's (rule 1304).
        r.open("h", None);
        r.hub.on_hidden_tab("h");
        r.hub.queue_poll_answer("h", true, Some(DetectedAgent::Agy));
        r.hub.drain_poll();
        r.print("h", &agy_page("1"));
        r.advance(150);
        assert!(r.posts.lock().unwrap().is_empty(), "a hidden session");
        // A remote tab's screen is the host's: it is not read here, whatever kind it is known as.
        r.open("r", None);
        r.hub.queue_poll_answer("r", true, Some(DetectedAgent::Agy));
        r.hub.drain_poll();
        assert!(r.hub.form_reader("r").is_some());
        r.hub.on_remote_tab("r");
        assert!(r.hub.form_reader("r").is_some());
        r.print("r", &agy_page("1"));
        r.advance(150);
        assert!(r.posts.lock().unwrap().is_empty(), "a remote tab");
    }

    /// Rule 1980: each page of Codex's form is told to Sonara once, and again after going back, and nothing else of the
    /// hub hears its words.
    #[test]
    fn codexs_question_is_posted_once_per_change_and_goes_to_sonara_only() {
        let mut r = Rig::new();
        r.open("a", None);
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Codex));
        r.hub.drain_poll();
        let token = r.host.borrow().manager().tab_token("a").expect("a token");
        let pages = [
            "1",
            "1-none",
            "1-notes",
            "2",
            "2-down",
            "1-noted",
            "3",
            // The page that asks about the unanswered ones is no question: the one gone back to is told again.
            "unanswered",
            "2-own",
            "3-none-left",
        ];
        for page in pages {
            r.print("a", &codex_page(page));
            assert!(
                r.hub.next_due().is_some_and(|d| d <= r.clock.get() + 150),
                "{page}: a look is due"
            );
            r.advance(150);
            assert_eq!(r.hub.question_text("a"), None, "{page}");
            assert!(!r.hub.question_up("a"), "{page}");
            assert_eq!(r.hub.pending_question("a"), None, "{page}");
        }
        let service = "When the installer finds the search service already running from an earlier version, which of \
                       these steps should it take before it replaces the files on the disk?";
        let list = "Two ways are open: 1. Rebuild it. 2. Patch it. Which one do you want?";
        let want: Vec<_> = [
            (1, "Pick a colour?"),
            (2, service),
            (1, "Pick a colour?"),
            (3, list),
            (2, service),
            (3, list),
        ]
        .iter()
        .map(|(n, q)| (token.clone(), of_three(*n, q)))
        .collect();
        assert_eq!(r.posts.lock().unwrap().clone(), want);
        // With Codex's own report the tab asks, and still no words of the screen are given.
        r.print("a", b"\x1b]7501;state=blocked:app=codex:kind=question\x07");
        r.advance(150);
        assert!(r.hub.question_up("a"));
        assert_eq!(r.hub.question_text("a"), None);
        assert_eq!(r.posts.lock().unwrap().len(), 6, "no second post");
        // The same question asked again after the form went is a new one.
        r.print("a", &codex_page("done"));
        r.advance(150);
        r.print("a", &codex_page("3"));
        r.advance(150);
        assert_eq!(r.posts.lock().unwrap().len(), 7);
        // The tab closed: nothing waits for it.
        r.print("a", &codex_page("1"));
        r.hub.on_closed("a");
        assert!(r.hub.form_watches.is_empty());
    }

    /// Rule 1980: once Sonara follows a set it reads only the questions it is told of, so a question in pages after one
    /// that fits must be told too, by its number. A later page of it is no other question.
    #[test]
    fn codexs_paged_questions_are_each_posted_once_with_their_number() {
        let mut r = Rig::new();
        r.open("a", None);
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Codex));
        r.hub.drain_poll();
        let paged = |q: usize, page: usize, words: &str| {
            let mut rows = form_rows("codex", "paged-rows6", 6);
            let at = rows.iter().position(|r| r.starts_with("  Question 1/1"));
            rows[at.expect("a header")] =
                format!("  Question {q}/3 (2 unanswered) · page {page}/2 (alt+pgup/alt+pgdn)");
            let at = rows.iter().position(|r| r.starts_with("  When the"));
            rows[at.expect("its words")] = format!("  {words}");
            paint(&rows)
        };
        let start = "When the installer finds the search service already running,";
        let end = "which of these steps should it take?";
        for page in [
            codex_page("1"),
            paged(2, 1, start),
            paged(2, 2, end),
            paged(2, 1, start),
            // Too few words on page 1 to know it by.
            paged(3, 1, "Two ways are open:"),
            paged(3, 2, end),
            // The tab is taller now: its words are told too.
            codex_page("3"),
            paged(3, 2, end),
            codex_page("3"),
        ] {
            r.print("a", &page);
            r.advance(150);
        }
        let said: Vec<_> = r
            .posts
            .lock()
            .unwrap()
            .iter()
            .map(|p| p.1.clone())
            .collect();
        let list = "Two ways are open: 1. Rebuild it. 2. Patch it. Which one do you want?";
        let want = [(1, "Pick a colour?"), (2, start), (3, ""), (3, list)];
        assert_eq!(said, want.map(|(n, q)| of_three(n, q)));
    }

    /// Rule 1980: the reader goes by the agent the tab runs, never by what the screen shows.
    #[test]
    fn codexs_form_counts_in_a_codex_tab_only_and_no_other_form_there() {
        let mut r = Rig::new();
        r.open("a", None);
        for kind in [
            None,
            Some(DetectedAgent::Claude),
            Some(DetectedAgent::Agy),
            Some(DetectedAgent::Other),
        ] {
            r.hub.queue_poll_answer("a", kind.is_some(), kind);
            r.hub.drain_poll();
            r.print("a", &codex_page("1"));
            r.advance(150);
            assert!(r.posts.lock().unwrap().is_empty(), "{kind:?}");
        }
        r.open("b", None);
        r.hub
            .queue_poll_answer("b", true, Some(DetectedAgent::Codex));
        r.hub.drain_poll();
        r.print("b", &agy_page("1"));
        r.advance(150);
        r.print("b", &paint(&screens("run2-01-question-1")));
        r.advance(150);
        assert!(r.posts.lock().unwrap().is_empty(), "another agent's form");
        // Codex left before the look: its last page is not read.
        r.print("b", &codex_page("1"));
        r.hub.queue_poll_answer("b", false, None);
        r.hub.drain_poll();
        r.advance(150);
        assert!(r.posts.lock().unwrap().is_empty(), "Codex is gone");
        assert!(r.hub.form_watches.is_empty());
        // Another agent took the tab before the look: what is drawn next is read as that one's.
        r.open("c", None);
        r.hub.queue_poll_answer("c", true, Some(DetectedAgent::Agy));
        r.hub.drain_poll();
        r.print("c", &agy_page("1"));
        r.hub
            .queue_poll_answer("c", true, Some(DetectedAgent::Codex));
        r.hub.drain_poll();
        r.print("c", &codex_page("3"));
        r.advance(150);
        let said = r.posts.lock().unwrap().split_off(0);
        let words = "Two ways are open: 1. Rebuild it. 2. Patch it. Which one do you want?";
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!(said[0].1, of_three(3, words));
        // A hidden session's question is its opener's (rule 1304).
        r.open("h", None);
        r.hub.on_hidden_tab("h");
        r.hub
            .queue_poll_answer("h", true, Some(DetectedAgent::Codex));
        r.hub.drain_poll();
        r.print("h", &codex_page("1"));
        r.advance(150);
        assert!(r.posts.lock().unwrap().is_empty(), "a hidden session");
        // A remote tab's screen is the host's: it is not read here, whatever kind it is known as.
        r.open("r", None);
        r.hub
            .queue_poll_answer("r", true, Some(DetectedAgent::Codex));
        r.hub.drain_poll();
        r.hub.on_remote_tab("r");
        assert!(r.hub.form_reader("r").is_some());
        r.print("r", &codex_page("1"));
        r.advance(150);
        assert!(r.posts.lock().unwrap().is_empty(), "a remote tab");
    }

    #[test]
    fn under_e2e_the_sonara_env_names_only_the_sandbox_home() {
        let real = |k: &str| match k {
            "SONARA_HOME" => Some("C:\\sandbox".to_string()),
            "LOCALAPPDATA" => Some("C:\\owner".to_string()),
            _ => None,
        };
        // The sandbox home is read, so the post reaches the test's Sonara stand-in.
        let read = e2e_sonara_env(real);
        assert_eq!(
            flare_agent::sonara::sonara_home(&read),
            Some(std::path::PathBuf::from("C:\\sandbox"))
        );
        // With no sandbox home nothing falls back to the owner's %LOCALAPPDATA%\Sonara.
        let owner_only = |k: &str| (k == "LOCALAPPDATA").then(|| "C:\\owner".to_string());
        let read = e2e_sonara_env(owner_only);
        assert_eq!(flare_agent::sonara::sonara_home(&read), None);
    }

    #[test]
    fn sonara_is_never_called_on_the_ui_thread() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(
            dir.path().join("runtime.json"),
            format!(
                "{{\"http_port\":{port},\"token\":\"tok\",\"pid\":{}}}",
                std::process::id()
            ),
        )
        .unwrap();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (body_tx, body_rx) = mpsc::channel::<String>();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            // Bounded: a post that never comes fails the test instead of hanging it.
            let end = Instant::now() + Duration::from_secs(10);
            let mut s = loop {
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < end =>
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(e) => panic!("no post came: {e}"),
                }
            };
            s.set_nonblocking(false).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut data = Vec::new();
            let mut buf = [0u8; 1024];
            while !String::from_utf8_lossy(&data).contains("\"text\"") {
                let n = s.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                data.extend_from_slice(&buf[..n]);
            }
            body_tx
                .send(String::from_utf8_lossy(&data).to_string())
                .ok();
            // The server stays silent until the test says so.
            release_rx.recv().ok();
            let _ =
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        });
        let home = dir.path().to_string_lossy().into_owned();
        let post = threaded_post(
            Arc::new(move |k| (k == "SONARA_HOME").then(|| home.clone())),
            Duration::from_secs(5),
        );
        let t = Instant::now();
        post("tab-token".into(), ShownQuestion::Text("Pick?".into()));
        assert!(
            t.elapsed() < Duration::from_millis(500),
            "the post waited for the server"
        );
        let got = body_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(got.contains("tab-token") && got.contains("Pick?"));
        release_tx.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn saved_agent_is_present_and_resumable_only() {
        let mut r = Rig::new();
        r.open("c", None);
        r.open("x", None);
        r.open("o", None);
        r.open("n", None);
        r.hub
            .queue_poll_answer("c", true, Some(DetectedAgent::Claude));
        r.hub
            .queue_poll_answer("x", true, Some(DetectedAgent::Codex));
        r.hub
            .queue_poll_answer("o", true, Some(DetectedAgent::Other));
        r.hub.drain_poll();
        assert_eq!(r.hub.saved_agent("c"), Some(AgentKind::Claude));
        assert_eq!(r.hub.saved_agent("x"), Some(AgentKind::Codex));
        assert_eq!(r.hub.saved_agent("o"), None);
        assert_eq!(r.hub.saved_agent("n"), None);
        assert_eq!(r.hub.agent_kind("o"), Some(DetectedAgent::Other));
    }

    #[test]
    fn the_attention_count_follows_the_switches() {
        let mut r = Rig::new();
        r.open("front", None);
        for id in ["d", "q", "f"] {
            r.open(id, None);
        }
        r.hub.set_looking(Some("front"), true);
        r.print("d", &osc("working"));
        r.print("d", &osc("done"));
        r.print("q", &osc("working"));
        r.print("q", &osc("question"));
        r.print("f", &osc("working"));
        r.print("f", &osc("failed"));
        r.pump_until("three marks", |h| {
            let i = h.indicator();
            i.done_ids().contains("d")
                && i.question_ids().contains("q")
                && i.failed_ids().contains("f")
        });
        assert_eq!(r.hub.attention(&sw()).count, 3);
        let mut off = sw();
        off.done_on = false;
        assert_eq!(r.hub.attention(&off).count, 2);
        assert!(r.hub.attention(&sw()).question);
    }

    #[test]
    fn diagnostics_get_the_four_kinds_and_no_text() {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", None);
        r.hub.set_looking(Some("front"), true);
        r.title("a", "✳ SECRET-TITLE-TEXT");
        r.print("a", &paint(&["SECRET-SCREEN-TEXT".to_string()]));
        r.print("a", &osc("working"));
        r.print("a", &osc("done"));
        r.pump_until("done", |h| h.indicator().done_ids().contains("a"));
        r.advance(100);
        let all = r.sink.lines();
        for k in ["agent-hook", "agent-title", "agent-mark"] {
            assert!(all.iter().any(|l| l.k == k), "no {k} line in {all:?}");
        }
        let text = format!("{all:?}");
        assert!(!text.contains("SECRET"), "text leaked: {text}");
        let marks = r.lines("agent-mark");
        assert!(marks.iter().all(|m| m.text("why").is_some()));
        assert!(
            marks
                .iter()
                .all(|m| matches!(m.get("why"), Some(DiagValue::Str(_))))
        );
    }

    #[test]
    fn a_closed_tab_leaves_nothing() {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", None);
        r.hub.set_looking(Some("front"), true);
        r.print("a", &osc("working"));
        r.print("a", &osc("done"));
        r.pump_until("done", |h| h.indicator().done_ids().contains("a"));
        r.hub.on_closed("a");
        r.host.borrow_mut().kill("a");
        let i = r.hub.indicator();
        assert!(i.done_ids().is_empty() && i.agent_ids().is_empty());
        assert!(r.hub.arms.is_empty() || !r.hub.arms.contains_key("a"));
        assert!(!r.hub.watches.contains_key("a"));
        assert_eq!(i.activity.output_clocks(), 0);
        // A late poll answer for the closed tab is dropped.
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Claude));
        r.hub.drain_poll();
        assert!(!r.hub.agent_here("a"));
        r.advance(120_000);
        assert_eq!(r.hub.next_due(), None);
    }

    #[test]
    fn an_output_flood_costs_one_pass_per_batch() {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", None);
        r.hub.set_looking(Some("front"), true);
        r.print("a", &osc("working"));
        r.pump_until("hooked", |h| h.indicator().is_hooked("a"));
        let before = r.handle_calls.get();
        let flood: Vec<HostEvent> = (0..10_000)
            .map(|_| HostEvent::Output { id: "a".into() })
            .collect();
        r.hub.on_host_events(&flood);
        assert_eq!(
            r.handle_calls.get(),
            before,
            "the screen of a hooked session was read"
        );
    }

    #[test]
    fn the_poll_worker_is_stopped_with_the_hub() {
        let mut r = Rig::new();
        r.hub.start_poll(PollSource::Fake(Box::new(|| PollDeps {
            pids: Box::new(Vec::new),
            ticks: Box::new(|| 0),
            query: Box::new(|_| Some(Vec::new())),
            now: Box::new(|| 0),
            failing: None,
        })));
        let t = Instant::now();
        drop(r.hub);
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn agent_view_is_the_arm_state_not_the_indicator() {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", None);
        r.hub.set_looking(Some("front"), true);
        r.print("a", &osc("working"));
        r.pump_until("hooked", |h| h.agent_here("a"));
        assert!(r.hub.agent_here("a"));
        assert_eq!(r.hub.armed("a"), None);
        r.title("a", CLAUDE_TITLE);
        assert_eq!(r.hub.armed("a"), Some(AgentKind::Claude));
    }

    #[test]
    fn started_asks_for_a_warm_look() {
        let mut r = Rig::new();
        r.open("a", None);
        r.ev(HostEvent::Started { id: "a".into() });
        assert_eq!(*r.rec.soons.borrow(), vec![300]);
    }

    /// Rule 289: a remote tab's attach shows the host's screen (a snapshot, here with a question box on it) and what it
    /// missed (a catch-up whose signals were taken out): neither raises Finished or Question, nothing is posted, and the
    /// poll is never asked about the tab. Live output still marks it.
    #[test]
    fn a_remote_tabs_replay_raises_no_mark_and_live_output_does() {
        let mut r = Rig::new();
        r.open("b", None);
        r.open_remote("r");
        r.hub.set_looking(Some("b"), true);
        r.title("r", CLAUDE_TITLE);
        assert!(r.hub.is_remote("r") && r.hub.poll_blind("r"));
        let shot = [
            &b"\x1b[H\x1b[2J\x1b[3J"[..],
            box_rows().join("\r\n").as_bytes(),
        ]
        .concat();
        r.push_remote(&flare_term::remote_pty::plain_snapshot(&shot));
        let mut strip = flare_term::remote_pty::SignalStrip::new();
        let caught = strip.feed(&[osc("working"), osc("done")].concat(), true);
        r.push_remote(&[caught, b"caught up".to_vec()].concat());
        for _ in 0..40 {
            r.advance(250);
            r.pump();
        }
        assert!(r.hub.indicator().done_ids().is_empty(), "no Finished");
        assert!(r.hub.question_tabs().is_empty(), "no Question");
        assert!(!r.hub.question_up("r"));
        assert!(r.posts.lock().unwrap().is_empty(), "nothing posted");
        assert!(!r.rec.agains.borrow().iter().any(|t| t == "r"));
        r.push_remote(&osc("working"));
        r.pump_until("r working", |h| h.working("r"));
        r.hub.on_closed("r");
        assert!(!r.hub.is_remote("r"));
    }

    /// Rule 294: a remote tab's host status gives it the work and question marks, the question's words and the session;
    /// the end of its work is this viewer's own Finished mark, raised once, and the same status read again after a
    /// reconnect raises nothing. A local tab takes no host status.
    #[test]
    fn a_remote_tabs_host_status_marks_it_and_a_reconnect_raises_nothing_twice() {
        use flare_term::remote_pty::HostStatus;
        const SID: &str = "44444444-4444-4444-8444-444444444444";
        let st = |state: &str, question: Option<&str>| HostStatus {
            state: state.into(),
            agent: Some("claude".into()),
            session: Some(SID.into()),
            question: question.map(str::to_string),
            permission: None,
            failed: None,
            host_sized: false,
            folder: None,
            context: None,
            compact: false,
            asks: None,
        };
        let mut r = Rig::new();
        r.open("b", None);
        r.open_remote("r");
        r.hub.set_looking(Some("b"), true);
        r.hub.on_remote_status("r", &st("working", None));
        assert!(r.hub.working("r") && r.hub.agent_here("r"));
        assert_eq!(r.hub.claude_session("r"), Some(SID));
        assert_eq!(r.hub.working_count(), 1);
        r.hub
            .on_remote_status("r", &st("question", Some("Overwrite main.rs?")));
        assert_eq!(r.hub.question_tabs(), ["r"]);
        assert_eq!(
            r.hub.question_text("r").as_deref(),
            Some("Overwrite main.rs?")
        );
        r.hub.on_remote_status("r", &st("working", None));
        assert_eq!(r.hub.question_text("r"), None);
        r.hub.on_remote_status("r", &st("done", None));
        assert!(r.hub.indicator().done_ids().contains("r"));
        assert!(!r.hub.working("r"));
        // The person looks at it here: the mark goes. The link drops and attaches again and the host still says done.
        r.hub.set_looking(Some("r"), true);
        r.hub.set_looking(Some("b"), true);
        assert!(!r.hub.indicator().done_ids().contains("r"));
        r.hub.on_remote_status("r", &st("done", None));
        assert!(
            !r.hub.indicator().done_ids().contains("r"),
            "a reconnect does not raise done again"
        );
        // A local tab is the hub's own business.
        r.hub.on_remote_status("b", &st("working", None));
        assert!(!r.hub.working("b"));
    }

    /// Rule 1390: the host's named agent is the tab's whatever the state word: an idle Claude after a reconnect wears its
    /// icon and arms Flare's prompt keys, a title that names no agent leaves it armed, the same status read again
    /// changes nothing, a Codex named later replaces it, and no agent named takes it all away once. A tab restored from
    /// `tabs.json` wears the saved agent until its host speaks, never armed by it.
    #[test]
    fn a_remote_tabs_host_agent_drives_its_icon_and_keys_whatever_the_state() {
        use flare_term::remote_pty::HostStatus;
        let st = |state: &str, agent: Option<&str>| HostStatus {
            state: state.into(),
            agent: agent.map(str::to_string),
            session: None,
            question: None,
            permission: None,
            failed: None,
            host_sized: false,
            folder: None,
            context: None,
            compact: false,
            asks: None,
        };
        let mut r = Rig::new();
        r.open("b", None);
        r.open_remote("r");
        let _ = r.hub.take_changed();
        r.hub.on_remote_status("r", &st("idle", Some("claude")));
        assert!(r.hub.take_changed(), "a new agent is a change to draw");
        assert!(r.hub.agent_here("r"));
        assert_eq!(r.hub.agent_kind("r"), Some(DetectedAgent::Claude));
        assert_eq!(r.hub.armed("r"), Some(AgentKind::Claude));
        assert!(!r.hub.working("r"));
        assert_eq!(r.hub.saved_agent("r"), Some(AgentKind::Claude));
        // Read again (every 1.5 s, or after a reconnect): nothing moves, nothing is said gone.
        let _ = r.hub.take_decor_gone();
        r.hub.on_remote_status("r", &st("idle", Some("claude")));
        assert!(!r.hub.take_changed());
        assert!(r.hub.take_decor_gone().is_empty());
        // A live title that names no agent leaves the host's arm alone.
        r.ev(HostEvent::Title {
            id: "r".into(),
            text: "zsh".into(),
        });
        assert_eq!(r.hub.armed("r"), Some(AgentKind::Claude));
        r.hub.on_remote_status("r", &st("idle", Some("codex")));
        assert!(r.hub.take_changed());
        assert_eq!(r.hub.agent_kind("r"), Some(DetectedAgent::Codex));
        assert_eq!(r.hub.armed("r"), Some(AgentKind::Codex));
        // Working with no agent named keeps what the tab has.
        r.hub.on_remote_status("r", &st("working", None));
        assert!(r.hub.agent_here("r") && r.hub.working("r"));
        // The agent quit on the host: the icon and the keys go, once.
        let _ = r.hub.take_decor_gone();
        r.hub.on_remote_status("r", &st("idle", None));
        assert!(r.hub.take_changed());
        assert!(!r.hub.agent_here("r"));
        assert_eq!(r.hub.agent_kind("r"), None);
        assert_eq!(r.hub.armed("r"), None);
        assert_eq!(r.hub.take_decor_gone().len(), 1);
        r.hub.on_remote_status("r", &st("idle", None));
        assert!(!r.hub.take_changed());
        assert!(r.hub.take_decor_gone().is_empty());
        // A restored remote tab wears its saved agent before the host speaks, unarmed; a local tab takes no seed.
        r.open_remote("s");
        r.hub.seed_remote_agent("s", DetectedAgent::Claude);
        assert_eq!(r.hub.agent_kind("s"), Some(DetectedAgent::Claude));
        assert_eq!(r.hub.armed("s"), None, "the seed is for the icon only");
        assert_eq!(r.hub.remote_agent("s"), None);
        r.hub.on_remote_status("s", &st("idle", None));
        assert_eq!(r.hub.agent_kind("s"), None, "the host corrects the seed");
        r.hub.seed_remote_agent("b", DetectedAgent::Claude);
        assert_eq!(r.hub.agent_kind("b"), None);
    }

    /// Rule 298: an answer key here reads the mirrored box gone and takes the question down while the host's last word
    /// is still `question`. The host's next question (new words, no `working` seen between) raises the mark again.
    #[test]
    fn a_remote_question_answered_here_is_raised_again_by_the_hosts_next_question() {
        use flare_term::remote_pty::HostStatus;
        let st = |question: &str| HostStatus {
            state: "question".into(),
            agent: Some("claude".into()),
            session: None,
            question: Some(question.into()),
            permission: None,
            failed: None,
            host_sized: false,
            folder: None,
            context: None,
            compact: false,
            asks: None,
        };
        let mut r = Rig::new();
        r.open("b", None);
        r.open_remote("r");
        r.hub.set_looking(Some("b"), true);
        r.hub.on_remote_status("r", &st("Allow the edit?"));
        assert_eq!(r.hub.question_tabs(), ["r"]);
        r.push_remote(&paint(&box_rows()));
        r.ev(HostEvent::AnswerKey {
            id: "r".into(),
            key: "\r".into(),
        });
        r.push_remote(b"\x1b[H\x1b[Jok");
        r.advance(2_500);
        r.advance(100);
        assert!(
            r.hub.question_tabs().is_empty(),
            "the answer key took the question down here"
        );
        r.hub.on_remote_status("r", &st("Allow the command?"));
        assert_eq!(
            r.hub.question_tabs(),
            ["r"],
            "the host's next question is shown"
        );
        assert_eq!(
            r.hub.question_text("r").as_deref(),
            Some("Allow the command?")
        );
    }

    /// Rule 1814 (issue #393): a permission prompt on the host while a subagent goes on working. The log of 2026-12-14
    /// replayed: each live `working` took the question down here, and the host, still at `question`, said nothing new.
    /// The question now stands until the host's word changes. A host that never answered its status holds nothing.
    #[test]
    fn a_remote_question_stands_under_live_work_until_the_hosts_word_changes() {
        let drain = |r: &mut Rig| {
            for _ in 0..4 {
                r.advance(100);
                r.pump();
            }
        };
        let mut r = Rig::new();
        r.open("b", None);
        r.open_remote("r");
        r.hub.set_looking(Some("b"), true);
        // No status heard yet (an older host): work clears the question, as before.
        r.push_remote(&osc("question"));
        r.pump_until("the question", |h| h.question_tabs() == ["r"]);
        r.push_remote(&osc("working"));
        r.pump_until("the work", |h| h.working("r"));
        assert!(r.hub.question_tabs().is_empty());

        r.hub.on_remote_status("r", &host_status("working", None));
        r.push_remote(&osc("question"));
        r.pump_until("the question", |h| h.question_tabs() == ["r"]);
        r.push_remote(&osc("working"));
        drain(&mut r);
        assert_eq!(r.hub.question_tabs(), ["r"], "a subagent's hook, 42 ms on");
        r.hub.on_remote_status("r", &host_status("question", None));
        r.push_remote(&osc("working"));
        drain(&mut r);
        assert_eq!(r.hub.question_tabs(), ["r"], "and after the host's word");
        assert!(!r.hub.working("r"));
        assert!(!r.hub.remote_out_of_step("r"));
        r.hub.on_remote_status("r", &host_status("working", None));
        assert!(r.hub.question_tabs().is_empty() && r.hub.working("r"));
    }

    /// Rule 2043: after a restart the host's word and the restored title come 30 ms apart, and the title is no end of the
    /// work: the tab stays at work, with no Finished mark, until the host says something else.
    #[test]
    fn a_restored_title_does_not_end_the_work_the_host_reports() {
        let mut r = Rig::new();
        r.open("b", None);
        r.open_remote("r");
        r.hub.set_looking(Some("b"), true);
        r.hub.on_remote_status("r", &host_status("working", None));
        r.push_remote(b"\x1b]0;claude\x07");
        r.push_remote("\x1b]0;\u{2733} Claude Code\x07".as_bytes());
        for _ in 0..4 {
            r.advance(100);
            r.pump();
        }
        assert!(r.hub.working("r"));
        assert!(!r.hub.indicator().done_ids().contains("r"));
        r.hub.on_remote_status("r", &host_status("done", None));
        assert!(!r.hub.working("r"));
        assert!(r.hub.indicator().done_ids().contains("r"));
    }

    /// Rule 1814: a question mark that differs from the host's last word is put right by that word said twice, never by
    /// one poll that may be old; a tab that came back in step in between starts the count again.
    #[test]
    fn a_question_mark_out_of_step_is_put_right_by_the_hosts_second_equal_word() {
        let mut r = Rig::new();
        r.open("b", None);
        r.open_remote("r");
        r.hub.set_looking(Some("b"), true);
        assert!(!r.hub.remote_out_of_step("r"), "no word yet");
        let asks = |r: &mut Rig| {
            r.push_remote(&osc("question"));
            r.pump_until("the question", |h| h.question_tabs() == ["r"]);
        };
        let answer = |r: &mut Rig| {
            r.ev(HostEvent::AnswerKey {
                id: "r".into(),
                key: "\r".into(),
            });
            r.advance(300);
            assert!(r.hub.question_tabs().is_empty(), "answered here");
        };
        // Raised live and answered on the host between two polls: the host says `working` all along.
        let work = host_status("working", None);
        r.hub.on_remote_status("r", &work);
        asks(&mut r);
        assert!(r.hub.remote_out_of_step("r"));
        r.hub.on_remote_status("r", &work);
        assert_eq!(r.hub.question_tabs(), ["r"], "one poll may be old");
        // Back in step by a key here, then asked again: the first word heard before does not count.
        answer(&mut r);
        assert!(!r.hub.remote_out_of_step("r"));
        asks(&mut r);
        r.hub.on_remote_status("r", &work);
        assert_eq!(r.hub.question_tabs(), ["r"], "counted from the start");
        r.hub.on_remote_status("r", &work);
        assert!(r.hub.question_tabs().is_empty() && r.hub.working("r"));
        // A key here took it down and the host still asks the same.
        let ask = host_status("question", None);
        r.hub.on_remote_status("r", &ask);
        answer(&mut r);
        assert!(r.hub.remote_out_of_step("r"));
        r.hub.on_remote_status("r", &ask);
        assert!(r.hub.question_tabs().is_empty(), "one poll may be old");
        r.hub.on_remote_status("r", &ask);
        assert_eq!(r.hub.question_tabs(), ["r"]);
        assert!(!r.hub.remote_out_of_step("r"));
        // A silent machine has no last word.
        r.hub.on_remote_silent("r");
        assert!(!r.hub.remote_out_of_step("r"));
    }

    fn host_status(state: &str, question: Option<&str>) -> flare_term::remote_pty::HostStatus {
        flare_term::remote_pty::HostStatus {
            state: state.into(),
            agent: Some("claude".into()),
            session: None,
            question: question.map(str::to_string),
            permission: None,
            failed: None,
            host_sized: false,
            folder: None,
            context: None,
            compact: false,
            asks: None,
        }
    }

    fn signal(id: &str, state: &str) -> HostEvent {
        HostEvent::Osc777 {
            id: id.into(),
            data: format!("flare-agent;state={state}"),
        }
    }

    fn perm_report(cmd: &str) -> crate::pending_question::HookQuestion {
        crate::pending_question::HookQuestion::from_params(
            &serde_json::json!({"kind": "permission", "tool": "Bash", "detail": cmd}),
        )
        .expect("report")
    }

    /// Issue #61: a tab's listed state takes the wall time of its change, and the same word again keeps it.
    #[test]
    fn the_listed_state_keeps_the_time_it_last_changed() {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", None);
        r.hub.set_looking(Some("front"), true);
        assert_eq!(r.hub.listed_state("a"), Some(("none", WALL)));
        r.wall.set(WALL + 1);
        r.ev(signal("a", "working"));
        assert_eq!(r.hub.listed_state("a"), Some(("working", WALL + 1)));
        r.wall.set(WALL + 2);
        r.ev(signal("a", "working"));
        assert_eq!(r.hub.listed_state("a"), Some(("working", WALL + 1)));
        r.wall.set(WALL + 3);
        r.ev(signal("a", "question"));
        assert_eq!(r.hub.listed_state("a"), Some(("question", WALL + 3)));
        r.wall.set(WALL + 4);
        r.ev(signal("a", "done"));
        assert_eq!(r.hub.listed_state("a"), Some(("finished", WALL + 4)));
        // Looked at: the mark goes, and that is a change too.
        r.wall.set(WALL + 5);
        r.hub.set_looking(Some("a"), true);
        assert_eq!(r.hub.listed_state("a"), Some(("idle", WALL + 5)));
        r.wall.set(WALL + 6);
        r.hub.set_looking(Some("front"), true);
        assert_eq!(r.hub.listed_state("a"), Some(("idle", WALL + 5)));
        assert_eq!(r.hub.listed_state("front"), Some(("none", WALL)));
    }

    #[test]
    fn a_failed_turn_and_a_plain_shell_have_their_own_words() {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", None);
        r.hub.set_looking(Some("front"), true);
        r.wall.set(WALL + 1);
        r.print("front", b"just a shell\r\n");
        assert_eq!(r.hub.listed_state("front"), Some(("none", WALL)));
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Codex));
        r.hub.drain_poll();
        assert_eq!(r.hub.listed_state("a"), Some(("idle", WALL + 1)));
        r.wall.set(WALL + 2);
        r.hub.queue_poll_answer("a", false, None);
        r.hub.drain_poll();
        assert_eq!(r.hub.listed_state("a"), Some(("none", WALL + 2)));
        r.wall.set(WALL + 3);
        r.ev(signal("a", "working"));
        r.wall.set(WALL + 4);
        r.ev(signal("a", "failed"));
        assert_eq!(r.hub.listed_state("a"), Some(("failed", WALL + 4)));
    }

    /// The word is the same before and after the batch, but it is another turn.
    #[test]
    fn a_new_turn_inside_one_batch_takes_a_new_time() {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", None);
        r.hub.set_looking(Some("front"), true);
        r.wall.set(WALL + 1);
        r.ev(signal("a", "working"));
        r.wall.set(WALL + 2);
        r.hub
            .on_host_events(&[signal("a", "done"), signal("a", "working")]);
        assert_eq!(r.hub.listed_state("a"), Some(("working", WALL + 2)));
    }

    #[test]
    fn a_remote_tab_s_listed_state_is_its_host_s() {
        let mut r = Rig::new();
        r.open("b", None);
        r.open_remote("r");
        r.hub.set_looking(Some("b"), true);
        assert_eq!(r.hub.listed_state("r"), Some(("none", WALL)));
        r.wall.set(WALL + 1);
        r.hub.on_remote_status("r", &host_status("working", None));
        assert_eq!(r.hub.listed_state("r"), Some(("working", WALL + 1)));
        r.wall.set(WALL + 2);
        let asks = host_status("question", Some("Overwrite main.rs?"));
        r.hub.on_remote_status("r", &asks);
        assert_eq!(r.hub.listed_state("r"), Some(("question", WALL + 2)));
        r.wall.set(WALL + 3);
        r.hub.on_remote_status("r", &asks);
        assert_eq!(r.hub.listed_state("r"), Some(("question", WALL + 2)));
    }

    #[test]
    fn a_closed_tab_has_no_listed_state() {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", None);
        r.hub.set_looking(Some("front"), true);
        r.ev(signal("a", "working"));
        r.hub.on_closed("a");
        assert_eq!(r.hub.listed_state("a"), None);
        assert_eq!(r.hub.listed_state("front"), Some(("none", WALL)));
        // The same id again is a new tab with a new time.
        r.wall.set(WALL + 1);
        r.hub.on_spawned("a", "C:\\proj", None);
        assert_eq!(r.hub.listed_state("a"), Some(("none", WALL + 1)));
    }

    /// A Claude tab beside a front tab, so its marks show.
    fn claude_rig() -> Rig {
        let mut r = Rig::new();
        r.open("front", None);
        r.open("a", None);
        r.hub.set_looking(Some("front"), true);
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Claude));
        r.hub.drain_poll();
        r
    }

    fn permission_rows(cmd: &str, ask: &str) -> Vec<String> {
        [
            " Bash command".to_string(),
            String::new(),
            format!("   {cmd}"),
            String::new(),
            format!(" {ask}"),
            " ❯ 1. Yes".to_string(),
            "   2. No".to_string(),
        ]
        .to_vec()
    }

    /// Issue #393: what a tab asks is given for its tooltip the same way for a local tab, a hidden session and a remote
    /// tab. A remote permission prompt's line is never a question's words, comes and goes with the host's status, and
    /// each change of it is a change to draw. An older host sends none.
    #[test]
    fn a_permission_prompts_line_reaches_the_tooltip_local_or_remote() {
        let mut r = claude_rig();
        r.print(
            "a",
            &paint(&permission_rows("ls", "Do you want to proceed?")),
        );
        r.hub.on_host_events(&[signal("a", "question")]);
        r.hub.take_changed();
        r.advance(150);
        assert!(r.hub.take_changed(), "the look read it");
        r.advance(150);
        assert!(!r.hub.take_changed(), "read again: nothing new");
        assert_eq!(
            r.hub.asked_words("a").as_deref(),
            Some("Do you want to proceed?")
        );
        assert_eq!(r.hub.question_text("a"), None, "no question tool's words");
        // The next prompt asks in words the reader does not know: the old line does not stay in the tooltip.
        r.print(
            "a",
            &paint(&permission_rows("ls", "Would you like to proceed?")),
        );
        r.hub.take_changed();
        r.advance(150);
        assert_eq!(r.hub.asked_words("a"), None);
        assert!(r.hub.take_changed(), "the line went");

        // A plugin's read of the screen came before the look: the look is still news for the tooltip.
        let mut p = claude_rig();
        p.print(
            "a",
            &paint(&permission_rows("ls", "Do you want to proceed?")),
        );
        p.hub.on_host_events(&[signal("a", "question")]);
        p.clock.set(p.clock.get() + QUESTION_SETTLE_MS);
        assert_eq!(
            p.hub.pending_question("a").expect("asking")["text"],
            "Do you want to proceed?"
        );
        p.hub.take_changed();
        p.advance(150);
        assert_eq!(
            p.hub.asked_words("a").as_deref(),
            Some("Do you want to proceed?")
        );
        assert!(p.hub.take_changed(), "the look is news");

        r.open_remote("r");
        let st = |line: Option<&str>| flare_term::remote_pty::HostStatus {
            permission: line.map(str::to_string),
            ..host_status("question", None)
        };
        r.hub.on_remote_status("r", &st(None));
        assert_eq!(r.hub.asked_words("r"), None, "an older host");
        r.hub.take_changed();
        r.hub
            .on_remote_status("r", &st(Some("Do you want to proceed?")));
        assert!(r.hub.take_changed(), "the tooltip has news");
        assert_eq!(
            r.hub.asked_words("r").as_deref(),
            Some("Do you want to proceed?")
        );
        assert_eq!(r.hub.question_text("r"), None);
        assert_eq!(
            r.hub.pending_question("r").expect("asking")["kind"],
            "unknown",
            "a plugin hears no more than before"
        );
        r.hub
            .on_remote_status("r", &host_status("question", Some("Which colour?")));
        assert_eq!(r.hub.asked_words("r").as_deref(), Some("Which colour?"));
        r.hub
            .on_remote_status("r", &st(Some("Do you want to go on?")));
        r.hub.on_remote_silent("r");
        assert_eq!(r.hub.asked_words("r"), None);
    }

    /// A chat's marks are the chat's: no look at the processes, no title, no hook, no prompt and no output of the shell
    /// behind it moves them, however long it takes. A terminal again, the tab starts with none.
    #[test]
    fn nothing_under_the_shell_moves_a_chats_marks() {
        use flare_agent::indicator::RemoteMark;
        const S: &str = "5a1d0c2e-1111-4222-8333-94445555a666";
        let mut r = claude_rig();
        r.hub
            .set_chat("a", Some((DetectedAgent::Claude, Some(S.to_string()))));
        assert_eq!(r.hub.armed_agent("a"), None, "its keys are the shell's");
        for (mark, asks) in [(RemoteMark::Working, false), (RemoteMark::Question, true)] {
            let now = r.hub.now();
            r.hub.ind.remote_mark(now, "a", mark, None);
            r.hub.queue_poll_answer("a", false, None);
            r.hub.drain_poll();
            r.hub.on_hook_question("a", perm_report("ls"));
            r.print(
                "a",
                &paint(&permission_rows("ls", "Do you want to proceed?")),
            );
            let other = if asks { "working" } else { "question" };
            r.hub.on_host_events(&[
                signal("a", other),
                signal("a", "done"),
                HostEvent::Title {
                    id: "a".into(),
                    text: "pwsh".into(),
                },
                HostEvent::Cwd {
                    id: "a".into(),
                    path: "C:\\else".into(),
                },
            ]);
            for _ in 0..400 {
                r.advance(1_000);
                r.hub.tick();
            }
            assert_eq!(r.hub.working("a"), !asks);
            assert_eq!(r.hub.question_up("a"), asks);
            assert!(r.hub.agent_here("a"));
            assert_eq!(
                r.hub.asked_words("a"),
                None,
                "the shell's screen is no question"
            );
        }
        assert_eq!(r.hub.claude_session("a"), Some(S));
        assert!(r.hub.send_tabs().iter().all(|t| t.tab != "a"));
        r.hub.set_chat("a", None);
        assert!(!r.hub.agent_here("a") && !r.hub.question_up("a"));
        assert_eq!(r.hub.claude_session("a"), None);
        // The looks count again.
        r.hub
            .queue_poll_answer("a", true, Some(DetectedAgent::Claude));
        r.hub.drain_poll();
        assert!(r.hub.agent_here("a"));
    }

    /// A chat's own word is its state everywhere: the mark, the words of its question for the tooltip, the notification and
    /// a plugin, the end, and the panels' turns. No hook tells the question a second time.
    #[test]
    fn a_chat_gives_its_state_and_its_words_itself() {
        use flare_agent::indicator::ChatMark;
        let ask = |id: &str, words| {
            Some(ChatAsk {
                id: id.into(),
                words,
            })
        };
        let line = || ChatWords::Permission("Run a command".into());
        let mut r = claude_rig();
        r.hub.on_chat_state("a", ChatMark::Question, None);
        assert!(!r.hub.question_up("a"), "it is a terminal");
        r.hub.set_chat("a", Some((DetectedAgent::Claude, None)));
        r.hub.on_chat_message("a", true);
        r.hub.on_chat_state("a", ChatMark::Working, None);
        assert!(r.hub.working("a") && r.hub.turn_ids()["a"].on);
        r.hub
            .on_chat_state("a", ChatMark::Question, ask("1", line()));
        let first = r.hub.pending_question("a").expect("asking");
        assert_eq!(first["kind"], "permission");
        assert_eq!(first["text"], "Run a command");
        assert_eq!(r.hub.asked_words("a").as_deref(), Some("Run a command"));
        assert_eq!(r.hub.question_text("a"), None, "as for a terminal");
        assert_eq!(r.hub.question_tabs(), ["a"]);
        // The hooks of the same agent say it as well.
        r.hub.on_hook_question("a", perm_report("ls"));
        r.hub.on_host_events(&[signal("a", "question")]);
        r.hub.queue_poll_answer("a", false, None);
        r.hub.drain_poll();
        assert_eq!(r.hub.pending_question("a").as_ref(), Some(&first));
        // Another one with the same words.
        r.hub
            .on_chat_state("a", ChatMark::Question, ask("2", line()));
        assert_ne!(r.hub.pending_question("a").unwrap()["id"], first["id"]);
        let which = ChatWords::Choice("Which colour?".into());
        r.hub
            .on_chat_state("a", ChatMark::Question, ask("3", which));
        assert_eq!(r.hub.question_text("a").as_deref(), Some("Which colour?"));
        let turns = r.hub.turn_count("a");
        r.hub.on_chat_state("a", ChatMark::Working, None);
        assert_eq!(
            (r.hub.asked_words("a"), r.hub.pending_question("a")),
            (None, None)
        );
        let limit = ChatMark::Failed {
            kind: Some("rate_limit".into()),
        };
        r.hub.on_chat_state("a", limit, None);
        assert_eq!(r.hub.ended_tabs(), [("a".to_string(), EndKind::Limit)]);
        assert_eq!(r.hub.turn_count("a"), turns + 1);
        assert_eq!(r.hub.listed_state("a").unwrap().0, "failed");
        // A word that is none is not kept.
        let odd = ChatMark::Failed {
            kind: Some("Some text".into()),
        };
        r.hub.on_chat_state("a", odd, None);
        assert_eq!(r.hub.failed_kind("a"), None);
        // A terminal again: nothing of it stays.
        r.hub
            .on_chat_state("a", ChatMark::Question, ask("4", line()));
        r.hub.set_chat("a", None);
        assert_eq!(r.hub.asked_words("a"), None);
        assert!(!r.hub.question_up("a"));
    }

    /// Rules 1440 and 1442, on a local tab as it runs: the state hook, the screen's permission line and the hook's report
    /// make one pending question, whose id holds from before the screen is read to after; a prompt approved and the next
    /// one asked in one batch of events is a new question that keeps nothing of the first one's report.
    #[test]
    fn a_local_permission_prompt_pairs_its_report_and_the_next_prompt_keeps_none_of_it() {
        let mut r = claude_rig();
        r.print("a", &osc("working"));
        assert_eq!(r.hub.pending_question("a"), None, "working asks nothing");
        r.hub.on_hook_question("a", perm_report("ls -la"));
        r.print(
            "a",
            &paint(&permission_rows("ls -la", "Do you want to proceed?")),
        );
        r.hub.on_host_events(&[signal("a", "question")]);
        let early = r.hub.pending_question("a").expect("asking");
        assert_eq!(
            (early["kind"].as_str(), early["tool"].as_str()),
            (Some("permission"), Some("Bash"))
        );
        assert!(
            early.get("detail").is_none(),
            "nothing on screen backs the preview yet"
        );
        r.advance(150);
        let read = r.hub.pending_question("a").expect("asking");
        assert_eq!(read["id"], early["id"]);
        assert_eq!(read["text"], "Do you want to proceed?");
        assert_eq!(read["detail"], "ls -la");
        // The same question hook again (PermissionRequest, then the Notification of the same prompt): one question.
        r.hub.on_host_events(&[signal("a", "question")]);
        assert_eq!(r.hub.pending_question("a").unwrap(), read);
        // Approved (the prompt goes from the screen), a quick tool, the next prompt: the two hooks in one batch. A new
        // id, and the first prompt's report is gone.
        let ran: Vec<String> = (0..80).map(|i| format!("● output line {i}")).collect();
        r.print("a", &paint(&ran));
        r.hub
            .on_host_events(&[signal("a", "working"), signal("a", "question")]);
        let next = r.hub.pending_question("a").expect("asking again");
        assert_ne!(next["id"], read["id"]);
        assert!(next.get("tool").is_none() && next.get("detail").is_none());
        // A report whose prompt never showed (another hook allowed it) goes with the next state hook.
        r.hub.on_host_events(&[signal("a", "working")]);
        r.hub.on_hook_question("a", perm_report("cargo build"));
        r.hub.on_host_events(&[signal("a", "working")]);
        r.hub.on_host_events(&[signal("a", "question")]);
        assert!(r.hub.pending_question("a").unwrap().get("tool").is_none());
        // Two different reports for one appearance (prompts queued by parallel tool calls): none of either is given;
        // the same report twice is no mix.
        r.hub.on_host_events(&[signal("a", "working")]);
        r.hub.on_hook_question("a", perm_report("ls"));
        r.hub.on_hook_question("a", perm_report("ls"));
        r.hub.on_host_events(&[signal("a", "question")]);
        assert_eq!(r.hub.pending_question("a").unwrap()["tool"], "Bash");
        r.hub.on_hook_question("a", perm_report("rm -rf build"));
        let mixed = r.hub.pending_question("a").unwrap();
        assert!(mixed.get("tool").is_none() && mixed.get("detail").is_none());
        // A tab that never asked has none, and a closed tab forgets.
        assert_eq!(r.hub.pending_question("front"), None);
        r.hub.on_closed("a");
        assert_eq!(r.hub.pending_question("a"), None);
    }

    /// Rule 1684: a question the screen gives nothing for (`unknown`) leaves one `question-unread` diagnostics line a
    /// question state, with where the reader stopped and the row shapes under the hint, never their words.
    #[test]
    fn an_unread_question_leaves_one_diag_line_with_shapes_and_no_words() {
        let mut r = claude_rig();
        r.print("a", &osc("working"));
        let mut rows = screens("run2-01-question-1");
        rows.push("SECRET status words 42".to_string());
        r.print("a", &paint(&rows));
        r.hub.on_host_events(&[signal("a", "question")]);
        // Read before the look: no line yet, and the one line is not spent on it.
        assert_eq!(
            r.hub.pending_question("a").expect("asking")["kind"],
            "unknown"
        );
        assert!(r.lines("question-unread").is_empty());
        r.advance(150);
        let q = r.hub.pending_question("a").expect("asking");
        assert_eq!(q["kind"], "unknown");
        r.hub.pending_question("a");
        let lines = r.lines("question-unread");
        assert_eq!(lines.len(), 1, "one line a question state: {lines:?}");
        let l = &lines[0];
        assert!(
            l.text("why").is_some_and(|w| w.contains("tab row")),
            "{l:?}"
        );
        assert_eq!(
            l.get("under"),
            Some(&DiagValue::List(vec!["a a a 9".to_string()]))
        );
        assert_eq!(l.get("lookedSinceStart"), Some(&DiagValue::Bool(true)));
        assert!(!format!("{lines:?}").contains("SECRET"));
        // A question that reads gives no line.
        let mut b = claude_rig();
        b.print("a", &osc("working"));
        b.print("a", &paint(&screens("run2-01-question-1")));
        b.hub.on_host_events(&[signal("a", "question")]);
        b.advance(150);
        assert_eq!(
            b.hub.pending_question("a").expect("asking")["kind"],
            "choice"
        );
        assert!(b.lines("question-unread").is_empty());
    }

    /// Rule 1440: in one question state, a prompt whose line on screen differs from the last one is the next question:
    /// a new id, and a report that came before the old line showed is not lent to it.
    #[test]
    fn the_next_prompt_in_one_question_state_is_a_new_question() {
        let mut r = claude_rig();
        r.print("a", &osc("working"));
        r.hub.on_hook_question("a", perm_report("ls"));
        r.print(
            "a",
            &paint(&permission_rows("ls", "Do you want to proceed?")),
        );
        r.print("a", &osc("question"));
        r.advance(150);
        let first = r.hub.pending_question("a").expect("asking");
        assert_eq!(first["detail"], "ls");
        r.advance(100);
        r.print(
            "a",
            &paint(&permission_rows("rm x", "Do you want to delete x?")),
        );
        r.advance(150);
        let second = r.hub.pending_question("a").expect("asking");
        assert_eq!(second["text"], "Do you want to delete x?");
        assert_ne!(second["id"], first["id"]);
        assert!(second.get("tool").is_none() && second.get("detail").is_none());
    }

    /// Rules 1440 and 1443: prompt A answered and prompt B (the same line, another command) already painted when the
    /// hooks come, so the tab never stops asking: B's report missing, it never shows A's tool or preview, and its id
    /// is new.
    #[test]
    fn a_prompt_with_the_same_line_and_no_report_never_shows_the_last_ones_preview() {
        let mut r = claude_rig();
        r.print("a", &osc("working"));
        r.hub.on_hook_question("a", perm_report("ls"));
        r.print(
            "a",
            &paint(&permission_rows("ls", "Do you want to proceed?")),
        );
        r.print("a", &osc("question"));
        r.advance(150);
        let first = r.hub.pending_question("a").expect("asking");
        assert_eq!(first["detail"], "ls");
        r.print(
            "a",
            &paint(&permission_rows("rm -rf build", "Do you want to proceed?")),
        );
        r.hub.on_host_events(&[
            signal("a", "working"),
            signal("a", "working"),
            signal("a", "question"),
        ]);
        r.advance(150);
        let second = r.hub.pending_question("a").expect("asking");
        assert_eq!(second["text"], "Do you want to proceed?");
        assert!(second.get("tool").is_none() && second.get("detail").is_none());
        assert_ne!(second["id"], first["id"]);
    }

    /// Rules 1440 and 1443, an AskUserQuestion on a local tab: its report (whose `PreToolUse` hook runs beside a
    /// `working` one) survives that hook; the id holds from before the widget is read to its words; the next of its
    /// questions is a new id with its own options.
    #[test]
    fn a_local_ask_keeps_its_id_until_the_next_question_and_options_follow_the_words() {
        use crate::pending_question::HookQuestion;
        let ask = HookQuestion::from_params(&serde_json::json!({"kind": "choice", "questions": [
            {"text": "Pick a colour?", "options": [{"label": "Red"}, {"label": "Blue"}]},
            {"text": "Pick a size?", "options": [{"label": "S"}, {"label": "L"}], "multi": true}]}))
        .expect("report");
        let mut r = claude_rig();
        r.hub.on_hook_question("a", ask);
        r.hub
            .on_host_events(&[signal("a", "working"), signal("a", "question")]);
        let unread = r.hub.pending_question("a").expect("asking");
        assert_eq!(
            (unread["kind"].as_str(), unread["tool"].as_str()),
            (Some("choice"), Some("AskUserQuestion"))
        );
        assert!(unread.get("options").is_none() && unread.get("text").is_none());
        r.print("a", &paint(&screens("run2-01-question-1")));
        r.advance(150);
        let first = r.hub.pending_question("a").expect("asking");
        assert_eq!(
            first["id"], unread["id"],
            "the screen read late is the same question"
        );
        assert_eq!(first["text"], "Pick a colour?");
        assert_eq!(
            first["options"],
            serde_json::json!([{"label": "Red"}, {"label": "Blue"}])
        );
        r.print("a", &paint(&screens("run2-02-right")));
        r.advance(150);
        let second = r.hub.pending_question("a").expect("asking");
        assert_ne!(second["id"], first["id"]);
        assert_eq!(second["text"], "Pick a size?");
        assert_eq!(
            second["options"],
            serde_json::json!([{"label": "S"}, {"label": "L"}])
        );
        assert_eq!(second["multi"], true);
    }

    /// Rules 1440 and 1443 on a remote viewer tab: the host's words make the question, its id holds while they do and is
    /// new when it is asked again; a report is paired with one appearance only, and goes with it.
    #[test]
    fn a_pending_question_lives_as_long_as_the_question_and_keeps_its_id() {
        use crate::pending_question::{HOOK_PAIR_MS, HookQuestion};
        let st = host_status;
        let ask = HookQuestion::from_params(&serde_json::json!({"kind": "choice", "questions": [
            {"text": "Overwrite main.rs?", "options": [{"label": "Yes"}, {"label": "No"}]}]}))
        .expect("report");
        let mut r = Rig::new();
        r.open("b", None);
        r.open_remote("r");
        r.hub.set_looking(Some("b"), true);
        r.hub.on_remote_status("r", &st("working", None));
        assert_eq!(r.hub.pending_question("r"), None, "working asks nothing");
        r.hub.on_hook_question("r", ask.clone());
        r.hub
            .on_remote_status("r", &st("question", Some("Overwrite main.rs?")));
        let first = r.hub.pending_question("r").expect("asking");
        assert_eq!(first["kind"], "choice");
        assert_eq!(first["text"], "Overwrite main.rs?");
        assert_eq!(
            first["options"],
            serde_json::json!([{"label": "Yes"}, {"label": "No"}])
        );
        r.advance(500);
        assert_eq!(
            r.hub.pending_question("r").expect("asking")["id"],
            first["id"]
        );
        r.hub.on_remote_status("r", &st("working", None));
        assert_eq!(r.hub.pending_question("r"), None);
        // Asked again: a new id, and the old report is gone with the first question.
        r.advance(1000);
        r.hub
            .on_remote_status("r", &st("question", Some("Overwrite main.rs?")));
        let again = r.hub.pending_question("r").expect("asking again");
        assert_ne!(again["id"], first["id"]);
        assert!(again.get("options").is_none());
        // The host's next question in the same state: a new id.
        r.hub
            .on_remote_status("r", &st("question", Some("Delete main.rs?")));
        let next = r.hub.pending_question("r").expect("asking");
        assert_ne!(next["id"], again["id"]);
        // A report that no question followed in time is never paired with a later one.
        r.hub.on_remote_status("r", &st("working", None));
        r.hub.on_hook_question("r", ask);
        r.advance(HOOK_PAIR_MS + 1000);
        r.hub
            .on_remote_status("r", &st("question", Some("Overwrite main.rs?")));
        assert!(r.hub.pending_question("r").expect("asking")["options"].is_null());
    }

    /// A held report past the pair window, with no question begun, neither mixes with the next report nor is renewed by
    /// a run of them.
    #[test]
    fn an_old_report_neither_mixes_with_the_next_nor_holds_the_pair_open() {
        let mut r = claude_rig();
        r.print("a", &osc("working"));
        r.hub.on_hook_question("a", perm_report("ls"));
        r.clock
            .set(r.clock.get() + crate::pending_question::HOOK_PAIR_MS + 1);
        r.hub.on_hook_question("a", perm_report("cargo test"));
        r.print(
            "a",
            &paint(&permission_rows("cargo test", "Do you want to proceed?")),
        );
        r.hub.on_host_events(&[signal("a", "question")]);
        r.advance(150);
        assert_eq!(r.hub.pending_question("a").unwrap()["detail"], "cargo test");
    }

    fn measured(name: &str) -> Vec<String> {
        let all: Value = serde_json::from_str(include_str!(
            "../../flare-agent/tests/fixtures/question_screens_measured.json"
        ))
        .expect("fixture parses");
        all[name]
            .as_array()
            .expect("array")
            .iter()
            .map(|v| v.as_str().expect("row").to_string())
            .collect()
    }

    /// Max's live form of 2026-12-19 (one multi-select question over two or three rows, four options with
    /// descriptions), as measured at `cols` columns.
    fn test4(cols: u16) -> Vec<String> {
        measured(&format!("test4-{cols}/t4-initial"))
    }

    const TEST4_TEXT: &str = "Test of a multi-select question after the plugin restart. Pick any items. Which of these \
                              would you like me to do next?";

    fn test4_report() -> crate::pending_question::HookQuestion {
        let opt = |l: &str, d: &str| serde_json::json!({"label": l, "description": d});
        crate::pending_question::HookQuestion::from_params(&serde_json::json!({"kind": "choice", "questions": [
            {"text": TEST4_TEXT, "header": "Test", "multi": true, "options": [
                opt("Merge questions", "Ask merge questions one PR at a time for the PRs you have tested."),
                opt("Rebase quick view", "Rebase the quick view PRs (#386, #392, #395, #403) on the tooltip change."),
                opt("Next issues", "Start on the next items from the issue triage, such as #404 or #380."),
                opt("Nothing now", "Just a test, do nothing."),
            ]}]}))
        .expect("report")
    }

    /// Rule 1776: a read whose watch has not looked since the question state began (the look still pending, as when
    /// the timer has not run) reads the screen now with the same reader, so Max's live multi-select form of 2026-12-19
    /// gives its words and options at 90 and 60 columns, in a front tab or not. Before the watch's settle it still
    /// gives nothing (an earlier read may show the last question).
    #[test]
    fn a_read_before_the_watch_looks_reads_the_screen_now() {
        for cols in [90, 60] {
            for front in [true, false] {
                let mut r = claude_rig();
                if front {
                    r.hub.set_looking(Some("a"), true);
                }
                r.print("a", &osc("working"));
                r.hub.on_hook_question("a", test4_report());
                r.print("a", &paint(&test4(cols)));
                r.hub
                    .on_host_events(&[signal("a", "working"), signal("a", "question")]);
                let early = r.hub.pending_question("a").expect("asking");
                assert_eq!(early["kind"], "choice", "{cols} {front}");
                assert!(early.get("text").is_none(), "{cols} {front}: {early}");
                // The clock moves past the settle, but the hub's timer has not run: no look yet.
                r.clock.set(r.clock.get() + QUESTION_SETTLE_MS + 50);
                let q = r.hub.pending_question("a").expect("asking");
                assert_eq!(q["text"], TEST4_TEXT, "{cols} {front}");
                assert_eq!(q["multi"], true, "{cols} {front}");
                let labels: Vec<&str> = q["options"]
                    .as_array()
                    .expect("options")
                    .iter()
                    .map(|o| o["label"].as_str().unwrap())
                    .collect();
                assert_eq!(
                    labels,
                    [
                        "Merge questions",
                        "Rebase quick view",
                        "Next issues",
                        "Nothing now"
                    ]
                );
                assert_eq!(
                    q["id"], early["id"],
                    "the screen read late is the same question"
                );
                // The watch's own look later reads the same words: the same question.
                r.advance(0);
                assert_eq!(r.hub.pending_question("a").unwrap()["id"], q["id"]);
                assert!(r.lines("question-unread").is_empty());
            }
        }
    }

    /// Rule 1776: a local tab that asks with no watch yet gets one when its question state begins, and the watch's look
    /// reads the form even when no more output comes.
    #[test]
    fn a_question_state_starts_a_watch_that_looks_without_more_output() {
        let mut r = claude_rig();
        r.hub.set_looking(Some("a"), true);
        r.print("a", &osc("working"));
        r.print("a", &paint(&test4(90)));
        r.hub.watches.remove("a");
        r.hub
            .on_host_events(&[signal("a", "working"), signal("a", "question")]);
        assert!(
            r.hub
                .watches
                .get("a")
                .is_some_and(|w| w.next_due().is_some())
        );
        r.advance(QUESTION_SETTLE_MS);
        assert_eq!(
            r.hub.watches.get("a").and_then(QuestionWatch::current),
            Some(&ShownQuestion::Text(TEST4_TEXT.to_string()))
        );
        assert_eq!(r.hub.pending_question("a").unwrap()["text"], TEST4_TEXT);
    }

    /// Rule 1776: every cause of an `unknown` read leaves its `question-unread` line, a question state with no record
    /// too (once), and the diag sink lets the line through (it had dropped it: no line ever reached `diag.jsonl`).
    #[test]
    fn every_unknown_read_leaves_a_line_the_sink_keeps() {
        let mut r = claude_rig();
        r.print("a", &osc("working"));
        r.print("a", &paint(&["plain words".to_string()]));
        r.hub.on_host_events(&[signal("a", "question")]);
        r.hub.question_recs.remove("a");
        assert_eq!(r.hub.pending_question("a").unwrap()["kind"], "unknown");
        r.hub.pending_question("a");
        let lines = r.lines("question-unread");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].get("record"), Some(&DiagValue::Bool(false)));
        assert!(!format!("{lines:?}").contains("plain"));
        // Read now (past the settle, no look yet) and still nothing: a line at once, with readNow.
        let mut b = claude_rig();
        b.print("a", &osc("working"));
        b.print("a", &paint(&["plain words".to_string()]));
        b.hub.on_host_events(&[signal("a", "question")]);
        b.clock.set(b.clock.get() + QUESTION_SETTLE_MS);
        assert_eq!(b.hub.pending_question("a").unwrap()["kind"], "unknown");
        let lines = b.lines("question-unread");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].get("readNow"), Some(&DiagValue::Bool(true)));
        assert_eq!(lines[0].get("record"), Some(&DiagValue::Bool(true)));
        for l in r.sink.lines().iter().chain(b.sink.lines().iter()) {
            assert!(
                flare_diag::summary::sink_allows(&l.k, false),
                "the diag sink drops `{}`",
                l.k
            );
        }
    }

    /// Rule 1796: the screen is not read for a plugin while a look still waits for output to settle (the page may be
    /// half drawn), and is once that look is overdue.
    #[test]
    fn a_read_waits_while_output_still_comes() {
        let mut r = claude_rig();
        r.print("a", &osc("working"));
        r.hub.on_host_events(&[signal("a", "question")]);
        r.clock.set(r.clock.get() + QUESTION_SETTLE_MS - 10);
        r.print("a", &paint(&test4(90)));
        r.clock.set(r.clock.get() + 20);
        let q = r.hub.pending_question("a").expect("asking");
        assert!(q.get("text").is_none(), "{q}");
        r.clock.set(r.clock.get() + QUESTION_SETTLE_MS);
        assert_eq!(r.hub.pending_question("a").unwrap()["text"], TEST4_TEXT);
        // Seen once, it stays readable while the tab redraws: its answer is checked on the rows of that moment.
        r.print("a", &paint(&test4(90)));
        assert_eq!(r.hub.pending_question("a").unwrap()["text"], TEST4_TEXT);
    }

    /// Rules 1440 and 1980: a tab made wider draws a long word without its break. The question is given as it stands on
    /// the screen, or `tabs.answer` would refuse it, and is still the same one: its id holds.
    #[test]
    fn a_question_that_wraps_at_another_place_gives_its_new_words_and_keeps_its_id() {
        let form = |question: &[&str]| {
            let mut rows = screens("run2-01-question-1");
            let at = rows.iter().position(|r| r.starts_with("Pick a colour?"));
            let at = at.expect("the question");
            rows.splice(at..=at, question.iter().map(|r| (*r).to_string()));
            paint(&rows)
        };
        let mut r = claude_rig();
        r.print("a", &osc("working"));
        r.print("a", &form(&["Delete C:\\demo\\docu", "ments\\cache?"]));
        r.hub
            .on_host_events(&[signal("a", "working"), signal("a", "question")]);
        r.advance(QUESTION_SETTLE_MS);
        let narrow = r.hub.pending_question("a").expect("asking");
        assert_eq!(narrow["text"], "Delete C:\\demo\\docu ments\\cache?");
        r.print("a", &form(&["Delete C:\\demo\\documents\\cache?"]));
        r.advance(QUESTION_SETTLE_MS);
        let wide = r.hub.pending_question("a").expect("asking");
        assert_eq!(wide["text"], "Delete C:\\demo\\documents\\cache?");
        assert_eq!(wide["id"], narrow["id"]);
    }

    /// Rules 1440 and 1796: words given to a plugin before the watch looked are the words seen: the next page, read by
    /// the watch's first look, is another question with its own id.
    #[test]
    fn the_page_after_an_early_read_gets_its_own_id() {
        let mut r = claude_rig();
        r.print("a", &osc("working"));
        r.print("a", &paint(&screens("run2-01-question-1")));
        r.hub
            .on_host_events(&[signal("a", "working"), signal("a", "question")]);
        r.clock.set(r.clock.get() + QUESTION_SETTLE_MS + 10);
        let first = r.hub.pending_question("a").expect("asking");
        assert_eq!(first["text"], "Pick a colour?");
        r.print("a", &paint(&screens("run2-02-right")));
        r.advance(QUESTION_SETTLE_MS);
        let next = r.hub.pending_question("a").expect("asking");
        assert_eq!(next["text"], "Pick a size?");
        assert_ne!(first["id"], next["id"]);
    }

    /// Rule 1796: a read before the form is painted does not use up the question's diagnostics line: a later miss, for
    /// another reason, writes its own. The same reason is written once, and a question writes at most [`UNREAD_LINES`].
    #[test]
    fn a_read_before_the_paint_does_not_hide_a_later_miss() {
        let mut r = claude_rig();
        r.print("a", &osc("working"));
        r.hub.on_host_events(&[signal("a", "question")]);
        r.advance(QUESTION_SETTLE_MS);
        r.hub.pending_question("a");
        assert_eq!(r.lines("question-unread").len(), 1);
        let mut rows = screens("run2-01-question-1");
        rows.push("SECRET words".into());
        r.print("a", &paint(&rows));
        r.advance(QUESTION_SETTLE_MS);
        r.hub.pending_question("a");
        r.hub.pending_question("a");
        let lines = r.lines("question-unread");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[1].text("why").is_some_and(|w| w.contains("tab row")));
        for i in 0..10 {
            rows.insert(0, format!("row {i}"));
            r.print("a", &paint(&rows));
            r.advance(QUESTION_SETTLE_MS);
            r.hub.pending_question("a");
        }
        assert_eq!(r.lines("question-unread").len(), UNREAD_LINES);
    }

    /// Rule 1795: Max's form in a named session, its rule with the name under the hint, is read by the watch with its
    /// words and options (it was `unknown`: only an id and a kind).
    #[test]
    fn the_form_in_a_named_session_gives_its_words_and_options() {
        let mut r = claude_rig();
        r.print("a", &osc("working"));
        r.hub.on_hook_question("a", test4_report());
        r.print("a", &paint(&measured("test4-90-named/t4-initial")));
        r.hub
            .on_host_events(&[signal("a", "working"), signal("a", "question")]);
        r.advance(QUESTION_SETTLE_MS);
        let q = r.hub.pending_question("a").expect("asking");
        assert_eq!(q["text"], TEST4_TEXT);
        assert_eq!(q["options"].as_array().map(Vec::len), Some(4));
        assert!(r.lines("question-unread").is_empty());
    }
}
