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
use flare_chat::chat::{State, Unsent};
use flare_chat::claude::{ClaudeTalk, Start};
use flare_chat::codex::{self, Codex};
use flare_chat::folder::{Bad, start_folder};
use flare_chat::page::{self, Agent, Head, Offers, Sent};
use flare_chat::run::{Place, Run, claude_commands, codex_skills, environment};
use flare_chat::writer::{Side, Take, Ticket, Writers};
use flare_chat::{Ask, AskKind, Attachments, Chat, Command, End, Event, Lost, Reply, lost, offers};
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
pub const SESSION_BUSY: &str = "This session is open in another tab. Close it there first.";
pub const SESSION_LOST: &str =
    "Claude does not have this session any more. Your next message starts a new one.";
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
    Listed(String, u64, Option<Vec<Command>>),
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
type Lists = Arc<dyn Fn(&Place, &dyn Fn() -> bool) -> Option<Vec<Command>> + Send + Sync>;

/// What is outside. Each of these runs on a thread of its own; the tests give a stand-in for the agent.
#[derive(Clone)]
pub struct Outside {
    /// The whole path of `claude`, from the home folder.
    pub find: Finds,
    /// If the person trusts a folder in Claude: its settings' folder when the tab has one of its own, the home, the folder.
    pub trusts: Trusts,
    /// The last word on the program's arguments.
    pub args: Args,
    /// Asks a short process for the "/" list. The second one says when nobody wants it any more.
    pub list: Lists,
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
            find_codex: Arc::new(|_| crate::accounts::codex_here()),
            list_codex: Arc::new(|p, enough| codex_skills(p, LIST_MAX, enough).ok()),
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
}

fn join(had: &mut String, more: &str) {
    if !had.trim().is_empty() {
        had.push_str("\n\n");
        had.push_str(more);
    } else {
        *had = more.to_string();
    }
}

impl Talk {
    fn new(agent: AgentKind, session: Option<String>, folder: &str) -> Self {
        let last = folder.trim_end_matches(['/', '\\']).rsplit(['/', '\\']);
        let last = last.into_iter().next().unwrap_or_default().to_string();
        Self {
            agent,
            chat: Chat::default(),
            head: Head {
                agent: match agent {
                    AgentKind::Codex => Agent::Codex,
                    _ => Agent::Claude,
                },
                title: last.clone(),
                folder: last,
                ..Head::default()
            },
            draft: String::new(),
            added: String::new(),
            folder: folder.to_string(),
            session,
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

    pub fn older(&mut self, tab: &str) -> Option<serde_json::Value> {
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
        if t.step == Step::On && t.give(&self.runs, &id, text) {
            self.touch(tab);
            return;
        }
        if t.step == Step::On {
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
        if t.step == Step::On {
            self.runs.with(t.n, Run::stop);
            return;
        }
        if t.waits.is_empty() {
            return;
        }
        for (id, _) in t.waits.drain(..) {
            t.chat.apply(Event::NotTaken(id));
        }
        t.chat.apply(Event::TurnEnd(End::Stopped));
        t.ended = Some(ChatMark::Stopped);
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
        let went =
            takes && t.step == Step::On && self.runs.with(t.n, |r| r.reply(id, how)) == Some(true);
        if went {
            t.chat.replied(id, how);
            t.last = now;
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
                if t.step == Step::On {
                    // What runs is stopped first. That does nothing when nothing runs.
                    self.runs.with(t.n, Run::stop);
                    self.finish(tab, now);
                } else {
                    self.stop(tab, now);
                }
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
        self.hand_over(tab);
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
                if t.step == Step::On {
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

    pub fn listed(&mut self, tab: &str, n: u64, list: Option<Vec<Command>>) {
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
                t.chat.apply(Event::Commands(all));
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
