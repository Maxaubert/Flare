//! The chats of this window (docs/surfaces/chat.md, "In the app"): for each chat tab what was said, the agent's process and
//! who may write to its session. No window in here: [`Desk`] hears what happened and says what the window is to do
//! ([`Act`]). The window's side is `appctl/chat_glue.rs`.
//!
//! What it holds on to:
//! - **One process at a time for each tab, and none before its folder is trusted.** That goes for the short one that only
//!   reads the "/" list too.
//! - **Every start has a number of its own.** A word of an older one changes nothing, but its end still frees the session:
//!   only [`Event::Gone`] does, also for a tab that is closed by then.
//! - **Nothing blocks.** A start, a look at the disk and the wait for an end run on threads of their own.
//! - **No mode gets looser by itself.** A process that goes on with a session begins in the mode of the person's settings. It
//!   is told the mode that was on, and hears no message before it said yes ([`Talk::want`]). A mode that the person picks
//!   while it runs holds the messages back as well ([`Talk::picked`]).
//! - **What was said before is read before anything writes to it.** A chat that goes on with a session shows it at once, and
//!   its agent starts only when that is read: so nothing of the file came live too.
//! - **Nothing leaves its chat.** An answer goes to the process of the chat that the page named, and only when that one's
//!   own question with this id is open.
//!
//! Nothing here logs what was said, a folder or a session.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use flare_agent::indicator::ChatMark;
use flare_agent::kinds::AgentKind;
use flare_chat::chat::{Item, State, Unsent};
use flare_chat::claude::{ClaudeTalk, Start};
use flare_chat::codex::{self, Codex};
use flare_chat::folder::{Bad, start_folder};
use flare_chat::history::{self, Before, Past};
use flare_chat::page::{self, Agent, Head, Offers, Sent};
use flare_chat::run::{Offered, Place, Run, claude_commands, codex_skills, environment};
use flare_chat::writer::{Side, Take, Ticket, Writers};
use flare_chat::{
    Ask, AskKind, Attachments, Chat, End, Event, Lost, Mode, Refusal, Reply, lost, offers,
};
use flare_shells::env::PluginEnv;
use flare_shells::resume::ACCOUNT_SWITCH;
use flare_term::session::AgentEnv;

use crate::agent_hub::{ChatAsk, ChatWords};
use crate::agent_send::{CHAT_CANNOT, ChatPort, ChatSend};
use crate::appctl::{Post, UiMsg};

/// A process with nothing to do is ended after this long.
pub const QUIET_MS: u64 = 10 * 60 * 1000;
/// How long a process that was told to end by itself has for it.
pub const END_MS: u64 = 10_000;
/// How long a chat waits for the shell of its tab, whose variables its agent gets.
pub const SHELL_MS: u64 = 20_000;
/// How long a new process may take to say yes to the mode of its chat.
pub const MODE_MS: u64 = 60_000;
/// How long the "/" list may take.
#[cfg_attr(not(feature = "chat"), allow(dead_code))] // the tests give a stand-in
const LIST_MAX: Duration = Duration::from_secs(20);

// Where these say Claude, a chat with Codex says Codex ([`Talk::words`]).
pub const NOT_FOUND: &str =
    "Claude was not found on this computer. A terminal tab works as before.";
pub const NO_FOLDER: &str = "The folder of this tab was not found on this computer.";
pub const LONG_FOLDER: &str =
    "The path of this folder is too long. Windows starts no program in it.";
pub const NOT_STARTED: &str =
    "Claude could not be started. Send your message again to try once more.";
pub const FOLDER_NO: &str = "Claude was not started, because you said no to this folder.";
pub const NO_SHELL: &str =
    "The tab did not get ready in time. Send your message again to try once more.";
pub const MODE_NO: &str = "Claude did not take the mode of this chat, so your message was not sent. Pick another mode and send it again.";
pub const SESSION_BUSY: &str = "This session is open in another tab. Close it there first.";
pub const SESSION_LOST: &str =
    "Claude does not have this session any more. Your next message starts a new one.";
/// Stands in the place of what was said before, when that cannot be read.
pub const PAST_NO: &str = "The earlier messages could not be read.";
pub const NO_CHAT: &str = "This agent cannot chat here yet.";
/// The folder question.
pub const FOLDER_ASK: &str = "Start Claude in this folder?";
pub const FOLDER_WHY: &str = "Its files can run commands, also before Claude asks you anything.";
/// What a chat asks when it has a plan.
pub const PLAN_ASK: &str = "Start with this plan?";
/// Claude's word for a turn that its usage limit ended.
pub const LIMIT: &str = "rate_limit";
/// Why the chat takes no message of Flare's own now.
pub const CHAT_BUSY: &str = "This chat is busy";

/// What the threads and the page tell the window.
pub enum ChatMsg {
    /// A message of the page, as it came.
    Page(String),
    /// What a feature of Flare's gave the chat of this tab ([`ChatPort`]).
    Port(String, PortDo),
    Looked(String, u64, Look),
    Started(String, u64, bool),
    Event(String, u64, Event),
    Listed(String, u64, Option<Offered>),
    /// A part of what was said before. None: it cannot be read.
    Past(String, u64, Option<Past>),
    /// The page gets what changed.
    News,
    /// Some process may have been quiet for long enough.
    Quiet,
    /// The shells that chats wait for may run by now.
    Shell,
}

/// In a message for the window, whose text goes to logs: only what kind it is.
pub struct ChatMsgBox(pub ChatMsg);

impl std::fmt::Debug for ChatMsgBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match &self.0 {
            ChatMsg::Page(_) => "ChatMsg::Page",
            ChatMsg::Port(..) => "ChatMsg::Port",
            ChatMsg::Looked(..) => "ChatMsg::Looked",
            ChatMsg::Started(..) => "ChatMsg::Started",
            ChatMsg::Event(..) => "ChatMsg::Event",
            ChatMsg::Listed(..) => "ChatMsg::Listed",
            ChatMsg::Past(..) => "ChatMsg::Past",
            ChatMsg::News => "ChatMsg::News",
            ChatMsg::Quiet => "ChatMsg::Quiet",
            ChatMsg::Shell => "ChatMsg::Shell",
        })
    }
}

fn say(post: &Post, m: ChatMsg) {
    post(UiMsg::Chat(ChatMsgBox(m)));
}

pub enum PortDo {
    Draft(String),
    Message(String),
    Compact,
    End { now: bool },
}

/// What the window is to do.
pub enum Act {
    /// Give the tab's environment to [`Desk::shell`], now or when its shell runs.
    Shell(String),
    /// The same for the "/" list, to [`Desk::list`].
    List(String),
    /// The tab's session is this one now.
    Save(String, Option<String>),
    /// The session has this mode now, for the next time that it is opened.
    Mode(String, Mode),
    /// The person said yes to this folder.
    Trust(String),
    /// Something of this chat changed.
    Touch(String),
    /// These words go into the field of this chat, now or when the page shows it.
    Insert(String, String),
    /// These words of the person's were on their way, and belong in the field again.
    Words(String, String),
    /// The agent never took these.
    Back(String, Vec<Unsent>),
    /// What was said before came in above the chat's items.
    Past(String),
}

/// What a look at the disk found.
pub struct Look {
    pub program: Option<PathBuf>,
    /// The tab's folder in plain words, when an agent can start in it.
    pub folder: Result<PathBuf, Bad>,
    /// The person trusts the folder in Claude itself.
    pub trusted: bool,
}

/// The parts of a tab's environment, and what was looked up for it.
pub struct Parts {
    pub env: AgentEnv,
    pub plugin: Option<PluginEnv>,
    pub home: PathBuf,
    /// The person said yes to the folder here before.
    pub trusted: bool,
    /// Another tab has the chat's session open.
    pub taken: bool,
}

type Finds = Arc<dyn Fn(&Path) -> Option<PathBuf> + Send + Sync>;
type Trusts = Arc<dyn Fn(Option<&Path>, &Path, &str) -> bool + Send + Sync>;
type Args = Arc<dyn Fn(Vec<String>) -> Vec<String> + Send + Sync>;
type Pasts = Arc<dyn Fn(&Where) -> Option<Past> + Send + Sync>;
type Lists = Arc<dyn Fn(&Place, &dyn Fn() -> bool) -> Option<Offered> + Send + Sync>;

/// Which part of what was said before is to be read.
pub enum Where {
    /// The newest, of a session of Claude's: its settings' folders, the best one first, the chat's folder and the session.
    Newest(Vec<PathBuf>, String, String),
    Older(Before),
}

/// Reads it. For a worker.
pub fn read_past(of: &Where) -> Option<Past> {
    let past = match of {
        Where::Newest(claude, folder, session) => {
            history::newest(&history::find(claude, folder, session)?)
        }
        Where::Older(before) => history::older(before),
    };
    if let Err(e) = &past {
        log::warn!(
            "what was said before in a chat was not read: {:?}",
            e.kind()
        );
    }
    past.ok()
}

/// What is outside. Each of these runs on a thread of its own; the tests give a stand-in for the agent.
#[derive(Clone)]
pub struct Outside {
    /// The whole path of `claude`, from the home folder.
    pub find: Finds,
    /// If the person trusts a folder in Claude: its settings' folder when the tab has one of its own, the home, the folder.
    pub trusts: Trusts,
    /// The last word on the program's arguments.
    pub args: Args,
    /// Asks a short process for the "/" list and the models. The second one says when nobody wants it any more.
    pub list: Lists,
    pub past: Pasts,
    /// The same two for Codex.
    pub find_codex: Finds,
    pub list_codex: Lists,
}

impl Outside {
    #[cfg_attr(not(feature = "chat"), allow(dead_code))] // the tests give a stand-in
    pub fn real() -> Self {
        Self {
            find: Arc::new(crate::accounts::claude_here),
            trusts: Arc::new(crate::accounts::claude_trusts),
            args: Arc::new(|a| a),
            list: Arc::new(|p, enough| claude_commands(p, LIST_MAX, enough).ok()),
            past: Arc::new(read_past),
            find_codex: Arc::new(|_| crate::accounts::codex_here()),
            list_codex: Arc::new(|p, enough| {
                let commands = codex_skills(p, LIST_MAX, enough).ok()?;
                Some(Offered {
                    commands,
                    models: Vec::new(),
                })
            }),
        }
    }

    pub fn finds(&self, codex: bool, home: &Path) -> Option<PathBuf> {
        let find = if codex { &self.find_codex } else { &self.find };
        find(home)
    }
}

fn worker(name: &str, f: impl FnOnce() + Send + 'static) -> bool {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .is_ok()
}

// ---- the processes ---------------------------------------------------------------------------------------------------

#[derive(Default)]
struct Slot {
    /// None while it starts, and for one that only reads the "/" list.
    run: Option<Run>,
    /// It is to end, also when it is not there yet.
    end: bool,
}

#[derive(Default)]
struct Slots {
    all: HashMap<u64, Slot>,
    closing: bool,
}

/// Every process of the chats, from before its start until it is really gone. The threads that start one share it with the
/// window, so none is forgotten when a tab or Flare closes in the middle of a start.
#[derive(Default)]
pub struct Runs {
    slots: Mutex<Slots>,
    fewer: Condvar,
}

impl Runs {
    fn slots(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A process with this number is about to start. False: Flare closes, and nothing starts any more.
    fn begin(&self, n: u64) -> bool {
        let mut s = self.slots();
        if s.closing {
            return false;
        }
        s.all.insert(n, Slot::default());
        true
    }

    /// It runs. When it is to end by now, or is gone already, it ends here.
    fn put(&self, n: u64, mut run: Run) {
        let mut s = self.slots();
        let closing = s.closing;
        // Not here any more: it is gone. A `Run` that is dropped ends too.
        let Some(slot) = s.all.get_mut(&n) else {
            return;
        };
        if slot.end || closing {
            run.kill();
        }
        slot.run = Some(run);
    }

    /// None: it is not there.
    fn with<R>(&self, n: u64, f: impl FnOnce(&mut Run) -> R) -> Option<R> {
        self.slots().all.get_mut(&n)?.run.as_mut().map(f)
    }

    fn kill(&self, n: u64) {
        if let Some(slot) = self.slots().all.get_mut(&n) {
            slot.end = true;
            if let Some(r) = &mut slot.run {
                r.kill();
            }
        }
    }

    /// Nobody wants what it does any more.
    fn unwanted(&self, n: u64) -> bool {
        let s = self.slots();
        s.closing || s.all.get(&n).is_none_or(|slot| slot.end)
    }

    /// It is really gone, or never started.
    fn gone(&self, n: u64) {
        let slot = self.slots().all.remove(&n);
        self.fewer.notify_all();
        drop(slot);
    }

    /// Flare closes: all of them end, and none starts any more. It waits for nothing.
    pub fn close(&self) {
        let mut s = self.slots();
        s.closing = true;
        for run in s.all.values_mut().filter_map(|s| s.run.as_mut()) {
            run.kill();
        }
    }

    /// Waits until all of them are gone, `max` at most. After [`Runs::close`], in the wait that Flare's end has for its
    /// shells.
    pub fn wait(&self, max: Duration) -> bool {
        let until = Instant::now() + max;
        let mut s = self.slots();
        while !s.all.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            // sync-ok: the end of the app only, inside its one wait for the shells
            let r = self.fewer.wait_timeout(s, left);
            s = r.unwrap_or_else(PoisonError::into_inner).0;
        }
        true
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.slots().all.len()
    }
}

// ---- one chat --------------------------------------------------------------------------------------------------------

/// Where the agent's process is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// None runs. The next message starts one.
    Off,
    /// Its tab's shell is not up yet, since this time.
    Shell(u64),
    /// The disk is looked at: the program, and whether the folder is trusted.
    Look,
    /// The person is asked about the folder.
    Folder,
    Start,
    On,
    /// It was told to end, or said its last word. Nothing starts before it is gone.
    End,
}

/// How far the chat is with what was said in its session before.
enum Old {
    /// All of it is here, or there was none.
    All,
    /// A part is being read, by the worker with this number.
    Reading(u64),
    /// There is more.
    More(Before),
}

pub struct Talk {
    agent: AgentKind,
    pub chat: Chat,
    pub head: Head,
    /// What the person typed and did not send.
    pub draft: String,
    /// The words at the end of `draft` that Flare put there while the page did not show this chat: what the page says of
    /// the draft meanwhile was written without them.
    added: String,
    folder: String,
    /// The session to go on with: one that a message was taken in.
    session: Option<String>,
    old: Old,
    step: Step,
    /// The number of the start that `step` is about.
    n: u64,
    /// What this process writes to. After a `/clear` it is two: nobody says when it has stopped with the first.
    tickets: Vec<(String, Ticket)>,
    /// The messages for a process that is not up yet: id and words.
    waits: Vec<(String, String)>,
    parts: Option<Parts>,
    program: Option<PathBuf>,
    /// The folder as the agent is to hear it.
    place: Option<PathBuf>,
    /// A message was taken since the start.
    took: bool,
    /// Work may go on behind the turns.
    behind: bool,
    /// Compact, and then end, once the turn is over.
    then_compact: bool,
    then_end: bool,
    /// How the last turn ended, until [`Desk::says`] tells it, and why it failed.
    ended: Option<ChatMark>,
    why: Option<String>,
    /// What was told last, with the question's id.
    told: Option<(ChatMark, Option<String>)>,
    /// Its limit is used up, and the chat has not said when it resets.
    limited: bool,
    /// When the limit that ended the last turn resets, as Codex itself said it (Claude does not).
    resets: Option<i64>,
    /// When something happened last, and when it was told to end.
    last: u64,
    ending: Option<u64>,
    /// The number of the process that reads the "/" list.
    listing: Option<u64>,
    /// The list waits for the tab's shell, since this time.
    list_from: Option<u64>,
    /// The mode that the process that starts is to have, and since when it was told. Until it says yes it gets no message.
    want: Option<Mode>,
    want_at: Option<u64>,
    /// The mode that the person picked while the process runs, and when. What is said after it waits for the answer.
    picked: Option<(Mode, u64)>,
    /// The mode before the plan mode that is on: a yes to the plan leads back to it.
    before_plan: Option<Mode>,
    /// The session and its mode as they were stored last.
    kept: Option<(String, Mode)>,
    /// The model that this process was started with, when it was one of the person's picks.
    began_with: Option<String>,
}

fn join(had: &mut String, more: &str) {
    if !had.trim().is_empty() {
        had.push_str("\n\n");
        had.push_str(more);
    } else {
        *had = more.to_string();
    }
}

/// What the person can pick before the agent said its own. Only for Claude: Codex's settings decide there.
fn offered(agent: AgentKind) -> Head {
    if agent != AgentKind::Claude {
        return Head::default();
    }
    Head {
        models: page::claude_models(),
        modes: vec![Mode::Ask, Mode::AcceptEdits, Mode::Auto, Mode::Plan],
        plan_modes: vec![Mode::Ask, Mode::AcceptEdits, Mode::Auto],
        ..Head::default()
    }
}

impl Talk {
    fn new(agent: AgentKind, session: Option<String>, folder: &str) -> Self {
        let last = folder.trim_end_matches(['/', '\\']).rsplit(['/', '\\']);
        let last = last.into_iter().next().unwrap_or_default().to_string();
        Self {
            agent,
            chat: match session {
                Some(_) => Chat::goes_on(),
                None => Chat::default(),
            },
            head: Head {
                agent: match agent {
                    AgentKind::Codex => Agent::Codex,
                    _ => Agent::Claude,
                },
                folder: last,
                ..offered(agent)
            },
            draft: String::new(),
            added: String::new(),
            folder: folder.to_string(),
            session,
            old: Old::All,
            step: Step::Off,
            n: 0,
            tickets: Vec::new(),
            waits: Vec::new(),
            parts: None,
            program: None,
            place: None,
            took: false,
            behind: false,
            then_compact: false,
            then_end: false,
            ended: None,
            why: None,
            told: None,
            limited: false,
            resets: None,
            last: 0,
            ending: None,
            listing: None,
            list_from: None,
            want: None,
            want_at: None,
            picked: None,
            before_plan: None,
            kept: None,
            began_with: None,
        }
    }

    /// The mode is `m` from here on.
    fn mode_is(&mut self, m: Mode) {
        if m == Mode::Plan && self.chat.mode != Some(Mode::Plan) {
            self.before_plan.clone_from(&self.chat.mode);
        }
        // The person has it by their own settings: they can come back to it.
        if m == Mode::Bypass && !self.head.modes.contains(&m) {
            self.head.modes.push(m.clone());
        }
        self.chat.apply(Event::Mode(m));
    }

    /// What a yes to a plan leads to when the person names no mode: the one from before the plan, and never one that asks
    /// for less than that.
    fn after_plan(&self) -> Mode {
        let before = match &self.chat.mode {
            Some(Mode::Plan) => &self.before_plan,
            other => other,
        };
        match before {
            // To ask is no less than the first two, but less than one that refuses.
            Some(m @ (Mode::AcceptEdits | Mode::Auto | Mode::DontAsk)) => m.clone(),
            _ => Mode::Ask,
        }
    }

    fn codex(&self) -> bool {
        self.agent == AgentKind::Codex
    }

    /// Flare's own words, with the name of the agent that this chat is with.
    fn words(&self, all: &str) -> String {
        if self.codex() {
            all.replace("Claude", "Codex")
        } else {
            all.to_string()
        }
    }

    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    pub fn folder(&self) -> &str {
        &self.folder
    }

    fn ask_id(&self) -> String {
        format!("flare-folder-{}", self.n)
    }

    /// The process takes messages now: nobody waits for its word about a mode.
    fn hears(&self) -> bool {
        self.step == Step::On && self.want.is_none() && self.picked.is_none()
    }

    /// A turn runs, a question is open, or a message waits.
    fn busy(&self) -> bool {
        self.chat.state() != State::Idle || self.step == Step::Folder
    }

    fn off(&mut self) {
        self.step = Step::Off;
        self.head.starting = false;
        self.parts = None;
        self.program = None;
        self.place = None;
        self.ending = None;
        if self.head.offers == Offers::Asked && self.listing.is_none() {
            self.head.offers = Offers::Failed;
        }
    }

    #[cfg(test)]
    pub fn forget_session(&mut self) {
        self.session = None;
    }

    #[cfg(test)]
    pub fn step(&self) -> Step {
        self.step
    }

    #[cfg(test)]
    pub fn number(&self) -> u64 {
        self.n
    }
}

// ---- all of them -----------------------------------------------------------------------------------------------------

pub struct Desk {
    talks: HashMap<String, Talk>,
    writers: Writers,
    /// The sessions of processes whose tab is closed, until they are gone.
    left: HashMap<u64, Vec<(String, Ticket)>>,
    runs: Arc<Runs>,
    n: u64,
    /// What the page has.
    pub page: Sent,
    out: Outside,
    post: Post,
    acts: Vec<Act>,
}

impl Desk {
    pub fn new(out: Outside, post: Post) -> Self {
        Self {
            talks: HashMap::new(),
            writers: Writers::default(),
            left: HashMap::new(),
            runs: Arc::default(),
            n: 0,
            page: Sent::default(),
            out,
            post,
            acts: Vec::new(),
        }
    }

    pub fn runs(&self) -> Arc<Runs> {
        Arc::clone(&self.runs)
    }

    pub fn has(&self, tab: &str) -> bool {
        self.talks.contains_key(tab)
    }

    pub fn open(&mut self, tab: &str, agent: AgentKind, session: Option<String>, folder: &str) {
        let new = || Talk::new(agent, session, folder);
        self.talks.entry(tab.to_string()).or_insert_with(new);
    }

    /// The chat of `tab` was just opened: what was said in its session before is read. `claude`: where Claude may keep it.
    /// Codex keeps its own in another way, and nothing here reads it yet.
    pub fn reads_past(&mut self, tab: &str, claude: Vec<PathBuf>) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        if let (AgentKind::Claude, Some(session)) = (t.agent, t.session.clone()) {
            t.head.loading = true;
            let folder = t.folder.clone();
            self.read(tab, Where::Newest(claude, folder, session));
        }
    }

    fn read(&mut self, tab: &str, of: Where) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        self.n += 1;
        let n = self.n;
        t.old = Old::Reading(n);
        let (past, post, tab_id) = (
            Arc::clone(&self.out.past),
            Arc::clone(&self.post),
            tab.to_string(),
        );
        let reads = worker("flare-chat-past", move || {
            let past = past(&of);
            say(&post, ChatMsg::Past(tab_id, n, past));
        });
        if !reads {
            self.past(tab, n, None);
        }
    }

    /// A part of what was said before was read.
    pub fn past(&mut self, tab: &str, n: u64, past: Option<Past>) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        if !matches!(t.old, Old::Reading(of) if of == n) {
            return;
        }
        let newest = std::mem::take(&mut t.head.loading);
        let more = past.as_ref().filter(|p| p.items.is_empty());
        if let Some(before) = more.and_then(|p| p.before.clone()) {
            // Nothing in this part is to be drawn: the page would wait for it for ever.
            t.head.loading = newest;
            if newest {
                t.chat.begins = past.and_then(|p| p.first);
            }
            self.read(tab, Where::Older(before));
            return;
        }
        // The session has something in it, so a file with nothing that is known is one that cannot be read.
        let none = |p: &Past| newest && p.items.is_empty() && p.before.is_none();
        t.old = Old::All;
        match past.filter(|p| !none(p)) {
            Some(p) => {
                t.chat.before(p.items, p.before.is_some());
                if newest {
                    // The title is not to change with each part.
                    let title = Some(page::title_of(&t.chat)).filter(|t| !t.is_empty());
                    t.chat.begins = p.first.or(title);
                }
                if let Some(b) = p.before {
                    t.old = Old::More(b);
                }
            }
            None => t.chat.before(vec![Item::Note(PAST_NO.to_string())], false),
        }
        self.acts.push(Act::Past(tab.to_string()));
        self.touch(tab);
    }

    pub fn talk(&self, tab: &str) -> Option<&Talk> {
        self.talks.get(tab)
    }

    pub fn talk_mut(&mut self, tab: &str) -> Option<&mut Talk> {
        self.talks.get_mut(tab)
    }

    /// What the agent of `tab` does now, for the tab's mark, and what it asks. None: nothing new.
    pub fn says(&mut self, tab: &str) -> Option<(ChatMark, Option<ChatAsk>)> {
        let t = self.talks.get_mut(tab)?;
        let mut ask = None;
        let mark = match t.chat.state() {
            State::NeedsYou => {
                ask = t.chat.asks.first().map(ask_of);
                ChatMark::Question
            }
            State::Working => {
                (t.ended, t.limited) = (None, false);
                ChatMark::Working
            }
            State::Idle => match (t.ended.take(), &t.told) {
                (Some(end), _) => {
                    t.limited = end
                        == ChatMark::Failed {
                            kind: Some(LIMIT.into()),
                        };
                    t.told = None;
                    end
                }
                // It ended with no word about how.
                (None, Some((ChatMark::Working | ChatMark::Question, _))) => ChatMark::Stopped,
                (None, _) => return None,
            },
        };
        let told = Some((mark.clone(), ask.as_ref().map(|a| a.id.clone())));
        if t.told == told {
            return None;
        }
        t.told = told;
        Some((mark, ask))
    }

    /// How much of its context `tab` uses, in percent, as the agent said it. None: not known now.
    pub fn context(&self, tab: &str) -> Option<f32> {
        let u = self.talks.get(tab)?.chat.usage;
        let (used, max) = (u.context?, u.window.filter(|w| *w > 0)?);
        Some((used as f64 * 100.0 / max as f64).clamp(0.0, 100.0) as f32)
    }

    /// The id of the model that answers in `tab`, once it is known.
    pub fn model(&self, tab: &str) -> Option<&str> {
        let c = &self.talks.get(tab)?.chat;
        c.model_pick().or(Some(&c.model)).filter(|m| !m.is_empty())
    }

    /// The same by the name that people know.
    pub fn model_name(&self, tab: &str) -> Option<String> {
        Some(self.talks.get(tab)?.head.name_of_model(self.model(tab)?))
    }

    /// The chat of `tab` was just opened, and its session had this mode the last time.
    pub fn mode_was(&mut self, tab: &str, mode: Mode) {
        if let Some(t) = self.talks.get_mut(tab)
            && let Some(session) = t.session.clone()
        {
            t.kept = Some((session, mode.clone()));
            t.mode_is(mode);
        }
    }

    /// The chats that stopped at a limit and did not say yet when it resets.
    pub fn limited(&self) -> Vec<String> {
        let all = self.talks.iter().filter(|(_, t)| t.limited);
        all.map(|(id, _)| id.clone()).collect()
    }

    /// The chat is with Codex. Claude's accounts and limits say nothing about it.
    pub fn is_codex(&self, tab: &str) -> bool {
        self.talks.get(tab).is_some_and(Talk::codex)
    }

    /// When the limit of `tab` resets, as its agent said it.
    pub fn resets(&self, tab: &str) -> Option<i64> {
        self.talks.get(tab)?.resets
    }

    /// A line of Flare's own about that.
    pub fn limit_note(&mut self, tab: &str, words: &str) {
        if let Some(t) = self.talks.get_mut(tab) {
            t.limited = false;
            t.chat.note(words);
            self.touch(tab);
        }
    }

    /// The account of `tab` is to change: a process that rests ends. True: none runs, so the next one can have the new
    /// account. One that works, asks, or left work behind goes on until it rests.
    pub fn rests(&mut self, tab: &str, now: u64) -> bool {
        let Some(t) = self.talks.get(tab) else {
            return true;
        };
        if t.step == Step::On && !t.busy() && !t.behind {
            self.finish(tab, now);
            self.touch(tab);
        }
        self.talks
            .get(tab)
            .is_some_and(|t| matches!(t.step, Step::Off | Step::Shell(_)))
    }

    /// What the page needs to hear of `tab`, which it shows.
    pub fn news(&mut self, tab: &str, now: u64) -> Vec<serde_json::Value> {
        let Some(t) = self.talks.get_mut(tab) else {
            return Vec::new();
        };
        t.chat.tick(now);
        self.page.news(&t.chat, &t.head)
    }

    /// The items before those that the page has. None: they are not here, and are read now when there are any.
    pub fn older(&mut self, tab: &str) -> Option<serde_json::Value> {
        let t = self
            .talks
            .get_mut(tab)
            .filter(|_| self.page.chat() == tab)?;
        let here = self.page.older(&t.chat);
        if here.is_none()
            && let Old::More(before) = &t.old
        {
            let before = before.clone();
            self.read(tab, Where::Older(before));
        }
        here
    }

    /// The same, right after they came.
    pub fn came(&mut self, tab: &str) -> Option<serde_json::Value> {
        let t = self.talks.get(tab).filter(|_| self.page.chat() == tab)?;
        self.page.older(&t.chat)
    }

    /// The chats that wait for their tab's shell.
    pub fn waiting(&self) -> Vec<String> {
        let all = self.talks.iter();
        all.filter(|(_, t)| matches!(t.step, Step::Shell(_)))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The chats whose "/" list waits for it.
    pub fn lists_waiting(&self) -> Vec<String> {
        let all = self.talks.iter().filter(|(_, t)| t.list_from.is_some());
        all.map(|(id, _)| id.clone()).collect()
    }

    pub fn acts(&mut self) -> Vec<Act> {
        std::mem::take(&mut self.acts)
    }

    fn touch(&mut self, tab: &str) {
        self.acts.push(Act::Touch(tab.to_string()));
    }

    /// Words for the field of `tab`, when no page shows it.
    pub fn draft_more(&mut self, tab: &str, words: &str) {
        if let Some(t) = self.talks.get_mut(tab) {
            join(&mut t.draft, words);
            join(&mut t.added, words);
        }
    }

    /// The page says that the draft of `tab` is `text` now, or that it was sent (""). It may have said so just before it
    /// went to another chat: what Flare put in the draft since then stays behind it.
    pub fn draft_is(&mut self, tab: &str, text: String) {
        if let Some(t) = self.talks.get_mut(tab) {
            t.draft = text;
            if !t.added.is_empty() {
                join(&mut t.draft, &t.added);
            }
        }
    }

    /// The page shows `tab` from now on and gets its draft: all of it is the page's to say.
    pub fn draft_shown(&mut self, tab: &str) -> String {
        let Some(t) = self.talks.get_mut(tab) else {
            return String::new();
        };
        t.added.clear();
        t.draft.clone()
    }

    // ---- what the person does ---------------------------------------------------------------------------------------

    /// A message. It starts the agent when none runs.
    pub fn say(&mut self, tab: &str, text: &str, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        let id = uuid::Uuid::new_v4().to_string();
        t.chat.tick(now);
        t.chat.sent_with(&id, text, Vec::new());
        t.last = now;
        t.then_end = false;
        if t.hears() {
            if t.give(&self.runs, &id, text) {
                self.touch(tab);
                return;
            }
            // It ends just now: the message is for the next one.
            t.step = Step::End;
        }
        t.waits.push((id, text.to_string()));
        if t.step == Step::Off {
            self.begin(tab, now);
        }
        self.touch(tab);
    }

    /// The turn stops. Before the agent is up the start does, and the messages come back.
    pub fn stop(&mut self, tab: &str, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        t.chat.tick(now);
        (t.then_compact, t.then_end) = (false, false);
        // While it has not said yes to a mode, the messages are still here.
        if t.step == Step::On && t.waits.is_empty() {
            self.runs.with(t.n, Run::stop);
            return;
        }
        if t.waits.is_empty() {
            return;
        }
        // A turn that runs says its end itself.
        let runs = t.step == Step::On && self.runs.with(t.n, Run::stop) == Some(true);
        for (id, _) in t.waits.drain(..) {
            if runs {
                t.chat.kept_back(&id);
            } else {
                t.chat.apply(Event::NotTaken(id));
            }
        }
        if !runs {
            t.chat.apply(Event::TurnEnd(End::Stopped));
            t.ended = Some(ChatMark::Stopped);
        }
        match t.step {
            Step::Start => {
                self.runs.kill(t.n);
                t.step = Step::End;
                t.head.starting = false;
            }
            Step::Shell(_) | Step::Look | Step::Folder => t.off(),
            Step::Off | Step::On | Step::End => {}
        }
        self.give_back(tab);
        self.touch(tab);
    }

    /// The person's answer to the question `id` of this chat. Only an open one of its own takes it, and only once.
    pub fn reply(&mut self, tab: &str, id: &str, how: &Reply, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        t.chat.tick(now);
        let takes = t.head.takes(&t.chat, id, how);
        if takes && t.step == Step::Folder && id == t.ask_id() {
            self.folder(tab, how, now);
            return;
        }
        // A yes to a plan with no mode leaves it to Claude, which may take the loosest: Flare names the mode.
        let plan = |a: &Ask| a.id == id && matches!(a.kind, AskKind::Plan { .. });
        let named = (*how == Reply::Allow && t.chat.asks.iter().any(plan))
            .then(|| Reply::AllowAs(t.after_plan()));
        let how = named.as_ref().unwrap_or(how);
        let went =
            takes && t.step == Step::On && self.runs.with(t.n, |r| r.reply(id, how)) == Some(true);
        if went {
            t.chat.replied(id, how);
            t.last = now;
            if let Reply::AllowAs(m) = how {
                t.mode_is(m.clone());
                let newer = t.picked.take().is_some();
                self.keep_mode(tab);
                if newer {
                    self.hand_over(tab);
                }
            }
            self.touch(tab);
        } else if let Reply::DenyWith(words) = how {
            // The question is gone, but not what the person wrote.
            self.acts.push(Act::Words(tab.to_string(), words.clone()));
        }
    }

    fn folder(&mut self, tab: &str, how: &Reply, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        t.chat.answered(&t.ask_id());
        if *how == Reply::Allow {
            self.acts.push(Act::Trust(t.folder.clone()));
            self.start(tab, now);
        } else {
            self.fail(tab, FOLDER_NO);
            if let Reply::DenyWith(words) = how {
                self.acts.push(Act::Words(tab.to_string(), words.clone()));
            }
        }
        self.touch(tab);
    }

    /// The person picked a model. It answers from the next message on, also when no agent runs yet.
    pub fn pick_model(&mut self, tab: &str, id: &str) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        if !t.head.offers_model(id) {
            return;
        }
        t.chat.pick_model(id);
        if t.step == Step::On {
            // One that ends just now hears nothing: the next one starts with the pick.
            self.runs.with(t.n, |r| r.model(id));
        }
        self.touch(tab);
    }

    /// The person picked a mode. While an agent runs it is on when that one says so; before that, the agent starts with it.
    pub fn pick_mode(&mut self, tab: &str, id: &str, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        let Some(m) = t.head.offers_mode(id) else {
            return;
        };
        let on = t.step == Step::On;
        if on && self.runs.with(t.n, |r| r.mode(&m)) == Some(true) {
            t.last = now;
            if t.want.is_some() {
                (t.want, t.want_at) = (Some(m), Some(now));
            } else {
                t.picked = Some((m, now));
            }
        } else {
            if t.step == Step::Start {
                t.want = Some(m.clone());
            }
            // This one is newer than one that got no answer.
            t.picked = None;
            t.mode_is(m);
            self.keep_mode(tab);
        }
        self.touch(tab);
    }

    /// The session's mode is stored when it changed.
    fn keep_mode(&mut self, tab: &str) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        let (Some(session), Some(mode)) = (t.session.clone(), t.chat.mode.clone()) else {
            return;
        };
        let now = (session, mode);
        if t.kept.as_ref() != Some(&now) {
            t.kept = Some(now.clone());
            self.acts.push(Act::Mode(now.0, now.1));
        }
    }

    /// The person typed "/" and there is no list yet.
    pub fn commands(&mut self, tab: &str) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        if t.head.offers == Offers::Asked || t.listing.is_some() {
            return;
        }
        t.head.offers = match t.step {
            // It has said its list, or says it by itself in a moment.
            _ if !t.chat.commands.is_empty() => Offers::Ready,
            // Nobody said yes to this folder yet: nothing runs in it.
            Step::Folder => Offers::Failed,
            Step::Shell(_) | Step::Look | Step::Start | Step::On if !t.codex() => Offers::Asked,
            // A Codex that runs never says its list.
            _ => {
                self.acts.push(Act::List(tab.to_string()));
                Offers::Asked
            }
        };
        self.touch(tab);
    }

    /// What Flare itself gives the chat, by [`ChatPort`].
    pub fn port(&mut self, tab: &str, what: &PortDo, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        match what {
            PortDo::Draft(words) => {
                self.acts.push(Act::Insert(tab.to_string(), words.clone()));
            }
            PortDo::Message(words) => self.say(tab, words, now),
            PortDo::Compact if t.busy() => t.then_compact = true,
            PortDo::Compact => self.say(tab, "/compact", now),
            PortDo::End { now: false } if t.busy() => t.then_end = true,
            PortDo::End { .. } => {
                // What runs is stopped first, and what waits comes back: it would start the next one.
                self.stop(tab, now);
                self.finish(tab, now);
                self.touch(tab);
            }
        }
    }

    // ---- a start ----------------------------------------------------------------------------------------------------

    fn begin(&mut self, tab: &str, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        if !matches!(t.agent, AgentKind::Claude | AgentKind::Codex) {
            self.fail(tab, NO_CHAT);
            return;
        }
        t.step = Step::Shell(now);
        t.head.starting = true;
        self.acts.push(Act::Shell(tab.to_string()));
    }

    /// The environment of the tab's shell; None: it does not run yet. False: ask again in a moment.
    pub fn shell(&mut self, tab: &str, parts: Option<Parts>, now: u64) -> bool {
        let Some(t) = self.talks.get_mut(tab) else {
            return true;
        };
        let Step::Shell(since) = t.step else {
            return true;
        };
        // Its own words are in the file as soon as it writes: what was said before is read first.
        if t.head.loading && now.saturating_sub(since) < SHELL_MS {
            return false;
        }
        let Some(parts) = parts else {
            if now.saturating_sub(since) < SHELL_MS {
                return false;
            }
            self.fail(tab, NO_SHELL);
            return true;
        };
        if parts.taken {
            self.fail(tab, SESSION_BUSY);
            return true;
        }
        self.n += 1;
        (t.step, t.n) = (Step::Look, self.n);
        let (out, post, tab_id, n) = (
            self.out.clone(),
            Arc::clone(&self.post),
            tab.to_string(),
            t.n,
        );
        let (home, folder, known) = (parts.home.clone(), t.folder.clone(), parts.trusted);
        let codex = t.codex();
        let config = config_of(&parts);
        t.parts = Some(parts);
        let looks = worker("flare-chat-look", move || {
            let program = out.finds(codex, &home);
            let there = start_folder(Path::new(&folder));
            let trusted = known || (out.trusts)(config.as_deref(), &home, &folder);
            let look = Look {
                program,
                folder: there,
                trusted,
            };
            say(&post, ChatMsg::Looked(tab_id, n, look));
        });
        if !looks {
            self.fail(tab, NOT_STARTED);
        }
        true
    }

    pub fn looked(&mut self, tab: &str, n: u64, look: Look, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        if t.step != Step::Look || t.n != n {
            return;
        }
        let Some(program) = look.program else {
            self.fail(tab, NOT_FOUND);
            return;
        };
        let place = match look.folder {
            Ok(place) => place,
            Err(Bad::Missing) => return self.fail(tab, NO_FOLDER),
            Err(Bad::TooLong) => return self.fail(tab, LONG_FOLDER),
        };
        (t.program, t.place) = (Some(program), Some(place));
        if look.trusted {
            self.start(tab, now);
            return;
        }
        t.step = Step::Folder;
        t.head.starting = false;
        if t.head.offers == Offers::Asked {
            t.head.offers = Offers::Failed;
        }
        t.chat.tick(now);
        let (title, why) = (t.words(FOLDER_ASK), t.words(FOLDER_WHY));
        t.chat.apply(Event::Ask(Ask {
            id: t.ask_id(),
            kind: AskKind::Permission {
                tool: "folder".into(),
                title,
                detail: vec![("folder".into(), t.folder.clone()), ("note".into(), why)],
                for_chat: Vec::new(),
            },
        }));
        self.touch(tab);
    }

    fn start(&mut self, tab: &str, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        let (Some(program), Some(parts), Some(folder)) =
            (t.program.take(), t.parts.take(), t.place.take())
        else {
            self.fail(tab, NOT_STARTED);
            return;
        };
        let resume = t.session.is_some();
        // A new session has its name from Flare with Claude. Codex names its own once it is up ([`Desk::writes_to`]).
        let new = || (!t.codex()).then(|| uuid::Uuid::new_v4().to_string());
        let session = t.session.clone().or_else(new);
        if let Some(session) = &session {
            match self.writers.take(session, Side::Chat) {
                Take::Yours(ticket) => t.tickets.push((session.clone(), ticket)),
                Take::Wait { mine, .. } => {
                    self.writers.no_more(mine);
                    self.fail(tab, SESSION_BUSY);
                    return;
                }
                Take::Busy { .. } => {
                    self.fail(tab, SESSION_BUSY);
                    return;
                }
            }
        }
        if !self.runs.begin(t.n) {
            return;
        }
        t.step = Step::Start;
        t.head.starting = true;
        t.last = now;
        (t.took, t.behind, t.ending) = (false, false, None);
        // Only Claude has models and modes to pick from here.
        (t.want, t.want_at) = (t.chat.mode.clone().filter(|_| !t.codex()), None);
        // "default" is a word for a running one only.
        let pick = t
            .chat
            .model_pick()
            .filter(|m| !t.codex() && *m != "default");
        t.began_with = pick.map(String::from);
        let (args, talk): (_, Box<dyn flare_chat::run::Talk>) = if t.codex() {
            let start = codex::Start {
                session,
                folder: folder.to_string_lossy().into_owned(),
                client: "Flare".into(),
                ..codex::Start::default()
            };
            (start.args(), Box::new(Codex::new(start)))
        } else {
            let switch = parts.plugin.as_ref().is_some_and(|p| p.account_switch);
            let start = Start {
                session: session.unwrap_or_default(),
                resume,
                model: t.began_with.clone(),
                mode: t.want.clone(),
                // As a resume in a terminal (rule 1543).
                extra: (resume && switch)
                    .then(|| ACCOUNT_SWITCH.to_string())
                    .into_iter()
                    .collect(),
                ..Start::default()
            };
            (start.args(), Box::new(ClaudeTalk::default()))
        };
        let args = (self.out.args)(args);
        let (runs, post, n) = (Arc::clone(&self.runs), Arc::clone(&self.post), t.n);
        let tab_id = tab.to_string();
        let starts = worker("flare-chat-start", move || {
            let place = Place {
                program,
                folder,
                env: env_of(&parts, true),
            };
            let (its, says, of) = (Arc::clone(&runs), Arc::clone(&post), tab_id.clone());
            let on = move |e: Event| {
                if e == Event::Gone {
                    its.gone(n);
                }
                say(&says, ChatMsg::Event(of.clone(), n, e));
            };
            let run = Run::start(&place, &args, talk, on);
            let ok = run.is_ok();
            match run {
                Ok(run) => runs.put(n, run),
                Err(e) => {
                    log::warn!("a chat's agent did not start: {:?}", e.kind());
                    runs.gone(n);
                }
            }
            say(&post, ChatMsg::Started(tab_id, n, ok));
        });
        if !starts {
            self.runs.gone(t.n);
            self.free(tab);
            self.fail(tab, NOT_STARTED);
        }
    }

    pub fn started(&mut self, tab: &str, n: u64, ok: bool, now: u64) {
        if !ok {
            self.free_left(n);
        }
        let Some(t) = self.talks.get_mut(tab).filter(|t| t.n == n) else {
            return;
        };
        if !ok {
            self.free(tab);
            // A stop came first: what was said since then is for the next one.
            if self.talks.get(tab).is_some_and(|t| t.step == Step::End) {
                self.over(tab, now);
            } else {
                self.fail(tab, NOT_STARTED);
            }
            return;
        }
        // Stopped by now, or over already.
        if t.step != Step::Start {
            return;
        }
        t.step = Step::On;
        t.head.starting = false;
        t.last = now;
        if let Some(pick) = t.chat.model_pick().map(String::from) {
            if t.began_with.as_ref() == Some(&pick) {
                t.chat.apply(Event::Model(pick));
            } else {
                self.runs.with(n, |r| r.model(&pick));
            }
        }
        if let Some(m) = t.want.clone() {
            t.want_at = Some(now);
            if self.runs.with(n, |r| r.mode(&m)) != Some(true) {
                // It died already, and its last word gives the messages back.
                self.touch(tab);
                return;
            }
        } else {
            self.hand_over(tab);
        }
        self.touch(tab);
    }

    /// The process that starts says something about its mode.
    fn mode_said(&mut self, tab: &str, m: Mode) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        // One that is to end has no say in the mode of the next one.
        if t.step == Step::End {
            return;
        }
        if t.want.is_some() {
            // What it began with: it was told another one, or is told in a moment.
            if t.want.as_ref() != Some(&m) || t.want_at.is_none() {
                return;
            }
            (t.want, t.want_at) = (None, None);
            t.mode_is(m);
            self.keep_mode(tab);
            self.hand_over(tab);
            return;
        }
        let yes = t.picked.take_if(|(p, _)| *p == m).is_some();
        t.mode_is(m);
        self.keep_mode(tab);
        if yes {
            self.hand_over(tab);
        }
    }

    /// The process that runs does not take the mode `m`, which the person picked. What was said after the pick goes on only
    /// when the mode that stays asks for no less.
    fn pick_refused(&mut self, tab: &str, m: &Mode, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        if t.picked.take_if(|(p, _)| p == m).is_none() {
            return;
        }
        let less = matches!(m, Mode::AcceptEdits | Mode::Auto | Mode::Bypass);
        let stays = matches!(t.chat.mode, Some(Mode::Ask | Mode::Plan | Mode::DontAsk));
        if less && stays {
            self.hand_over(tab);
        } else {
            self.hold_back(tab, now);
        }
    }

    /// The messages that wait for a word about the mode come back, and the turn that runs goes on.
    fn hold_back(&mut self, tab: &str, now: u64) {
        if let Some(t) = self.talks.get_mut(tab) {
            for (id, _) in t.waits.drain(..) {
                t.chat.kept_back(&id);
            }
        }
        self.give_back(tab);
        // What was put off because of them waits for nothing now.
        self.after_turn(tab, now);
        self.touch(tab);
    }

    /// The process that starts does not take the mode `m`. True: it was the one that the messages wait for.
    fn mode_refused(&mut self, tab: &str, m: &Mode, now: u64) -> bool {
        let Some(t) = self.talks.get_mut(tab) else {
            return false;
        };
        if t.step != Step::On || t.want.as_ref() != Some(m) {
            return false;
        }
        // Asking about everything is never looser than these. Than the others it is.
        let less = matches!(m, Mode::AcceptEdits | Mode::Auto | Mode::Bypass);
        if less && self.runs.with(t.n, |r| r.mode(&Mode::Ask)) == Some(true) {
            (t.want, t.want_at) = (Some(Mode::Ask), Some(now));
            let (was, is) = (page::mode_name(m), page::mode_name(&Mode::Ask));
            t.chat.note(&format!(
                "{was} is not available here. The mode is {is} now."
            ));
        } else {
            self.mode_fails(tab);
        }
        true
    }

    /// Nothing may be said to a process whose mode nobody knows: it ends, and the messages come back.
    fn mode_fails(&mut self, tab: &str) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        self.runs.kill(t.n);
        (t.want, t.want_at) = (None, None);
        (t.then_compact, t.then_end) = (false, false);
        t.step = Step::End;
        // With no message there is nobody to tell.
        let told = !t.waits.is_empty();
        t.waits.clear();
        t.ended = told.then_some(ChatMark::Failed { kind: None });
        t.chat.apply(Event::Closed {
            error: told.then(|| MODE_NO.to_string()),
        });
        self.give_back(tab);
        self.touch(tab);
    }

    /// The messages that waited for the process go to it, in their order.
    fn hand_over(&mut self, tab: &str) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        while let Some((id, text)) = t.waits.first().cloned() {
            if !t.give(&self.runs, &id, &text) {
                // It died already: its last word is on its way, and gives the messages back.
                return;
            }
            t.waits.remove(0);
        }
    }

    /// It cannot start, and the chat says why. The messages come back.
    fn fail(&mut self, tab: &str, why: &str) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        t.waits.clear();
        (t.then_compact, t.then_end) = (false, false);
        // The person's own no is no failure.
        t.ended = Some(match why {
            FOLDER_NO => ChatMark::Stopped,
            _ => ChatMark::Failed { kind: None },
        });
        t.off();
        let error = Some(t.words(why));
        t.chat.apply(Event::Closed { error });
        self.give_back(tab);
        self.touch(tab);
    }

    fn give_back(&mut self, tab: &str) {
        if let Some(t) = self.talks.get_mut(tab) {
            let all = t.chat.take_unsent();
            if !all.is_empty() {
                self.acts.push(Act::Back(tab.to_string(), all));
            }
        }
    }

    // ---- what the agent says ------------------------------------------------------------------------------------------

    pub fn event(&mut self, tab: &str, n: u64, e: Event, now: u64) {
        let Some(t) = self.talks.get_mut(tab).filter(|t| t.n == n) else {
            if e == Event::Gone {
                self.free_left(n);
            }
            return;
        };
        t.chat.tick(now);
        t.last = now;
        match e {
            Event::Gone => {
                self.free(tab);
                self.over(tab, now);
            }
            Event::Closed { error } => self.closed(tab, error),
            Event::Session(id) => {
                t.chat.apply(Event::Session(id.clone()));
                self.writes_to(tab, &id);
            }
            Event::Ready { session, model } => {
                let id = session.clone();
                t.head.model.clone_from(&model);
                t.chat.apply(Event::Ready { session, model });
                self.writes_to(tab, &id);
            }
            Event::Took(id) => {
                (t.took, t.resets) = (true, None);
                t.chat.apply(Event::Took(id));
                self.save(tab);
            }
            Event::Behind(on) => t.behind = on,
            Event::Commands(all) => {
                t.head.offers = Offers::Ready;
                t.chat.apply(Event::Commands(all));
            }
            Event::Models(all) => t.head.set_models(&all),
            Event::Mode(m) => self.mode_said(tab, m),
            Event::Refused(Refusal::Mode { mode, why }) => {
                if !self.mode_refused(tab, &mode, now)
                    && let Some(t) = self.talks.get_mut(tab)
                {
                    let of = mode.clone();
                    t.chat.apply(Event::Refused(Refusal::Mode { mode, why }));
                    self.pick_refused(tab, &of, now);
                }
            }
            Event::Why(why) => t.why = Some(why),
            Event::Resets(at) => t.resets = Some(at),
            Event::TurnEnd(end) => {
                let kind = t.why.take();
                match &end {
                    End::Failed(_) => t.ended = Some(ChatMark::Failed { kind }),
                    End::Stopped => t.ended = Some(ChatMark::Stopped),
                    // A turn of its own that did nothing (after a resume) ends no work.
                    End::Done if t.chat.state() != State::Idle => t.ended = Some(ChatMark::Done),
                    End::Done => {}
                }
                t.chat.apply(Event::TurnEnd(end));
                self.give_back(tab);
                self.after_turn(tab, now);
            }
            e => t.chat.apply(e),
        }
        self.touch(tab);
    }

    /// What was put off until the turn is over.
    fn after_turn(&mut self, tab: &str, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        if t.busy() || t.step != Step::On {
            return;
        }
        if std::mem::take(&mut t.then_compact) {
            let end = std::mem::take(&mut t.then_end);
            self.say(tab, "/compact", now);
            if let Some(t) = self.talks.get_mut(tab) {
                t.then_end = end;
            }
        } else if std::mem::take(&mut t.then_end) {
            self.finish(tab, now);
        }
    }

    /// The process writes to the session `id`. What it wrote to before stays its own until it is gone: nothing says that it
    /// has stopped with it. When another tab has the new one, the process ends.
    fn writes_to(&mut self, tab: &str, id: &str) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        if id.is_empty() {
            return;
        }
        if t.tickets.iter().any(|(s, _)| s == id) {
            // A message may have been taken before the session had its name.
            self.save(tab);
            return;
        }
        match self.writers.take(id, Side::Chat) {
            Take::Yours(ticket) => {
                t.tickets.push((id.to_string(), ticket));
                self.save(tab);
            }
            Take::Wait { mine, .. } => {
                self.writers.no_more(mine);
                self.runs.kill(t.n);
            }
            Take::Busy { .. } => self.runs.kill(t.n),
        }
    }

    /// The tab comes back with this session. Not before a message was taken in it: until then there is nothing to go on
    /// with.
    fn save(&mut self, tab: &str) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        let id = t.chat.session.clone();
        if t.took && !id.is_empty() && t.session.as_deref() != Some(&id) {
            t.session = Some(id.clone());
            self.acts.push(Act::Save(tab.to_string(), Some(id)));
        }
        self.keep_mode(tab);
    }

    fn closed(&mut self, tab: &str, error: Option<String>) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        // One that was told to end makes room for the next one, and what was said meanwhile is for that one. One that died by
        // itself starts nothing: it would die again and again.
        if t.step != Step::End {
            t.waits.clear();
        }
        if t.chat.state() != State::Idle {
            t.ended = Some(match t.step {
                Step::End => ChatMark::Stopped,
                _ => ChatMark::Failed { kind: None },
            });
        }
        t.why = None;
        t.step = Step::End;
        t.head.starting = false;
        t.behind = false;
        (t.want, t.want_at) = (None, None);
        // It ended before its word about the mode: the next one is told that one.
        if let Some((m, _)) = t.picked.take() {
            t.mode_is(m);
        }
        // They were for the turn that is over now, not for one of the next process.
        (t.then_compact, t.then_end) = (false, false);
        let error = match error.as_deref().and_then(lost) {
            Some(Lost::Unknown) if t.session.is_some() => {
                t.session = None;
                self.acts.push(Act::Save(tab.to_string(), None));
                Some(t.words(SESSION_LOST))
            }
            // Claude is never told to begin a session that is there, so this is Codex's: another Codex has it open.
            Some(Lost::Taken) if t.codex() => Some(SESSION_BUSY.to_string()),
            _ => error,
        };
        let keep: Vec<String> = t.waits.iter().map(|(id, _)| id.clone()).collect();
        t.chat.closed_before(&keep, error);
        if t.head.offers == Offers::Asked && t.listing.is_none() {
            t.head.offers = Offers::Failed;
        }
        self.keep_mode(tab);
        self.give_back(tab);
    }

    /// The process is gone. What was said meanwhile starts the next one.
    fn over(&mut self, tab: &str, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        t.off();
        if !t.waits.is_empty() {
            self.begin(tab, now);
        }
    }

    fn free(&mut self, tab: &str) {
        let tickets = self
            .talks
            .get_mut(tab)
            .map(|t| std::mem::take(&mut t.tickets));
        for (_, ticket) in tickets.into_iter().flatten() {
            // Nobody waits for a chat's session yet: the switch to the terminal is a later part.
            let _ = self.writers.gone(ticket);
        }
    }

    fn free_left(&mut self, n: u64) {
        for (_, ticket) in self.left.remove(&n).into_iter().flatten() {
            let _ = self.writers.gone(ticket);
        }
    }

    // ---- an end -------------------------------------------------------------------------------------------------------

    /// It ends by itself: its input closes. [`Desk::quiet`] sees to one that does not.
    fn finish(&mut self, tab: &str, now: u64) {
        if let Some(t) = self.talks.get_mut(tab).filter(|t| t.step == Step::On) {
            self.runs.with(t.n, Run::finish);
            (t.step, t.ending) = (Step::End, Some(now));
        }
    }

    /// Ends the processes with nothing to do, and those that were told to end and stay. Gives the ms until it is to be
    /// asked again; None: not before something happens.
    pub fn quiet(&mut self, now: u64) -> Option<u64> {
        let tabs: Vec<String> = self.talks.keys().cloned().collect();
        for tab in &tabs {
            let t = &self.talks[tab];
            if t.due(now) == Some(0) {
                if t.step == Step::On && t.want.is_some() {
                    self.mode_fails(tab);
                } else if t.step == Step::On && t.picked.is_some() {
                    self.pick_unheard(tab, now);
                } else if t.step == Step::On {
                    self.finish(tab, now);
                } else {
                    self.runs.kill(t.n);
                    if let Some(t) = self.talks.get_mut(tab) {
                        t.ending = None;
                    }
                }
            }
        }
        self.due(now)
    }

    /// It said nothing about the mode that the person picked. The one before stays, and nothing waits any longer.
    fn pick_unheard(&mut self, tab: &str, now: u64) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        t.picked = None;
        if !t.waits.is_empty() {
            t.chat.note(MODE_NO);
        }
        self.hold_back(tab, now);
    }

    /// The ms until [`Desk::quiet`] has something to do.
    pub fn due(&self, now: u64) -> Option<u64> {
        self.talks.values().filter_map(|t| t.due(now)).min()
    }

    /// The tab is gone, or shows its terminal: its processes end now.
    pub fn close(&mut self, tab: &str) {
        let Some(t) = self.talks.remove(tab) else {
            return;
        };
        if !t.tickets.is_empty() {
            self.left.insert(t.n, t.tickets);
        }
        self.runs.kill(t.n);
        if let Some(n) = t.listing {
            self.runs.kill(n);
        }
        if self.page.chat() == tab {
            self.page = Sent::default();
        }
    }

    // ---- the "/" list ---------------------------------------------------------------------------------------------------

    /// Reads the list in a short process, in a folder that the person trusts. In any other one nothing starts, and nobody
    /// is asked: the person only typed "/". `parts` as in [`Desk::shell`], and so is the answer.
    pub fn list(&mut self, tab: &str, parts: Option<Parts>, now: u64) -> bool {
        let Some(t) = self.talks.get_mut(tab) else {
            return true;
        };
        let since = *t.list_from.get_or_insert(now);
        // A Claude that starts meanwhile says its own list.
        let rests = matches!(t.step, Step::Off | Step::End);
        let wanted =
            t.head.offers == Offers::Asked && (rests || (t.codex() && t.step != Step::Folder));
        if wanted && parts.is_none() && now.saturating_sub(since) < SHELL_MS {
            return false;
        }
        t.list_from = None;
        if !wanted {
            return true;
        }
        self.n += 1;
        let n = self.n;
        let Some(parts) = parts.filter(|_| self.runs.begin(n)) else {
            t.head.offers = Offers::Failed;
            self.touch(tab);
            return true;
        };
        t.listing = Some(n);
        let (out, post, runs) = (
            self.out.clone(),
            Arc::clone(&self.post),
            Arc::clone(&self.runs),
        );
        let (tab_id, folder, codex) = (tab.to_string(), t.folder.clone(), t.codex());
        let reads = worker("flare-chat-list", move || {
            let there = start_folder(Path::new(&folder)).ok().filter(|_| {
                parts.trusted || (out.trusts)(config_of(&parts).as_deref(), &parts.home, &folder)
            });
            let list = there.and_then(|folder| {
                let place = Place {
                    program: out.finds(codex, &parts.home)?,
                    folder,
                    env: env_of(&parts, false),
                };
                let list = if codex { &out.list_codex } else { &out.list };
                list(&place, &|| runs.unwanted(n))
            });
            runs.gone(n);
            say(&post, ChatMsg::Listed(tab_id, n, list));
        });
        if !reads {
            self.runs.gone(n);
            self.listed(tab, n, None);
        }
        true
    }

    pub fn listed(&mut self, tab: &str, n: u64, list: Option<Offered>) {
        let Some(t) = self.talks.get_mut(tab) else {
            return;
        };
        if t.listing != Some(n) {
            return;
        }
        t.listing = None;
        // A Claude that runs by now said its own, or does so in a moment.
        let says = t.step == Step::On && !t.codex();
        if t.head.offers != Offers::Asked || (list.is_none() && says) {
            return;
        }
        t.head.offers = match list {
            Some(all) => {
                if !all.models.is_empty() {
                    t.head.set_models(&all.models);
                }
                t.chat.apply(Event::Commands(all.commands));
                Offers::Ready
            }
            None => Offers::Failed,
        };
        self.touch(tab);
    }
}

impl Talk {
    /// Hands the agent a message. False: it takes none any more.
    fn give(&self, runs: &Runs, id: &str, text: &str) -> bool {
        let said = offers::said(self.head.agent, &self.chat.commands, text);
        let with = Attachments::default();
        runs.with(self.n, |r| r.say_with(id, &said.text, &with)) == Some(true)
    }

    fn due(&self, now: u64) -> Option<u64> {
        let asked = self.want_at.or(self.picked.as_ref().map(|(_, at)| *at));
        if let (Step::On, Some(at)) = (self.step, asked) {
            return Some((at + MODE_MS).saturating_sub(now));
        }
        match (self.step, self.ending) {
            (Step::On, _) if !self.busy() && !self.behind => {
                Some((self.last + QUIET_MS).saturating_sub(now))
            }
            (Step::End, Some(at)) => Some((at + END_MS).saturating_sub(now)),
            _ => None,
        }
    }
}

/// What the tab says of a question: its words, or what a yes is for. Never the command or the text itself.
fn ask_of(a: &Ask) -> ChatAsk {
    let words = match &a.kind {
        AskKind::Questions(all) => {
            let first = all.first();
            let words = first.map(|q| {
                if q.text.is_empty() {
                    &q.header
                } else {
                    &q.text
                }
            });
            ChatWords::Choice(words.map(|w| w.trim().to_string()).unwrap_or_default())
        }
        AskKind::Permission { title, .. } => ChatWords::Permission(title.clone()),
        AskKind::Plan { .. } => ChatWords::Permission(PLAN_ASK.to_string()),
    };
    ChatAsk {
        id: a.id.clone(),
        words,
    }
}

/// The settings folder that the tab's own account has, or the one that Flare itself was started with.
fn config_of(p: &Parts) -> Option<PathBuf> {
    let own = p.plugin.iter().flat_map(|p| &p.env);
    let is = |(k, _): &&(String, String)| k.eq_ignore_ascii_case(crate::accounts::CLAUDE_VAR);
    let found = own.clone().find(is).or_else(|| p.env.base.iter().find(is));
    found.filter(|(_, v)| !v.is_empty()).map(|(_, v)| v.into())
}

/// All of the agent's variables. `tab`: it speaks for the tab, with the tab's id and secret.
fn env_of(p: &Parts, tab: bool) -> Vec<(String, String)> {
    let (id, ctl) = match tab {
        true => (Some(p.env.tab.as_str()), p.env.ctl.as_ref()),
        false => (None, None),
    };
    environment(
        &p.env.base,
        p.plugin.as_ref(),
        Some(&*p.env.is_ours.0),
        id,
        ctl,
        &[],
    )
}

// ---- what the rest of Flare gives a chat -----------------------------------------------------------------------------

/// [`ChatPort`] of these chats. It looks, queues and returns.
pub struct Port {
    pub desk: std::rc::Rc<std::cell::RefCell<Desk>>,
    pub post: Post,
}

impl ChatPort for Port {
    // Pictures and files are a later part (the plan's 13).
    fn takes_files(&self) -> bool {
        false
    }

    fn send(&self, tab: &str, what: ChatSend<'_>) -> Result<(), &'static str> {
        let desk = self.desk.try_borrow().map_err(|_| CHAT_CANNOT)?;
        let talk = desk.talk(tab);
        let busy = talk.is_some_and(Talk::busy);
        let what = match what {
            ChatSend::Draft(words) => PortDo::Draft(words.to_string()),
            // Flare's own words are for an agent that waits. Whoever sends them tries again later.
            ChatSend::Message(_) if busy => return Err(CHAT_BUSY),
            ChatSend::Message(words) => PortDo::Message(words.to_string()),
            // With no session there is nothing to make smaller.
            // Codex has another word for it than a message.
            ChatSend::Compact if talk.is_some_and(|t| t.session.is_some() && !t.codex()) => {
                PortDo::Compact
            }
            ChatSend::End { now } => PortDo::End { now },
            // Files come with a later part, and a message starts the agent. An answer needs what a plugin was told of the
            // question: nothing tells it of a chat's question yet, so no answer can be for one.
            ChatSend::Compact | ChatSend::Files(_) | ChatSend::Start | ChatSend::Answer { .. } => {
                return Err(CHAT_CANNOT);
            }
        };
        say(&self.post, ChatMsg::Port(tab.to_string(), what));
        Ok(())
    }
}

/// `unsent` for the page, or the words for a stored draft.
pub fn back_words(all: &[Unsent]) -> String {
    let words: Vec<&str> = all.iter().map(|u| u.text.as_str()).collect();
    words.join("\n\n")
}

/// The page's own message for them.
pub fn back_message(tab: &str, all: &[Unsent]) -> Option<serde_json::Value> {
    page::unsent(tab, all)
}
