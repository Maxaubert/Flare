//! The session rows (rules 1380 to 1382, 1720 to 1723; Max, 2026-11-28: "some way for me to close all sessions without
//! closing the tabs ... in one place"; 2026-12-18: the rows for all sessions move to the Flare mark's menu, each tab's
//! menu keeps one "Manage session" flyout): which tabs each row touches, the rows and their counts, the question for
//! busy agents, and the runner that ends, compacts and starts sessions tab by tab.
//!
//! Pure: the window hands in each tab's facts and the time, and carries out the acts the runner returns (keys typed
//! through `TermHandle::session_key`). Nothing here closes a tab or touches a shell's process.
//!
//! Which agents the rows drive: Claude Code, Codex and Antigravity (rule 1813). Ending and compacting type a fixed word
//! into the agent's prompt box and press Enter only once the box shows exactly that word (rule 1381); all three take
//! `/exit` and `/compact`. Any other agent (Gemini too) has no box Flare can read, so its rows are greyed with "Not for
//! this agent".
//!
//! The runner also types a line of Flare's own ([`Runner::say`], the automatic messages): Claude only, never queued, and
//! with more checks than a picked row has, since no person asked for it at that moment.

use std::collections::BTreeMap;

use flare_agent::kinds::{AgentKind, DetectedAgent};
use flare_term::handle::FixedLine;
use flare_term::prompt_keys::{BoxScreen, agent_prompt, agy_note, read_prompt};

use crate::menus_ui::{
    GLYPH_CLOSE, GLYPH_COMPACT, GLYPH_END, GLYPH_FORK, GLYPH_SESSION, GLYPH_START, MenuRowData,
};
use crate::remote_control::{Check, RowView, Tone, all_target, all_view};

/// What the window knows of one tab, read fresh at every step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabFacts {
    pub id: String,
    /// A local shell tab of this window (not hidden, not remote) whose shell is live. Every other field is ignored
    /// when false.
    pub local: bool,
    /// The process poll has answered for the tab at least once: only then does "no agent" mean none.
    pub polled: bool,
    /// Claude Code is the agent here.
    pub claude: bool,
    /// Another agent (Codex, agy, one not known), or an agent armed by its title before the poll said which.
    pub other_agent: bool,
    /// The other agent's kind, when the poll named it. Of a chat: its agent, Claude too.
    pub agent: Option<DetectedAgent>,
    /// A shell tab at all, local or remote (not Settings): it gets the "Manage session" row (rule 1720).
    pub shell_tab: bool,
    /// A remote tab: its rows are greyed with "Remote tab".
    pub remote: bool,
    /// The agent works, or a question is up (an Enter there would answer it).
    pub busy: bool,
    /// Of `busy`: a question is up (the log tells the two apart, rule 1584).
    pub question: bool,
    /// An End the person asked for is under way here. Set for the account moves (rule 1545) and for the Remote Control
    /// rows (rule 1799), where a queued or typed Compact counts too.
    pub held: bool,
    /// A Remote Control job waits or types here: an End, a Compact and an account move wait for it (rule 1799).
    pub rc_job: bool,
    /// The words of a line of Flare's own ([`Runner::say`]) are in the box, or on their way there: an End and a Compact
    /// wait until it is done.
    pub own_line: bool,
    /// The text in the agent's prompt box (Claude's `flare_agent::question::prompt_text`, Codex's and agy's [`box_text`]):
    /// None when no box is on the screen (a picker, a menu, the transcript view, an editor: "/exit" is typed only into an
    /// empty box) or the agent is not one Flare reads.
    pub prompt_box: Option<String>,
    /// Claude shows its "This session belongs to another account" dialog (`n to exit`), with no prompt box.
    pub account_dialog: bool,
    /// The shell reported its prompt after the last key typed in the tab.
    pub at_prompt: bool,
    /// The tab's shell (`pwsh`, `cmd`, `zsh`...), when known.
    pub shell: Option<String>,
    /// The tab's last Claude session id, when known.
    pub session: Option<String>,
    /// The session "Fork session" copies: the last session its hooks or its resume named; after /clear or /resume that is
    /// the old one until the next prompt. Filled only when the tab's menu opens or its row is picked.
    pub fork: Option<String>,
    /// How many prompt reports the shell has made.
    pub prompts: u64,
    /// How full Claude's context is, 0 to 100 (100: it compacts next), from the tab's own status line (rule 1531).
    /// None: not known (no report yet, or the last said null, as just after a compact).
    pub context: Option<u8>,
    /// A remote tab whose host runs Claude there and answers `remote.compact` (rule 1581): it gets the Compact row, and
    /// a pick asks the host. `busy` and `context` are then the host's. Every other field is unset.
    pub remote_compact: bool,
    /// The Claude session the tab's agent is in now. Unlike `session` it goes when the agent leaves: a line of Flare's
    /// own is only for this one.
    pub session_now: Option<String>,
    /// How many times something was typed in the tab, Flare's own typing included, and how long ago the last was (ms;
    /// None: never).
    pub typed: u64,
    pub typed_ago: Option<u64>,
    /// How many prompts the agent's hooks have reported.
    pub prompt_hooks: u64,
    /// How many answers the process poll gave for the tab, and whether the last one says Claude runs there.
    pub looks: u64,
    pub look_claude: bool,
    /// The whole screen was read and asks nothing (no question, permission box, account dialog or Remote Control
    /// screen). Read only for a line of Flare's own; false everywhere else, so a line is never typed on facts that did
    /// not look.
    pub asks_nothing: bool,
    /// The tab is a chat. Its shell has nothing to do with its agent, so `local` is false: nothing is typed, started or
    /// looked for there.
    pub chat: bool,
    /// Of `chat`: Flare has the chat to hand a Compact, an End or a message to.
    pub chat_takes: bool,
}

impl TabFacts {
    /// A chat with Claude that takes Flare's own messages.
    pub fn claude_chat_takes(&self) -> bool {
        self.chat_takes && self.agent == Some(DetectedAgent::Claude)
    }

    /// "End session" and "Compact session" have an agent to go to here: in the terminal, or in the chat.
    fn takes_end(&self) -> bool {
        self.can_end() || self.chat_takes
    }

    /// Claude's prompt box holds unsent text (the tests read it; the runner matches the box itself).
    #[cfg(test)]
    pub fn draft(&self) -> bool {
        self.prompt_box.as_deref().is_some_and(|t| !t.is_empty())
    }

    /// The start line is made for this tab's shell.
    fn can_start(&self) -> bool {
        self.shell
            .as_deref()
            .is_some_and(|s| flare_shells::resume::typed_start_line_prior(s, None, None).is_some())
    }

    /// "End session" and "Compact session" act here: a local Claude, Codex or Antigravity (rule 1813).
    pub fn can_end(&self) -> bool {
        let read = self.agent.and_then(DetectedAgent::resumable);
        self.local && (self.claude || read.is_some())
    }

    /// A local Claude tab: what the Remote Control rows and `remote.compact` act on.
    pub fn claude_here(&self) -> bool {
        self.local && self.claude
    }

    /// "Fork session" acts here: a local Claude in a session Flare knows, in a shell a start line is made for.
    pub fn can_fork(&self) -> bool {
        self.claude_here() && self.can_start() && self.fork.is_some()
    }

    /// Claude itself rests here, in a session that is known, with nothing on its screen that waits for an answer, and
    /// the last look at the processes found it under this shell.
    fn claude_rests(&self) -> bool {
        self.claude_here()
            && !self.remote
            && !self.other_agent
            && !self.busy
            && !self.rc_job
            && !self.at_prompt
            && self.look_claude
            && self.asks_nothing
            && self.session_now.is_some()
    }

    /// A line of Flare's own may be typed here: Claude rests with an empty prompt box, no account move has the tab, and
    /// no key was typed for [`QUIET_MS`]. A WSL tab never passes: no look at the processes sees Claude there.
    pub fn takes_line(&self) -> bool {
        self.claude_rests()
            && !self.held
            && self.prompt_box.as_deref() == Some("")
            && self.typed_ago.is_none_or(|ago| ago >= QUIET_MS)
    }

    /// The agent rests, but its prompt box is not there or not empty, so nothing is typed (rules 1381 and 1722): a
    /// compact waits for the box, an End leaves the tab alone.
    fn box_in_the_way(&self) -> bool {
        self.can_end()
            && !self.busy
            && !self.at_prompt
            && self.prompt_box.as_deref().is_none_or(|t| !t.is_empty())
    }

    /// Why an End picked now would do nothing: None when it would act, ask or wait (for Flare's own typing too: what is
    /// in the box is then not the person's).
    fn end_blocked(&self) -> Option<&'static str> {
        if !self.box_in_the_way() || self.account_dialog || self.rc_job || self.own_line {
            None
        } else if self.prompt_box.is_some() {
            Some(BOX_IN_USE)
        } else {
            Some(NO_BOX)
        }
    }

    /// "End now" may press Escape here (rule 1382). In Codex and agy it is measured to stop a turn at work, not what it
    /// does to a question of theirs: that one gets no key.
    fn interruptible(&self) -> bool {
        self.busy && (self.claude || !self.question)
    }

    /// "Start session" acts here: a polled local shell at its prompt, no agent of any kind, a shell the line is made for.
    pub fn can_start_here(&self) -> bool {
        self.local
            && self.polled
            && !self.claude
            && !self.other_agent
            && self.at_prompt
            && self.can_start()
    }
}

/// The tabs "End all sessions" and "Compact all sessions" touch, in the order given (strip order).
pub fn end_targets(tabs: &[TabFacts]) -> Vec<String> {
    ids(tabs, TabFacts::takes_end)
}

/// The sessions the "Remote Control" flyout lists (rule 1520): the local Claude tabs.
pub fn rc_listed(tabs: &[TabFacts]) -> Vec<String> {
    ids(tabs, TabFacts::claude_here)
}

/// The tabs "Start sessions in all tabs" touches.
pub fn start_targets(tabs: &[TabFacts]) -> Vec<String> {
    ids(tabs, TabFacts::can_start_here)
}

/// What the prompt box of Codex or agy holds, for [`TabFacts::prompt_box`] (rule 1813). A shell prompt keeps its `!`, so an
/// empty one is not an empty box: "/exit" typed there would go to a shell. Nor is a box with rows out of sight, whatever its
/// rows on the screen hold: the Enter would send the rest too.
pub fn box_text(kind: AgentKind, screen: &BoxScreen) -> Option<String> {
    match read_prompt(agent_prompt(kind), screen) {
        Ok(t) if t.shell => Some(format!("!{}", t.text())),
        Ok(t) if t.scrolled() => Some(format!("\u{2026}{}", t.text())),
        Ok(t) => Some(t.text()),
        Err(_) if kind == AgentKind::Agy && agy_note(screen) => Some(String::new()),
        Err(_) => None,
    }
}

fn ids(tabs: &[TabFacts], keep: fn(&TabFacts) -> bool) -> Vec<String> {
    tabs.iter()
        .filter(|t| keep(t))
        .map(|t| t.id.clone())
        .collect()
}

/// The busy ones among `ids`.
pub fn busy_among(ids: &[String], tabs: &[TabFacts]) -> Vec<String> {
    ids.iter()
        .filter(|id| tabs.iter().any(|t| &t.id == *id && t.busy))
        .cloned()
        .collect()
}

/// What a session row does; its path carries it ([`ROW`] then the word). The `*Tab` picks are the tab menu's "Manage
/// session" flyout (rule 1720), the others the Flare mark's menu (rule 1721).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    CompactTab,
    CancelCompact,
    CancelContinue,
    PrMessages,
    EndTab,
    StartTab,
    ForkTab,
    CompactAll,
    EndAll,
    StartAll,
    Search,
    Settings,
}

/// The mark a session row's path starts with: a NUL first, so no folder or plugin action reads as one.
pub const ROW: &str = "\u{0}session:";

const PICKS: [Pick; 12] = [
    Pick::CompactTab,
    Pick::CancelCompact,
    Pick::CancelContinue,
    Pick::PrMessages,
    Pick::EndTab,
    Pick::StartTab,
    Pick::ForkTab,
    Pick::CompactAll,
    Pick::EndAll,
    Pick::StartAll,
    Pick::Search,
    Pick::Settings,
];

impl Pick {
    fn word(self) -> &'static str {
        match self {
            Pick::CompactTab => "compact-tab",
            Pick::CancelCompact => "cancel-compact",
            Pick::CancelContinue => "cancel-continue",
            Pick::PrMessages => "pr-messages",
            Pick::EndTab => "end-tab",
            Pick::StartTab => "start-tab",
            Pick::ForkTab => "fork-tab",
            Pick::CompactAll => "compact-all",
            Pick::EndAll => "end-all",
            Pick::StartAll => "start-all",
            Pick::Search => "search-sessions",
            Pick::Settings => "settings",
        }
    }

    pub fn path(self) -> String {
        format!("{ROW}{}", self.word())
    }

    /// The pick a row's path names, for a session row.
    pub fn of_path(path: &str) -> Option<Pick> {
        let w = path.strip_prefix(ROW)?;
        PICKS.into_iter().find(|p| p.word() == w)
    }
}

/// The tab menu's one session row (rule 1720), a flyout.
pub const MANAGE: &str = "Manage session";
pub const COMPACT_TAB: &str = "Compact session";
/// A compact waits for the turn to end: picking the row again takes it back.
pub const CANCEL_COMPACT: &str = "Cancel queued compact";
/// The tab goes on by itself after a usage limit: picking the row takes that back.
pub const CANCEL_CONTINUE: &str = "Cancel continue";
/// The tick that lets Flare tell this tab's agent about its pull request.
pub const PR_MESSAGES: &str = "Pull request messages";
pub const END_TAB: &str = "End session";
pub const START_TAB: &str = "Start session";
/// A new tab with a copy of the session; this one goes on untouched.
pub const FORK_TAB: &str = "Fork session";
/// The hints: why a row waits, asks or does nothing.
pub const AFTER_TURN: &str = "After this turn";
/// A compact waits for the box, not for a turn: text is in it, or something else shows in its place.
pub const BOX_EMPTY: &str = "When the box is empty";
/// Why "End session" cannot act: its Enter would send that text too (`!` and a shell's command as well).
pub const BOX_IN_USE: &str = "Box is not empty";
/// Why "End session" cannot act: the agent shows a menu or a picker, no prompt box.
pub const NO_BOX: &str = "No prompt box";
pub const ASKS_FIRST: &str = "Asks first";
pub const NO_SESSION: &str = "No session";
pub const REMOTE_TAB: &str = "Remote tab";
/// A chat that Flare cannot hand this to.
pub const NOT_IN_CHAT: &str = "Not in a chat";
/// What only Claude's own screen has: a chat's tab goes to Terminal for it.
pub const USE_TERMINAL: &str = "Use Terminal";
pub const SHELL_BUSY: &str = "Shell is busy";
pub const NOT_READY: &str = "Not ready yet";
pub const NO_START_LINE: &str = "Not for this shell";
/// The Flare mark's rows (rule 1721).
pub const COMPACT_ALL: &str = "Compact all sessions";
pub const END_ALL: &str = "End all sessions";
pub const START_ALL: &str = "Start sessions in all tabs";
pub const SEARCH: &str = crate::menus_ui::FIND_SESSION;
pub const SETTINGS: &str = "Settings";
pub const NONE_RUNNING: &str = "None running";
pub const NO_IDLE_SHELL: &str = "No idle shell";

/// An agent whose prompt box Flare cannot read (rule 1813).
pub const NOT_THIS_AGENT: &str = "Not for this agent";

fn row(label: &str, hint: &str, disabled: bool, pick: Pick) -> (MenuRowData, String) {
    let mut r = MenuRowData::labelled(label);
    r.hint = hint.to_string();
    r.disabled = disabled;
    (r, pick.path())
}

/// The row that takes back a "Continue after a usage limit" that waits in the tab: the last of the flyout [`tab_rows`]
/// made, whose head is row `head` of the menu. `hint`: when it goes on, or nothing.
pub fn cancel_continue_row(hint: &str, head: usize) -> (MenuRowData, String) {
    let (mut r, path) = row(CANCEL_CONTINUE, hint, false, Pick::CancelContinue);
    r.icon = GLYPH_CLOSE;
    r.parent = i32::try_from(head).unwrap_or(i32::MAX);
    (r, path)
}

/// The tick row of the messages about the tab's pull request, in the flyout whose head is row `head`. A pick flips it and
/// closes the menu: only the Remote Control rows stay open (rule 1527).
pub fn pr_messages_row(ticked: bool, head: usize) -> (MenuRowData, String) {
    let (mut r, path) = row(PR_MESSAGES, "", false, Pick::PrMessages);
    r.check = if ticked { Check::Ticked } else { Check::Empty };
    r.parent = i32::try_from(head).unwrap_or(i32::MAX);
    (r, path)
}

/// The tab menu's "Manage session" row and its flyout (rule 1720; Max, 2026-12-17: "on each tab have one item in the
/// right click menu called manage session"), to go after the tab's own rows. `this` is None for a tab that is no shell
/// tab (Settings): no row at all. `queued`: a compact waits in this tab for the turn to end. `first_index` is the index
/// the returned head row will have in the whole menu (the children name their parent by index).
///
/// The flyout always holds "Compact session" and "End session", greyed with a short reason where they do nothing (a
/// plain shell, a remote tab, an agent Flare cannot drive yet), and "Start session" for a shell with no agent. "Fork
/// session" is there only where it acts ([`TabFacts::can_fork`]), while Claude works too. `rc`: this tab's Remote Control state, for a local Claude tab: the flyout then ends in its tick row (rule 1520).
pub fn tab_rows(
    this: Option<&TabFacts>,
    queued: bool,
    rc: Option<&RcSession>,
    first_index: usize,
) -> Vec<(MenuRowData, String)> {
    let Some(t) = this.filter(|t| t.shell_tab) else {
        return Vec::new();
    };
    let reason = if t.remote {
        REMOTE_TAB
    } else if t.chat {
        NOT_IN_CHAT
    } else if t.other_agent {
        NOT_THIS_AGENT
    } else {
        NO_SESSION
    };
    // The context in use ("62%", rule 1531), shown while the compact would go at once; empty while not known.
    let context = t.context.map(|c| format!("{c}%")).unwrap_or_default();
    let mut children = Vec::new();
    if t.can_end() {
        let (label, pick) = if queued {
            (CANCEL_COMPACT, Pick::CancelCompact)
        } else {
            (COMPACT_TAB, Pick::CompactTab)
        };
        let hint = if t.busy {
            AFTER_TURN
        } else if queued || t.box_in_the_way() {
            BOX_EMPTY
        } else {
            &context
        };
        children.push(row(label, hint, false, pick));
        let blocked = t.end_blocked();
        let hint = blocked.unwrap_or(if t.busy { ASKS_FIRST } else { "" });
        children.push(row(END_TAB, hint, blocked.is_some(), Pick::EndTab));
        if t.can_fork() {
            children.push(row(FORK_TAB, "", false, Pick::ForkTab));
        }
        if let Some(s) = rc {
            let mut r = rc_session_row(s, -1);
            r.label = RC_HEAD.to_string();
            children.push((r, RcPick::This(s.id.clone()).path()));
        }
    } else if t.chat_takes {
        // The chat waits for its turn by itself; an End asks first while it works, as a terminal's does.
        let (after, asks) = if t.busy {
            (AFTER_TURN, ASKS_FIRST)
        } else {
            (context.as_str(), "")
        };
        children.push(row(COMPACT_TAB, after, false, Pick::CompactTab));
        children.push(row(END_TAB, asks, false, Pick::EndTab));
    } else if t.remote_compact {
        // A remote Claude tab whose host answers `remote.compact` (rule 1581): Compact asks the host, which never
        // queues it, so the row is greyed while the host says Claude works or asks. End stays the host's.
        let hint = if t.busy { AFTER_TURN } else { &context };
        children.push(row(COMPACT_TAB, hint, t.busy, Pick::CompactTab));
        children.push(row(END_TAB, reason, true, Pick::EndTab));
    } else {
        children.push(row(COMPACT_TAB, reason, true, Pick::CompactTab));
        children.push(row(END_TAB, reason, true, Pick::EndTab));
    }
    if t.chat && t.agent == Some(DetectedAgent::Claude) {
        let mut r = MenuRowData::labelled(RC_HEAD);
        r.hint = USE_TERMINAL.to_string();
        r.disabled = true;
        // No path: it is no Remote Control row, so the open menu never writes over its hint.
        children.push((r, String::new()));
    }
    if t.local && !t.claude && !t.other_agent {
        let why = if !t.polled {
            NOT_READY
        } else if !t.at_prompt {
            SHELL_BUSY
        } else if !t.can_start() {
            NO_START_LINE
        } else {
            ""
        };
        children.push(row(START_TAB, why, !why.is_empty(), Pick::StartTab));
    }
    let parent = i32::try_from(first_index).unwrap_or(i32::MAX);
    let mut head = MenuRowData::labelled(MANAGE);
    head.icon = GLYPH_SESSION;
    head.flyout = true;
    head.group = true;
    let mut rows = vec![(head, String::new())];
    for (mut r, path) in children {
        r.parent = parent;
        r.icon = match Pick::of_path(&path) {
            Some(Pick::CompactTab | Pick::CancelCompact) => GLYPH_COMPACT,
            Some(Pick::EndTab) => GLYPH_END,
            Some(Pick::ForkTab) => GLYPH_FORK,
            Some(Pick::StartTab) => GLYPH_START,
            _ => r.icon,
        };
        rows.push((r, path));
    }
    rows
}

/// "3", "2 now, 1 later" or "2 later": how many sessions a compact reaches at once and after their turn.
fn now_later(now: usize, later: usize) -> String {
    match (now, later) {
        (n, 0) => n.to_string(),
        (0, l) => format!("{l} later"),
        (n, l) => format!("{n} now, {l} later"),
    }
}

/// The Flare mark's menu (rule 1721; Max, 2026-12-18: "make it a normal menu like a right click menu ... more general,
/// like close all sessions, compact all sessions"; 2026-12-21: "Close all sessions" goes, issue #440): the rows
/// that act on every session, each with its count, greyed with a reason when nothing applies, then the session
/// search and Settings. `queued`: the tabs where a compact already waits. `search_key`, `settings_key`: their chords' labels. `rc`: the Remote Control sessions (rule
/// 1520), in strip order, for the "Remote Control" row and its flyout ([`rc_rows`]).
pub fn mark_rows(
    all: &[TabFacts],
    queued: &[String],
    rc: &[RcSession],
    search_key: &str,
    settings_key: &str,
) -> Vec<(MenuRowData, String)> {
    let compact: Vec<&TabFacts> = all.iter().filter(|t| t.takes_end()).collect();
    let later = compact
        .iter()
        .filter(|t| t.busy || t.box_in_the_way() || queued.contains(&t.id))
        .count();
    let now = compact.len() - later;
    let count = |n: usize, none: &str| {
        if n == 0 {
            (none.to_string(), true)
        } else {
            (n.to_string(), false)
        }
    };
    let mut rows = Vec::new();
    let (hint, off) = if compact.is_empty() {
        (NONE_RUNNING.to_string(), true)
    } else {
        (now_later(now, later), false)
    };
    rows.push(row(COMPACT_ALL, &hint, off, Pick::CompactAll));
    // The tabs whose box is in the way are left alone: "2 of 3", greyed when that is all of them.
    let blocked: Vec<&str> = compact.iter().filter_map(|t| t.end_blocked()).collect();
    let (hint, off) = match (compact.len(), blocked.first()) {
        (n, Some(why)) if n == blocked.len() => ((*why).to_string(), true),
        (n, Some(_)) => (format!("{} of {n}", n - blocked.len()), false),
        (n, None) => count(n, NONE_RUNNING),
    };
    rows.push(row(END_ALL, &hint, off, Pick::EndAll));
    let (hint, off) = count(start_targets(all).len(), NO_IDLE_SHELL);
    rows.push(row(START_ALL, &hint, off, Pick::StartAll));
    rows.extend(rc_rows(rc, rows.len()));
    let mut search = row(SEARCH, search_key, false, Pick::Search);
    search.0.group = true;
    rows.push(search);
    rows.push(row(SETTINGS, settings_key, false, Pick::Settings));
    rows
}

/// One session of the Remote Control rows: its tab, its title as the strip shows it, and its row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RcSession {
    pub id: String,
    pub title: String,
    pub view: RowView,
}

pub const RC_HEAD: &str = "Remote Control";
pub const RC_ALL: &str = "All sessions";

/// A Remote Control row's pick ([`ROW`] then `rc-all`, or `rc:` or `rc-this:` and the tab id).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RcPick {
    All,
    /// A session's row in the Flare mark's flyout, labelled with the tab's title.
    Tab(String),
    /// The tick in a tab's own "Manage session" flyout: its label stays "Remote Control".
    This(String),
}

impl RcPick {
    pub fn path(&self) -> String {
        match self {
            RcPick::All => format!("{ROW}rc-all"),
            RcPick::Tab(id) => format!("{ROW}rc:{id}"),
            RcPick::This(id) => format!("{ROW}rc-this:{id}"),
        }
    }

    pub fn of_path(path: &str) -> Option<RcPick> {
        let w = path.strip_prefix(ROW)?;
        if w == "rc-all" {
            return Some(RcPick::All);
        }
        let (id, pick): (&str, fn(String) -> RcPick) = match w.strip_prefix("rc:") {
            Some(id) => (id, RcPick::Tab),
            None => (w.strip_prefix("rc-this:")?, RcPick::This),
        };
        (!id.is_empty()).then(|| pick(id.to_string()))
    }

    /// The one session the row is for.
    pub fn session(self) -> Option<String> {
        match self {
            RcPick::All => None,
            RcPick::Tab(id) | RcPick::This(id) => Some(id),
        }
    }
}

/// The path of the "Remote Control" row itself (it only opens its flyout).
pub fn rc_head_path() -> String {
    format!("{ROW}rc")
}

/// The words of the "Remote Control" row's hint and the "All sessions" row's hint. `listed`: the session rows the menu
/// shows (spec 4.4: M counts every row Max sees, a closed tab's greyed row included).
fn rc_hints(sessions: &[RcSession], listed: usize) -> (Check, String, String) {
    let views: Vec<RowView> = sessions.iter().map(|s| s.view).collect();
    let (check, n, _) = all_view(&views);
    let m = listed.max(n);
    (check, format!("{n} of {m}"), format!("{n} of {m} on"))
}

/// The "Remote Control" row of the Flare mark's menu (at index `at` of the menu), then its flyout: "All sessions" and
/// one row per session (rule 1520). Every row of that flyout keeps the menu open (rule 1527). With no session the row is
/// greyed with a reason, as the menu's other rows (rule 1721), and has no flyout.
pub fn rc_rows(sessions: &[RcSession], at: usize) -> Vec<(MenuRowData, String)> {
    if sessions.is_empty() {
        let mut head = MenuRowData::labelled(RC_HEAD);
        head.hint = NONE_RUNNING.to_string();
        head.disabled = true;
        return vec![(head, rc_head_path())];
    }
    let mut rows = Vec::new();
    let (check, head_hint, all_hint) = rc_hints(sessions, sessions.len());
    let mut head = MenuRowData::labelled(RC_HEAD);
    head.flyout = true;
    head.hint = head_hint;
    rows.push((head, rc_head_path()));
    let me = i32::try_from(at).unwrap_or(i32::MAX);
    let views: Vec<RowView> = sessions.iter().map(|s| s.view).collect();
    let mut all = MenuRowData::labelled(RC_ALL);
    all.parent = me;
    all.keep_open = true;
    all.check = check;
    all.hint = all_hint;
    all.disabled = all_target(&views).is_none();
    rows.push((all, RcPick::All.path()));
    for s in sessions {
        rows.push((rc_session_row(s, me), RcPick::Tab(s.id.clone()).path()));
    }
    rows
}

fn rc_session_row(s: &RcSession, parent: i32) -> MenuRowData {
    let mut r = MenuRowData::labelled(&s.title);
    r.parent = parent;
    r.keep_open = true;
    r.check = s.view.check;
    r.hint = s.view.word.to_string();
    r.hint_tone = s.view.tone;
    r.disabled = !s.view.enabled;
    r
}

/// The Remote Control rows as they are now, for rows already in an open menu (rule 1527: only label, hint, tone, box
/// and disabled change; no row is added, dropped or moved). `row` is the row as it stands, `path` its path, `listed`
/// the number of session rows the menu shows (a closed tab's row stays, and still counts in M).
pub fn rc_refresh(
    row: &MenuRowData,
    path: &str,
    sessions: &[RcSession],
    listed: usize,
) -> Option<MenuRowData> {
    let mut r = row.clone();
    if path == rc_head_path() {
        // The row of a menu that opened with no session: it stays greyed with its reason.
        if listed == 0 {
            return None;
        }
        r.hint = rc_hints(sessions, listed).1;
        return Some(r);
    }
    let pick = RcPick::of_path(path)?;
    let named = matches!(pick, RcPick::Tab(_));
    match pick {
        RcPick::All => {
            let (check, _, hint) = rc_hints(sessions, listed);
            let views: Vec<RowView> = sessions.iter().map(|s| s.view).collect();
            r.check = check;
            r.hint = hint;
            r.disabled = all_target(&views).is_none();
        }
        RcPick::Tab(id) | RcPick::This(id) => match sessions.iter().find(|s| s.id == id) {
            Some(s) => {
                let fresh = rc_session_row(s, row.parent);
                if named {
                    r.label = fresh.label;
                }
                r.check = fresh.check;
                r.hint = fresh.hint;
                r.hint_tone = fresh.hint_tone;
                r.disabled = fresh.disabled;
            }
            // The tab closed or Claude left while the menu is open: greyed, as it was.
            None => {
                r.disabled = true;
                r.hint = String::new();
                r.hint_tone = Tone::Plain;
                if r.check == Check::Working {
                    r.check = Check::Empty;
                }
            }
        },
    }
    Some(r)
}

/// The busy question's words (rule 1382): title, body, the primary (interrupt first) and the alternative (wait).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskWords {
    pub title: String,
    pub body: &'static str,
    pub primary: &'static str,
    pub alt: &'static str,
}

pub fn ask_words(busy: usize) -> AskWords {
    let title = if busy == 1 {
        "1 session is working".to_string()
    } else {
        format!("{busy} sessions are working")
    };
    AskWords {
        title,
        body: "End now stops their work first. Wait ends each one as soon as it is idle.",
        primary: "End now",
        alt: "Wait",
    }
}

/// A key the runner presses, as `flare_term::handle::SessionKey` types it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Exit,
    Compact,
    AccountExit,
    Enter,
    Interrupt,
    /// A sentence of Flare's own, with no Enter.
    Line(FixedLine),
}

/// What the window does for the runner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Press {
        tab: String,
        key: Press,
    },
    /// Types the start line (`claude` or `claude --resume <id>`) and its Enter.
    Start {
        tab: String,
        shell: String,
        resume: Option<String>,
    },
    /// Asks the process poll to look soon.
    LookSoon,
    /// Asks the process poll for a new answer about this tab, changed or not.
    Look {
        tab: String,
    },
}

/// "/exit" and its Enter this far apart, as every other typed send (`SEND_ENTER_MS`).
pub const ENTER_AFTER_MS: u64 = flare_dictation::route::SEND_ENTER_MS;
/// After an interrupt, the tab is looked at again only after this long (the title and hooks say the stop).
pub const INTERRUPT_SETTLE_MS: u64 = 800;
/// An interrupted turn has this long to come to rest; then the tab is given up (left running).
pub const INTERRUPT_WAIT_MS: u64 = 60_000;
/// After the Enter, the shell has this long to show its prompt again.
pub const LEAVE_WAIT_MS: u64 = 15_000;
/// "/exit" has this long to show in Claude's prompt box; the Enter is pressed only once it does.
pub const ECHO_WAIT_MS: u64 = 2_000;
/// A queued compact held by a draft waits this long after the last step that saw the draft (rule 1722).
pub const DRAFT_SETTLE_MS: u64 = 1_500;
/// A line of Flare's own is typed only where no key was typed for this long.
pub const QUIET_MS: u64 = 10_000;
/// Each of its two looks at the processes has this long to be answered, the echo of the line included.
pub const LINE_LOOK_MS: u64 = 5_000;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    /// Waits until Claude is idle; `until` None waits as long as it takes (Wait).
    Idle { not_before: u64, until: Option<u64> },
    /// "/exit" is typed; the Enter is due at `at`, once the box shows exactly "/exit", and given up at `until`.
    Enter { at: u64, until: u64 },
    /// The Enter was pressed; waits for the shell's next prompt report.
    Leaving { after: u64, until: u64 },
}

/// The command a job types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cmd {
    /// "/exit", then waits for the shell's prompt (the "End" rows).
    Exit,
    /// "/compact", done once its Enter is pressed (rule 1722). It waits for the turn to end, as long as it takes, and
    /// never interrupts.
    Compact,
}

impl Cmd {
    fn word(self) -> &'static str {
        match self {
            Cmd::Exit => "/exit",
            Cmd::Compact => "/compact",
        }
    }

    fn press(self) -> Press {
        match self {
            Cmd::Exit => Press::Exit,
            Cmd::Compact => Press::Compact,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    phase: Phase,
    cmd: Cmd,
    /// The agent the job was made for ([`TabFacts::agent`]: None is Claude): the word is never typed into another.
    agent: Option<DetectedAgent>,
}

impl Job {
    /// The job's own agent is still the one in the tab.
    fn agent_here(&self, f: &TabFacts) -> bool {
        f.can_end() && f.agent == self.agent
    }
}

/// Where a line of Flare's own is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinePhase {
    /// Nothing is typed: waits for an answer of the process poll newer than `after`, given up at `until`.
    Look { after: u64, until: u64 },
    /// The words are typed: the Enter is due at `at`, once the box shows exactly them and an answer newer than `after`
    /// says Claude is still there, given up at `until`.
    Enter { at: u64, after: u64, until: u64 },
}

/// A line of Flare's own under way in a tab, with the tab as it was when it started.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LineJob {
    line: FixedLine,
    phase: LinePhase,
    session: String,
    typed: u64,
    prompt_hooks: u64,
}

impl LineJob {
    /// The same Claude session, and no prompt went into it since.
    fn same_turn(&self, f: &TabFacts) -> bool {
        f.session_now.as_deref() == Some(self.session.as_str())
            && f.prompt_hooks == self.prompt_hooks
    }

    fn typed_in(&self) -> bool {
        matches!(self.phase, LinePhase::Enter { .. })
    }
}

/// What became of a line of Flare's own: [`Outcome::Sent`], [`Outcome::NotTyped`], [`Outcome::GaveUp`] (the words are in
/// the box, with no Enter: they are left there for the person) or [`Outcome::Gone`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineDone {
    pub tab: String,
    pub line: FixedLine,
    /// [`TabFacts::typed`] when it started. A line that was sent adds two (its words and its Enter).
    pub typed: u64,
    pub why: Outcome,
}

/// What became of a tab the runner let go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Ended: the shell is back at its prompt.
    Done,
    /// Left alone: Claude's prompt box held unsent text.
    KeptDraft,
    /// Left alone: Claude's prompt box was not on the screen (a picker, a menu, an editor).
    NoPrompt,
    /// Given up: it did not come to rest, or "/exit" never showed in the box (no Enter was pressed).
    GaveUp,
    /// "/exit" and its Enter went to Claude, but the shell did not show its prompt in time (a slow exit, a long
    /// SessionEnd hook): Claude is most likely on its way out (rule 1544 waits for the prompt).
    NotBack,
    /// The tab closed or stopped being a local shell.
    Gone,
    /// "/compact" and its Enter went in (rule 1722).
    Sent,
    /// A queued compact was taken back, or its agent left the tab first (rule 1722).
    Dropped,
    /// A line of Flare's own was not typed: the tab was not, or no longer, safe for it. Nothing was written.
    NotTyped,
}

impl Outcome {
    /// Its word in the log.
    pub fn word(&self) -> &'static str {
        match self {
            Outcome::Done => "done",
            Outcome::KeptDraft => "kept-draft",
            Outcome::NoPrompt => "no-prompt",
            Outcome::GaveUp => "gave-up",
            Outcome::NotBack => "not-back",
            Outcome::Gone => "gone",
            Outcome::Sent => "sent",
            Outcome::Dropped => "dropped",
            Outcome::NotTyped => "not-typed",
        }
    }
}

/// The ends under way, one job a tab.
#[derive(Debug, Default)]
pub struct Runner {
    jobs: BTreeMap<String, Job>,
    /// Every tab let go since the last take, and why.
    done: Vec<(String, Outcome)>,
    /// The same for the "Compact" jobs (rule 1531).
    compacts_done: Vec<(String, Outcome)>,
    /// The lines of Flare's own under way ([`Runner::say`]). None starts where a job is; a job picked while a line is
    /// typed waits for it.
    lines: BTreeMap<String, LineJob>,
    lines_done: Vec<LineDone>,
}

impl Runner {
    /// Starts ending `tabs`. `interrupt`: a busy tab gets Escape first (no question of Codex or agy does) and has
    /// [`INTERRUPT_WAIT_MS`] to come to rest; without it a busy tab waits as long as it takes. A tab still waiting for
    /// idle starts over; one whose "/exit" is typed already keeps its job (a second "/exit" would join the first). The
    /// tabs that are idle are acted on at once (the returned acts); other tabs' jobs are not touched.
    pub fn end(&mut self, tabs: &[TabFacts], interrupt: bool, now: u64) -> Vec<Act> {
        let mut acts = Vec::new();
        let mut fresh = Vec::new();
        for t in tabs.iter().filter(|t| t.can_end()) {
            if self
                .jobs
                .get(&t.id)
                .is_some_and(|j| !matches!(j.phase, Phase::Idle { .. }))
            {
                continue;
            }
            self.drop_untyped_line(&t.id);
            fresh.push(t.id.clone());
            let phase = if interrupt && t.busy {
                if t.interruptible() {
                    acts.push(Act::Press {
                        tab: t.id.clone(),
                        key: Press::Interrupt,
                    });
                }
                Phase::Idle {
                    not_before: now + INTERRUPT_SETTLE_MS,
                    until: Some(now + INTERRUPT_WAIT_MS),
                }
            } else {
                Phase::Idle {
                    not_before: now,
                    until: None,
                }
            };
            self.jobs.insert(
                t.id.clone(),
                Job {
                    phase,
                    cmd: Cmd::Exit,
                    agent: t.agent,
                },
            );
        }
        let facts = |id: &str| tabs.iter().find(|t| t.id == id).cloned();
        acts.extend(self.step_ids(now, fresh, &facts));
        acts
    }

    /// Compacts `tabs` (rule 1722): an idle Claude with an empty prompt box gets "/compact" now; a busy one, or one whose
    /// box holds a draft or is not on the screen, is queued and gets it once that clears, with no time limit (the turn
    /// ends, the draft is sent or cleared). Fired once: a tab with a job already (a compact queued or under way, an End)
    /// is left as it is. Never interrupts, never sends a draft.
    pub fn compact(&mut self, tabs: &[TabFacts], now: u64) -> Vec<Act> {
        let mut fresh = Vec::new();
        for t in tabs.iter().filter(|t| t.can_end()) {
            if self.jobs.contains_key(&t.id) {
                continue;
            }
            self.drop_untyped_line(&t.id);
            fresh.push(t.id.clone());
            self.jobs.insert(
                t.id.clone(),
                Job {
                    phase: Phase::Idle {
                        not_before: now,
                        until: None,
                    },
                    cmd: Cmd::Compact,
                    agent: t.agent,
                },
            );
        }
        let facts = |id: &str| tabs.iter().find(|t| t.id == id).cloned();
        self.step_ids(now, fresh, &facts)
    }

    /// A compact still waiting in `tab` (not yet typed).
    pub fn compact_queued(&self, tab: &str) -> bool {
        self.jobs
            .get(tab)
            .is_some_and(|j| j.cmd == Cmd::Compact && matches!(j.phase, Phase::Idle { .. }))
    }

    /// The tabs where a compact waits.
    pub fn queued_compacts(&self) -> Vec<String> {
        self.jobs
            .keys()
            .filter(|id| self.compact_queued(id))
            .cloned()
            .collect()
    }

    /// Takes back the compact waiting in `tab` (rule 1722); one already typed goes on.
    pub fn cancel_compact(&mut self, tab: &str) {
        if self.compact_queued(tab) {
            self.finish(tab, Outcome::Dropped);
        }
    }

    /// Types `line` into the idle Claude of this tab by itself (rule 2's exception for the automatic messages). Nothing
    /// happens where [`TabFacts::takes_line`] says no or a job is under way: it is never queued. The words go in only
    /// after a new look at the processes finds Claude there, and the Enter only after another one; the session, the
    /// typed count and the prompt count must not move between. Never an Escape. [`Runner::take_lines_done`] says how it
    /// ended.
    pub fn say(&mut self, f: &TabFacts, line: FixedLine, now: u64) -> Vec<Act> {
        if line.text().is_empty() || self.holds(&f.id) || !f.takes_line() {
            return Vec::new();
        }
        let Some(session) = f.session_now.clone() else {
            return Vec::new();
        };
        self.lines.insert(
            f.id.clone(),
            LineJob {
                line,
                phase: LinePhase::Look {
                    after: f.looks,
                    until: now + LINE_LOOK_MS,
                },
                session,
                typed: f.typed,
                prompt_hooks: f.prompt_hooks,
            },
        );
        vec![Act::Look { tab: f.id.clone() }]
    }

    /// Moves the lines of Flare's own on.
    fn step_lines(
        &mut self,
        now: u64,
        facts: &dyn Fn(&str) -> Option<TabFacts>,
        acts: &mut Vec<Act>,
    ) {
        for (id, job) in self.lines.clone() {
            let Some(f) = facts(&id).filter(|f| f.local) else {
                self.finish_line(&id, Outcome::Gone);
                continue;
            };
            match job.phase {
                LinePhase::Look { after, until } => {
                    // Any change since the start ends it with nothing written: a key, a prompt, another session, a
                    // question, a look that finds no Claude.
                    if !f.takes_line() || !job.same_turn(&f) || f.typed != job.typed {
                        self.finish_line(&id, Outcome::NotTyped);
                    } else if f.looks > after {
                        acts.push(Act::Press {
                            tab: id.clone(),
                            key: Press::Line(job.line),
                        });
                        acts.push(Act::Look { tab: id.clone() });
                        self.set_line_phase(
                            &id,
                            LinePhase::Enter {
                                at: now + ENTER_AFTER_MS,
                                after: f.looks,
                                until: now + LINE_LOOK_MS,
                            },
                        );
                    } else if now >= until {
                        self.finish_line(&id, Outcome::NotTyped);
                    }
                }
                LinePhase::Enter { at, after, until } => {
                    // The words count as one typed event; one more is somebody else's.
                    let own = job.typed + 1;
                    if !f.claude_rests() || !job.same_turn(&f) || f.typed > own {
                        self.finish_line(&id, Outcome::GaveUp);
                    } else if now >= at
                        && f.looks > after
                        && f.typed == own
                        && f.prompt_box.as_deref() == Some(job.line.text().as_str())
                    {
                        acts.push(Act::Press {
                            tab: id.clone(),
                            key: Press::Enter,
                        });
                        self.finish_line(&id, Outcome::Sent);
                    } else if now >= until {
                        self.finish_line(&id, Outcome::GaveUp);
                    }
                }
            }
        }
    }

    fn set_line_phase(&mut self, id: &str, phase: LinePhase) {
        if let Some(j) = self.lines.get_mut(id) {
            j.phase = phase;
        }
    }

    fn finish_line(&mut self, id: &str, why: Outcome) {
        if let Some(j) = self.lines.remove(id) {
            self.lines_done.push(LineDone {
                tab: id.to_string(),
                line: j.line,
                typed: j.typed,
                why,
            });
        }
    }

    /// What the person picks goes before a line that is not typed yet.
    fn drop_untyped_line(&mut self, id: &str) {
        if !self.line_typed(id) {
            self.finish_line(id, Outcome::NotTyped);
        }
    }

    /// Takes back the line of Flare's own that waits in this tab; one whose words are typed goes on.
    pub fn cancel_line(&mut self, id: &str) {
        self.drop_untyped_line(id);
    }

    /// The line of Flare's own under way in this tab.
    pub fn line_of(&self, id: &str) -> Option<FixedLine> {
        self.lines.get(id).map(|j| j.line)
    }

    /// The words of a line of Flare's own are in this tab's box, or on their way there.
    pub fn line_typed(&self, id: &str) -> bool {
        self.lines.get(id).is_some_and(LineJob::typed_in)
    }

    /// The tabs with a line of Flare's own under way.
    pub fn line_tabs(&self) -> Vec<String> {
        self.lines.keys().cloned().collect()
    }

    /// The lines of Flare's own let go since the last take. Never among [`Runner::take_done`]'s ends, which the account
    /// moves read.
    pub fn take_lines_done(&mut self) -> Vec<LineDone> {
        std::mem::take(&mut self.lines_done)
    }

    /// Starts Claude in `tabs` that can take it now (no job: nothing waits after the line).
    pub fn start(tabs: &[TabFacts]) -> Vec<Act> {
        let mut acts: Vec<Act> = tabs
            .iter()
            .filter(|t| t.can_start_here())
            .filter_map(|t| {
                Some(Act::Start {
                    tab: t.id.clone(),
                    shell: t.shell.clone()?,
                    resume: t.session.clone(),
                })
            })
            .collect();
        if !acts.is_empty() {
            acts.push(Act::LookSoon);
        }
        acts
    }

    /// Moves every job on, with each tab's facts as they are now.
    pub fn step(&mut self, now: u64, facts: &dyn Fn(&str) -> Option<TabFacts>) -> Vec<Act> {
        let ids: Vec<String> = self.jobs.keys().cloned().collect();
        let mut acts = self.step_ids(now, ids, facts);
        self.step_lines(now, facts, &mut acts);
        acts
    }

    /// Moves the jobs of `ids` on.
    fn step_ids(
        &mut self,
        now: u64,
        ids: Vec<String>,
        facts: &dyn Fn(&str) -> Option<TabFacts>,
    ) -> Vec<Act> {
        let mut acts = Vec::new();
        let mut look = false;
        for id in ids {
            let Some(job) = self.jobs.get(&id).cloned() else {
                continue;
            };
            let f = facts(&id).filter(|f| f.local);
            let Some(f) = f else {
                self.finish(&id, Outcome::Gone);
                continue;
            };
            // A line of Flare's own has the box: the pick waits until it is done, and until the box has settled.
            if let Phase::Idle { until, .. } = job.phase
                && self.line_typed(&id)
            {
                self.set_phase(
                    &id,
                    Phase::Idle {
                        not_before: now + DRAFT_SETTLE_MS,
                        until,
                    },
                );
                continue;
            }
            match job.phase {
                Phase::Idle { not_before, until } => {
                    if now < not_before {
                        continue;
                    }
                    // The shell reported its prompt after the last key: it is in front, not the agent (a
                    // stale mark), so nothing is typed. The agent is gone (the person ended it): the end is done, and a
                    // queued compact has nothing left to compact.
                    if !job.agent_here(&f) || f.at_prompt {
                        let why = match job.cmd {
                            Cmd::Exit => Outcome::Done,
                            Cmd::Compact => Outcome::Dropped,
                        };
                        self.finish(&id, why);
                        continue;
                    }
                    // A Remote Control job has the box (rule 1799): one job a tab.
                    if f.busy || f.rc_job {
                        if until.is_some_and(|u| now >= u) {
                            self.finish(&id, Outcome::GaveUp);
                        }
                        continue;
                    }
                    // A queued compact waits on: no box yet (the turn's last lines), or a draft the person is
                    // writing (its Enter sends the draft, a turn that the compact then waits out). A draft pushes the
                    // compact [`DRAFT_SETTLE_MS`] past the last step that saw it: a box the person just cleared to
                    // type again is not typed into at once.
                    if job.cmd == Cmd::Compact {
                        match f.prompt_box.as_deref() {
                            Some("") => {}
                            Some(_) => {
                                self.set_phase(
                                    &id,
                                    Phase::Idle {
                                        not_before: now + DRAFT_SETTLE_MS,
                                        until,
                                    },
                                );
                                continue;
                            }
                            None => continue,
                        }
                    }
                    match f.prompt_box.as_deref() {
                        // Claude's account-mismatch dialog has no prompt box, and `n` exits it cleanly without
                        // confirming any account move or copy.
                        None if f.account_dialog => {
                            acts.push(Act::Press {
                                tab: id.clone(),
                                key: Press::AccountExit,
                            });
                            look = true;
                            self.set_phase(
                                &id,
                                Phase::Leaving {
                                    after: f.prompts,
                                    until: now + LEAVE_WAIT_MS,
                                },
                            );
                            continue;
                        }
                        // No box: Claude shows something else, where "/exit" would be keys of its own.
                        None => {
                            self.finish(&id, Outcome::NoPrompt);
                            continue;
                        }
                        // "/exit" would join the draft and the Enter would send it.
                        Some(t) if !t.is_empty() => {
                            self.finish(&id, Outcome::KeptDraft);
                            continue;
                        }
                        Some(_) => {}
                    }
                    acts.push(Act::Press {
                        tab: id.clone(),
                        key: job.cmd.press(),
                    });
                    self.set_phase(
                        &id,
                        Phase::Enter {
                            at: now + ENTER_AFTER_MS,
                            until: now + ENTER_AFTER_MS + ECHO_WAIT_MS,
                        },
                    );
                }
                Phase::Enter { at, until } => {
                    if now < at {
                        continue;
                    }
                    // Checked again: a question that came up since would take the Enter as its answer.
                    if !job.agent_here(&f) || f.busy || f.at_prompt {
                        self.finish(&id, Outcome::GaveUp);
                        continue;
                    }
                    // Only once the box shows the word and nothing else: the Enter must not send words the person
                    // typed meanwhile, nor reach anything but Claude's prompt.
                    if f.prompt_box.as_deref() != Some(job.cmd.word()) {
                        if now >= until {
                            self.finish(&id, Outcome::GaveUp);
                        }
                        continue;
                    }
                    acts.push(Act::Press {
                        tab: id.clone(),
                        key: Press::Enter,
                    });
                    if job.cmd == Cmd::Compact {
                        // Claude stays: there is no shell prompt to wait for.
                        self.finish(&id, Outcome::Sent);
                        continue;
                    }
                    look = true;
                    self.set_phase(
                        &id,
                        Phase::Leaving {
                            after: f.prompts,
                            until: now + LEAVE_WAIT_MS,
                        },
                    );
                }
                Phase::Leaving { after, until } => {
                    if f.prompts > after && f.at_prompt {
                        self.finish(&id, Outcome::Done);
                        look = true;
                    } else if now >= until {
                        self.finish(&id, Outcome::NotBack);
                    }
                }
            }
        }
        if look {
            acts.push(Act::LookSoon);
        }
        acts
    }

    fn set_phase(&mut self, id: &str, phase: Phase) {
        if let Some(j) = self.jobs.get_mut(id) {
            j.phase = phase;
        }
    }

    fn finish(&mut self, id: &str, why: Outcome) {
        match self.jobs.remove(id).map(|j| j.cmd) {
            Some(Cmd::Exit) => self.done.push((id.to_string(), why)),
            Some(Cmd::Compact) => self.compacts_done.push((id.to_string(), why)),
            None => {}
        }
    }

    /// Jobs under way.
    pub fn active(&self) -> bool {
        !self.jobs.is_empty() || !self.lines.is_empty()
    }

    /// A job is under way for tab `id` (an End the person asked for or a move's, a Compact, or a line of Flare's own).
    pub fn holds(&self, id: &str) -> bool {
        self.jobs.contains_key(id) || self.lines.contains_key(id)
    }

    /// A job of tab `id` has typed its command: its Enter is due, or Claude is leaving after it (rule 1800). A line of
    /// Flare's own that only waits for its look does not count: what somebody else types then ends it.
    pub fn typed(&self, id: &str) -> bool {
        self.line_typed(id)
            || self
                .jobs
                .get(id)
                .is_some_and(|j| !matches!(j.phase, Phase::Idle { .. }))
    }

    /// The tabs with a "Compact" job under way (rule 1581: a hidden session's is stepped with its own facts).
    pub fn compact_tabs(&self) -> Vec<String> {
        self.jobs
            .iter()
            .filter(|(_, j)| j.cmd == Cmd::Compact)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The tabs under way.
    #[cfg(test)]
    pub fn tabs(&self) -> Vec<String> {
        let mut ids = self.line_tabs();
        ids.extend(self.jobs.keys().cloned());
        ids.sort();
        ids.dedup();
        ids
    }

    /// The next time a job is due on its own (an Enter, a settle, a deadline), never one already past; a job that only
    /// waits for the tab's state (a Wait for idle, the echo of "/exit") adds none before its deadline: the window steps
    /// it on every drained batch of terminal events.
    pub fn next_due(&self, now: u64) -> Option<u64> {
        let next = |a: u64, b: u64| if now < a { a } else { b };
        // A look's answer wakes the window by itself: only the limits are the clock's.
        let lines = self.lines.values().map(|j| match j.phase {
            LinePhase::Look { until, .. } => until,
            LinePhase::Enter { at, until, .. } => next(at, until),
        });
        self.jobs
            .values()
            .filter_map(|j| match j.phase {
                // A settle still ahead is due on its own, a Wait's (no deadline) too.
                Phase::Idle { not_before, until } => match until {
                    Some(u) => Some(next(not_before, u)),
                    None => (now < not_before).then_some(not_before),
                },
                Phase::Enter { at, until } => Some(next(at, until)),
                Phase::Leaving { until, .. } => Some(until),
            })
            .chain(lines)
            .min()
    }

    /// The tabs let go since the last take, and why.
    pub fn take_done(&mut self) -> Vec<(String, Outcome)> {
        std::mem::take(&mut self.done)
    }

    /// The "Compact" jobs let go since the last take, and why (rule 1531).
    pub fn take_compacts_done(&mut self) -> Vec<(String, Outcome)> {
        std::mem::take(&mut self.compacts_done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_term::prompt_keys::BoxLine;

    const SID: &str = "5a1d0c2e-1111-4222-8333-94445555a666";

    fn claude(id: &str) -> TabFacts {
        TabFacts {
            id: id.into(),
            local: true,
            polled: true,
            claude: true,
            shell_tab: true,
            prompt_box: Some(String::new()),
            shell: Some("pwsh".into()),
            session: Some(SID.into()),
            ..TabFacts::default()
        }
    }

    /// Codex, agy or an agent Flare does not know, at rest with an empty box.
    fn other(id: &str, kind: DetectedAgent) -> TabFacts {
        TabFacts {
            claude: false,
            other_agent: true,
            agent: Some(kind),
            session: None,
            ..claude(id)
        }
    }

    fn shell(id: &str) -> TabFacts {
        TabFacts {
            id: id.into(),
            local: true,
            polled: true,
            at_prompt: true,
            shell_tab: true,
            shell: Some("pwsh".into()),
            ..TabFacts::default()
        }
    }

    #[test]
    fn a_chats_rows_say_why_and_work_once_the_chat_takes_them() {
        let mut t = TabFacts {
            id: "c".into(),
            shell_tab: true,
            chat: true,
            ..TabFacts::default()
        };
        let rows = |t: &TabFacts| hints(&tab_rows(Some(t), false, None, 0));
        let off = |l: &str| h(l, NOT_IN_CHAT, true);
        assert_eq!(rows(&t)[1..], [off(COMPACT_TAB), off(END_TAB)]);
        assert!(end_targets(std::slice::from_ref(&t)).is_empty());
        t.chat_takes = true;
        assert_eq!(
            rows(&t)[1..],
            [h(COMPACT_TAB, "", false), h(END_TAB, "", false)]
        );
        t.busy = true;
        assert_eq!(
            rows(&t)[1..],
            [
                h(COMPACT_TAB, AFTER_TURN, false),
                h(END_TAB, ASKS_FIRST, false)
            ]
        );
        assert_eq!(end_targets(std::slice::from_ref(&t)), ["c"]);
        // Remote Control is Claude's own screen.
        assert!(!t.claude_chat_takes());
        t.agent = Some(DetectedAgent::Claude);
        assert!(t.claude_chat_takes() && !t.can_end());
        let last = rows(&t).pop();
        assert_eq!(last, Some(h(RC_HEAD, USE_TERMINAL, true)));
        assert!(start_targets(&[t]).is_empty());
    }

    /// Rules 1380 and 1813: End touches the local Claude, Codex and agy tabs only; Start the polled local
    /// shells at their prompt with no agent.
    #[test]
    fn each_row_touches_only_its_own_tabs() {
        let mut remote = claude("remote");
        remote.local = false;
        let mut far = other("far", DetectedAgent::Codex);
        far.local = false;
        let mut armed = shell("armed");
        armed.other_agent = true;
        let mut unpolled = shell("unpolled");
        unpolled.polled = false;
        let mut running = shell("running");
        running.at_prompt = false;
        let mut wsl = shell("wsl");
        wsl.shell = Some("wsl-Arch".into());
        let mut wsl_claude = claude("wslc");
        wsl_claude.shell = Some("wsl-Arch".into());
        let mut busy = claude("busy");
        busy.busy = true;
        let tabs = vec![
            claude("a"),
            busy,
            remote,
            other("cx", DetectedAgent::Codex),
            other("ag", DetectedAgent::Agy),
            other("gemini", DetectedAgent::Other),
            far,
            armed,
            unpolled,
            running,
            wsl,
            wsl_claude,
            shell("b"),
        ];
        assert_eq!(end_targets(&tabs), ["a", "busy", "cx", "ag", "wslc"]);
        assert_eq!(start_targets(&tabs), ["b"]);
        assert_eq!(
            busy_among(&end_targets(&tabs), &tabs),
            ["busy"],
            "only the busy one asks"
        );
    }

    fn hints(rows: &[(MenuRowData, String)]) -> Vec<(String, String, bool)> {
        rows.iter()
            .map(|(r, _)| (r.label.clone(), r.hint.clone(), r.disabled))
            .collect()
    }

    fn labels(rows: &[(MenuRowData, String)]) -> Vec<String> {
        rows.iter().map(|(r, _)| r.label.clone()).collect()
    }

    fn h(label: &str, hint: &str, off: bool) -> (String, String, bool) {
        (label.into(), hint.into(), off)
    }

    /// The row that takes a waiting "Continue" back hangs in the same flyout and names its own pick.
    #[test]
    fn the_cancel_continue_row_hangs_from_the_flyout() {
        let (r, path) = cancel_continue_row("14:01", 2);
        assert_eq!(
            (r.label.as_str(), r.hint.as_str()),
            (CANCEL_CONTINUE, "14:01")
        );
        assert!(!r.disabled && r.parent == 2);
        assert_eq!(Pick::of_path(&path), Some(Pick::CancelContinue));
    }

    /// The tick of the pull request messages hangs there too. It is no keep-open row: those go to Remote Control.
    #[test]
    fn the_pull_request_tick_hangs_from_the_flyout() {
        for (ticked, check) in [(true, Check::Ticked), (false, Check::Empty)] {
            let (r, path) = pr_messages_row(ticked, 2);
            assert_eq!((r.label.as_str(), r.check), (PR_MESSAGES, check));
            assert!(!r.disabled && !r.keep_open && r.parent == 2);
            assert_eq!(Pick::of_path(&path), Some(Pick::PrMessages));
        }
    }

    /// Rule 1720: one "Manage session" flyout row, its children by the tab's state, greyed with a reason where they do
    /// nothing; none for a tab that is no shell tab.
    #[test]
    fn the_tab_rows_follow_the_tabs_state() {
        let idle = claude("a");
        let rows = tab_rows(Some(&idle), false, None, 2);
        assert_eq!(
            hints(&rows),
            [
                h(MANAGE, "", false),
                h(COMPACT_TAB, "", false),
                h(END_TAB, "", false)
            ]
        );
        assert!(rows[0].0.flyout && rows[0].0.group && rows[0].0.parent < 0);
        assert!(
            rows[1..].iter().all(|(r, _)| r.parent == 2),
            "under index 2"
        );
        assert_eq!(Pick::of_path(&rows[1].1), Some(Pick::CompactTab));
        assert_eq!(Pick::of_path(&rows[2].1), Some(Pick::EndTab));
        // Busy: the compact waits for the turn, the end asks first.
        let mut busy = claude("b");
        busy.busy = true;
        assert_eq!(
            hints(&tab_rows(Some(&busy), false, None, 0))[1..],
            [
                h(COMPACT_TAB, AFTER_TURN, false),
                h(END_TAB, ASKS_FIRST, false)
            ]
        );
        // A session Claude is in now can be forked, idle or busy: after End, before the Remote Control tick.
        let off = session("a", view(Check::Empty, false, true));
        for t in [&idle, &busy] {
            let forks = TabFacts {
                fork: Some(SID.into()),
                ..t.clone()
            };
            let rows = tab_rows(Some(&forks), false, Some(&off), 2);
            assert_eq!(
                labels(&rows),
                [MANAGE, COMPACT_TAB, END_TAB, FORK_TAB, RC_HEAD]
            );
            assert_eq!(hints(&rows)[3], h(FORK_TAB, "", false));
            assert_eq!(rows[3].0.parent, 2);
            assert_eq!(Pick::of_path(&rows[3].1), Some(Pick::ForkTab));
        }
        // Left out where it cannot act, whatever id is there: another agent, a plain shell, a remote tab, a shell with no
        // start line.
        let mut far = claude("r");
        far.local = false;
        far.remote = true;
        let mut wsl_claude = claude("w");
        wsl_claude.shell = Some("wsl-Arch".into());
        for t in [
            other("x", DetectedAgent::Codex),
            other("x", DetectedAgent::Agy),
            shell("c"),
            far,
            wsl_claude,
        ] {
            let t = TabFacts {
                fork: Some(SID.into()),
                ..t
            };
            assert!(
                !labels(&tab_rows(Some(&t), false, None, 0)).contains(&FORK_TAB.to_string()),
                "{t:?}"
            );
        }
        // A compact queued: the row takes it back.
        let rows = tab_rows(Some(&busy), true, None, 0);
        assert_eq!(hints(&rows)[1], h(CANCEL_COMPACT, AFTER_TURN, false));
        assert_eq!(Pick::of_path(&rows[1].1), Some(Pick::CancelCompact));
        // A plain shell at its prompt: Start, the others greyed.
        assert_eq!(
            hints(&tab_rows(Some(&shell("c")), false, None, 0))[1..],
            [
                h(COMPACT_TAB, NO_SESSION, true),
                h(END_TAB, NO_SESSION, true),
                h(START_TAB, "", false)
            ]
        );
        let mut running = shell("d");
        running.at_prompt = false;
        assert_eq!(
            hints(&tab_rows(Some(&running), false, None, 0))[3],
            h(START_TAB, SHELL_BUSY, true)
        );
        let mut unpolled = shell("e");
        unpolled.polled = false;
        assert_eq!(
            hints(&tab_rows(Some(&unpolled), false, None, 0))[3],
            h(START_TAB, NOT_READY, true)
        );
        let mut wsl = shell("w");
        wsl.shell = Some("wsl-Arch".into());
        assert_eq!(
            hints(&tab_rows(Some(&wsl), false, None, 0))[3],
            h(START_TAB, NO_START_LINE, true)
        );
        // Codex and agy as Claude (rule 1813); an agent not known: greyed. No Start for any of them.
        for kind in [DetectedAgent::Codex, DetectedAgent::Agy] {
            let mut t = other("x", kind);
            assert_eq!(
                hints(&tab_rows(Some(&t), false, None, 0))[1..],
                [h(COMPACT_TAB, "", false), h(END_TAB, "", false)]
            );
            t.busy = true;
            assert_eq!(
                hints(&tab_rows(Some(&t), false, None, 0))[1..],
                [
                    h(COMPACT_TAB, AFTER_TURN, false),
                    h(END_TAB, ASKS_FIRST, false)
                ]
            );
        }
        for agent in [Some(DetectedAgent::Other), None] {
            let mut t = other("x", DetectedAgent::Other);
            t.agent = agent;
            assert_eq!(
                hints(&tab_rows(Some(&t), false, None, 0))[1..],
                [
                    h(COMPACT_TAB, NOT_THIS_AGENT, true),
                    h(END_TAB, NOT_THIS_AGENT, true)
                ]
            );
        }
        // A remote tab: greyed, no Start.
        let mut remote = claude("r");
        remote.local = false;
        remote.remote = true;
        assert_eq!(
            hints(&tab_rows(Some(&remote), false, None, 0))[1..],
            [
                h(COMPACT_TAB, REMOTE_TAB, true),
                h(END_TAB, REMOTE_TAB, true)
            ]
        );
        // Settings (no shell tab), or no facts: no row.
        let settings = TabFacts {
            id: "s".into(),
            ..TabFacts::default()
        };
        assert!(tab_rows(Some(&settings), false, None, 0).is_empty());
        assert!(tab_rows(None, false, None, 0).is_empty());
        // No row says Claude: the words are the same for every agent.
        let forks = TabFacts {
            fork: Some(SID.into()),
            ..claude("f")
        };
        for t in [idle, busy, forks, shell("c"), remote] {
            for (r, _) in tab_rows(Some(&t), false, None, 0) {
                assert!(
                    !r.label.contains("Claude") && !r.hint.contains("Claude"),
                    "{r:?}"
                );
            }
        }
    }

    /// Rule 1721: the mark's rows count what they reach; with nothing to act on they are greyed with a reason.
    #[test]
    fn the_mark_rows_show_counts_and_grey_with_a_reason() {
        let mut busy = claude("b");
        busy.busy = true;
        let tabs = vec![
            claude("a"),
            busy,
            claude("q"),
            other("x", DetectedAgent::Codex),
            other("y", DetectedAgent::Agy),
            other("g", DetectedAgent::Other),
            shell("c"),
        ];
        let rows = mark_rows(&tabs, &["q".to_string()], &[], "Ctrl+Shift+H", "Ctrl+,");
        assert_eq!(
            hints(&rows),
            [
                h(COMPACT_ALL, "3 now, 2 later", false),
                h(END_ALL, "5", false),
                h(START_ALL, "1", false),
                h(RC_HEAD, NONE_RUNNING, true),
                h(SEARCH, "Ctrl+Shift+H", false),
                h(SETTINGS, "Ctrl+,", false),
            ]
        );
        // The search starts the last group, Settings under it.
        let groups: Vec<bool> = rows.iter().map(|(r, _)| r.group).collect();
        assert_eq!(groups, [false, false, false, false, true, false]);
        let picks: Vec<_> = rows.iter().filter_map(|(_, p)| Pick::of_path(p)).collect();
        assert_eq!(
            picks,
            [
                Pick::CompactAll,
                Pick::EndAll,
                Pick::StartAll,
                Pick::Search,
                Pick::Settings
            ]
        );
        assert_eq!(
            hints(&mark_rows(&[claude("a")], &[], &[], "", ""))[0].1,
            "1"
        );
        let mut b2 = claude("b");
        b2.busy = true;
        assert_eq!(hints(&mark_rows(&[b2], &[], &[], "", ""))[0].1, "1 later");
        // Nothing anywhere: every session row greyed with its reason, the search and Settings still there.
        assert_eq!(
            hints(&mark_rows(&[], &[], &[], "Ctrl+Shift+H", "Ctrl+,")),
            [
                h(COMPACT_ALL, NONE_RUNNING, true),
                h(END_ALL, NONE_RUNNING, true),
                h(START_ALL, NO_IDLE_SHELL, true),
                h(RC_HEAD, NONE_RUNNING, true),
                h(SEARCH, "Ctrl+Shift+H", false),
                h(SETTINGS, "Ctrl+,", false),
            ]
        );
        assert_eq!(Pick::of_path("C:\\session:end-all"), None);
        assert_eq!(Pick::of_path(&format!("{ROW}nope")), None);
        assert_eq!(
            Pick::of_path("\u{0}claude:end-all"),
            None,
            "the old mark is gone"
        );
    }

    /// The "Compact session" row of `t`'s flyout: (hint, greyed).
    fn compact_child(t: &TabFacts, queued: bool) -> (String, bool) {
        let rows = tab_rows(Some(t), queued, None, 0);
        let (r, _) = rows
            .iter()
            .find(|(r, _)| r.label == COMPACT_TAB || r.label == CANCEL_COMPACT)
            .expect("a compact row");
        (r.hint.to_string(), r.disabled)
    }

    /// Rule 1531 on rule 1720's flyout: a local Claude tab's "Compact session" shows its context as the hint ("62%"),
    /// none while not known, and "After this turn" while it works or asks.
    #[test]
    fn the_compact_row_shows_the_tabs_own_context() {
        let mut a = claude("a");
        a.context = Some(62);
        assert_eq!(compact_child(&a, false), ("62%".to_string(), false));
        assert_eq!(
            compact_child(&claude("b"), false),
            (String::new(), false),
            "not known: no %"
        );
        assert_eq!(
            compact_child(&a, true),
            (BOX_EMPTY.to_string(), false),
            "no turn runs: it waits for the box"
        );
        a.busy = true;
        assert_eq!(compact_child(&a, true), (AFTER_TURN.to_string(), false));
        assert_eq!(compact_child(&a, false), (AFTER_TURN.to_string(), false));
        let mut gemini = other("g", DetectedAgent::Other);
        gemini.context = Some(10);
        assert!(
            compact_child(&gemini, false).1,
            "greyed for an agent not read"
        );
        assert!(!AFTER_TURN.contains('\u{2014}'));
    }

    /// Issue #440: with text in the box of an agent at rest (a `!` too) or no box at all, the rows say so: End is greyed
    /// with the reason, and a compact, queued or not, waits for the box and names no turn.
    #[test]
    fn a_box_in_the_way_is_named_and_no_turn_is() {
        let with = |t: TabFacts, text: Option<&str>| TabFacts {
            prompt_box: text.map(str::to_string),
            ..t
        };
        for t in [
            claude("a"),
            other("x", DetectedAgent::Codex),
            other("y", DetectedAgent::Agy),
        ] {
            for (text, why) in [
                (Some("!"), BOX_IN_USE),
                (Some("half a thought"), BOX_IN_USE),
                (None, NO_BOX),
            ] {
                let t = with(t.clone(), text);
                for (queued, label) in [(false, COMPACT_TAB), (true, CANCEL_COMPACT)] {
                    assert_eq!(
                        hints(&tab_rows(Some(&t), queued, None, 0))[1..],
                        [h(label, BOX_EMPTY, false), h(END_TAB, why, true)]
                    );
                }
                assert_eq!(
                    hints(&mark_rows(&[t], &[], &[], "", ""))[..2],
                    [h(COMPACT_ALL, "1 later", false), h(END_ALL, why, true)]
                );
            }
        }
        let busy = TabFacts {
            busy: true,
            ..claude("b")
        };
        let tabs = [with(claude("a"), Some("!")), busy, claude("c")];
        assert_eq!(
            hints(&mark_rows(&tabs, &[], &[], "", ""))[..2],
            [
                h(COMPACT_ALL, "1 now, 2 later", false),
                h(END_ALL, "2 of 3", false)
            ]
        );
        // Claude's account dialog has no box, but End leaves it by its own key.
        let mut dialog = with(claude("d"), None);
        dialog.account_dialog = true;
        assert_eq!(
            hints(&tab_rows(Some(&dialog), false, None, 0))[2],
            h(END_TAB, "", false)
        );
        // Flare's own words are in the box (a Remote Control job, a line of its own): an End picked now waits for them.
        for own in [
            |t: &mut TabFacts| t.rc_job = true,
            |t: &mut TabFacts| t.own_line = true,
        ] {
            let mut t = with(claude("e"), Some("/remote-control"));
            own(&mut t);
            assert_eq!(
                hints(&tab_rows(Some(&t), false, None, 0))[2],
                h(END_TAB, "", false)
            );
            assert_eq!(
                hints(&mark_rows(&[t], &[], &[], "", ""))[1],
                h(END_ALL, "1", false)
            );
        }
    }

    /// Rule 1581: a remote Claude tab whose host answers `remote.compact` gets an enabled "Compact session" with the
    /// host's context, greyed while the host says it works or asks. It is never ended, started or typed into from this
    /// end: the runner refuses it, End is greyed and Start leaves it out.
    #[test]
    fn a_remote_claude_tab_gets_compact_through_its_host_only() {
        let mut r = TabFacts {
            id: "r".into(),
            shell_tab: true,
            remote: true,
            remote_compact: true,
            context: Some(41),
            ..TabFacts::default()
        };
        assert_eq!(compact_child(&r, false), ("41%".to_string(), false));
        let rows = tab_rows(Some(&r), false, None, 0);
        let end = rows.iter().find(|(x, _)| x.label == END_TAB).unwrap();
        assert!(end.0.disabled);
        assert!(rows.iter().all(|(x, _)| x.label != START_TAB));
        r.busy = true;
        assert_eq!(compact_child(&r, false), (AFTER_TURN.to_string(), true));
        r.busy = false;
        assert!(!r.can_end() && !r.can_start_here());
        let mut run = Runner::default();
        assert!(
            run.compact(std::slice::from_ref(&r), 0).is_empty(),
            "nothing typed from this end"
        );
        assert!(!run.active());
        assert!(end_targets(std::slice::from_ref(&r)).is_empty());
        assert!(start_targets(std::slice::from_ref(&r)).is_empty());
    }

    fn view(check: Check, on: bool, enabled: bool) -> RowView {
        RowView {
            check,
            word: "",
            tone: Tone::Plain,
            enabled,
            on,
            acts: enabled,
        }
    }

    fn session(id: &str, v: RowView) -> RcSession {
        RcSession {
            id: id.into(),
            title: format!("tab {id}"),
            view: v,
        }
    }

    /// Rule 1520: the Flare mark's menu has "Remote Control" with "N of M" after its session rows, and its flyout lists
    /// "All sessions" and each session, every row keeping the menu open, with no icon.
    #[test]
    fn the_remote_control_row_counts_on_and_listed_sessions() {
        let tabs = vec![claude("a"), claude("b"), claude("c"), shell("d")];
        let rc = vec![
            session("a", view(Check::Ticked, true, true)),
            session("b", view(Check::Empty, false, true)),
            session("c", view(Check::Empty, false, false)),
        ];
        let rows = mark_rows(&tabs, &[], &rc, "Ctrl+Shift+H", "Ctrl+,");
        assert_eq!(
            labels(&rows),
            [
                COMPACT_ALL,
                END_ALL,
                START_ALL,
                RC_HEAD,
                RC_ALL,
                "tab a",
                "tab b",
                "tab c",
                SEARCH,
                SETTINGS
            ]
        );
        let head = &rows[3].0;
        assert!(head.flyout && head.parent < 0 && !head.disabled);
        assert_eq!(head.hint, "1 of 3");
        assert_eq!(rows[3].1, rc_head_path());
        let kids = &rows[4..8];
        assert!(
            kids.iter().all(|(r, _)| r.parent == 3),
            "under the row at index 3"
        );
        assert!(kids.iter().all(|(r, _)| r.keep_open && r.icon.is_empty()));
        assert_eq!(kids[0].0.hint, "1 of 3 on");
        assert_eq!(kids[0].0.check, Check::Half);
        assert_eq!(
            kids[1..].iter().map(|(r, _)| r.check).collect::<Vec<_>>(),
            [Check::Ticked, Check::Empty, Check::Empty]
        );
        assert!(kids[3].0.disabled, "the greyed session");
        assert!(
            rows[..4]
                .iter()
                .chain(&rows[8..])
                .all(|(r, _)| !r.keep_open && r.check == Check::None && r.parent < 0)
        );
    }

    /// Rule 1520: a local Claude tab's "Manage session" ends in its own tick, labelled "Remote Control" whatever the
    /// tab's title, and a refresh keeps that label. A tab with no local Claude has no such row.
    #[test]
    fn a_tabs_own_tick_is_in_manage_session() {
        let off = session("a", view(Check::Empty, false, true));
        let rows = tab_rows(Some(&claude("a")), false, Some(&off), 2);
        assert_eq!(labels(&rows), [MANAGE, COMPACT_TAB, END_TAB, RC_HEAD]);
        let (tick, path) = &rows[3];
        assert_eq!((tick.parent, tick.check), (2, Check::Empty));
        assert!(tick.keep_open && !tick.disabled && !tick.flyout);
        assert_eq!(RcPick::of_path(path), Some(RcPick::This("a".into())));
        let mut now = session("a", view(Check::Working, false, false));
        now.view.word = crate::remote_control::TURNING_ON;
        let fresh = rc_refresh(tick, path, &[now], 1).expect("the row");
        assert_eq!(fresh.label, RC_HEAD);
        assert_eq!(fresh.hint, "Turning on");
        assert!(fresh.disabled);
        let mut remote = claude("r");
        remote.local = false;
        remote.remote = true;
        for t in [shell("c"), remote] {
            assert!(
                !labels(&tab_rows(Some(&t), false, None, 0)).contains(&RC_HEAD.to_string()),
                "{t:?}"
            );
        }
    }

    /// Rule 1520: only the local Claude tabs are listed: no Codex or agy, plain shell, remote or other tab.
    #[test]
    fn only_local_claude_tabs_are_listed() {
        let mut remote = claude("remote");
        remote.local = false;
        let codex = other("codex", DetectedAgent::Codex);
        let agy = other("agy", DetectedAgent::Agy);
        assert!(codex.can_end() && agy.can_end());
        let tabs = [claude("a"), remote, codex, agy, shell("s")];
        assert_eq!(rc_listed(&tabs), ["a"]);
    }

    /// Rule 1525: "All sessions" is disabled when no row can act, and its box follows the acting rows only.
    #[test]
    fn all_sessions_never_touches_greyed_rows() {
        let rc = vec![
            session("a", view(Check::Ticked, true, true)),
            session("b", view(Check::Empty, false, false)),
        ];
        let rows = rc_rows(&rc, 4);
        assert_eq!(rows[1].0.check, Check::Ticked, "every acting row is on");
        assert!(!rows[1].0.disabled);
        let grey = vec![session("b", view(Check::Empty, false, false))];
        assert!(rc_rows(&grey, 4)[1].0.disabled);
    }

    /// Rule 1520: the Remote Control paths name their row, and no other path reads as one.
    #[test]
    fn the_rc_paths_round_trip() {
        assert_eq!(RcPick::of_path(&RcPick::All.path()), Some(RcPick::All));
        let t = RcPick::Tab("tab-7".into());
        assert_eq!(RcPick::of_path(&t.path()), Some(t));
        let t = RcPick::This("tab-7".into());
        assert_eq!(RcPick::of_path(&t.path()), Some(t));
        assert_eq!(RcPick::of_path(&format!("{ROW}rc-this:")), None);
        assert_eq!(RcPick::of_path(&rc_head_path()), None);
        assert_eq!(RcPick::of_path(&format!("{ROW}rc:")), None);
        assert_eq!(RcPick::of_path("rc:tab-7"), None);
        assert_eq!(Pick::of_path(&RcPick::All.path()), None);
    }

    /// Rules 1520 and 1721: with no Claude session the row is greyed with its reason and has no flyout, and a refresh
    /// leaves it so.
    #[test]
    fn no_claude_session_greys_the_remote_control_row() {
        let shells = vec![shell("c"), shell("d")];
        let rows = mark_rows(&shells, &[], &[], "", "");
        assert!(!labels(&rows).contains(&RC_ALL.to_string()));
        let (head, path) = rows.iter().find(|(r, _)| r.label == RC_HEAD).expect("row");
        assert!(head.disabled && !head.flyout);
        assert_eq!(head.hint, NONE_RUNNING);
        assert_eq!(rc_refresh(head, path, &[], 0), None);
    }

    /// Rule 1527: a refresh changes only the words, box and disabled of an existing row; a closed tab greys its row.
    #[test]
    fn a_refresh_changes_the_rows_in_place() {
        let rc = vec![session("a", view(Check::Empty, false, true))];
        let rows = rc_rows(&rc, 4);
        let now = vec![session("a", view(Check::Ticked, true, true))];
        let head = rc_refresh(&rows[0].0, &rows[0].1, &now, 1).expect("head");
        assert_eq!(
            (head.hint.as_str(), head.parent, head.flyout),
            ("1 of 1", -1, true)
        );
        let all = rc_refresh(&rows[1].0, &rows[1].1, &now, 1).expect("all");
        assert_eq!((all.check, all.hint.as_str()), (Check::Ticked, "1 of 1 on"));
        let a = rc_refresh(&rows[2].0, &rows[2].1, &now, 1).expect("a");
        assert_eq!((a.check, a.parent, a.keep_open), (Check::Ticked, 4, true));
        let gone = rc_refresh(&rows[2].0, &rows[2].1, &[], 1).expect("gone");
        assert!(gone.disabled && gone.label == "tab a");
        // Spec 4.4: the closed tab's row stays, so it still counts in M.
        let head = rc_refresh(&rows[0].0, &rows[0].1, &[], 1).expect("head");
        assert_eq!(head.hint, "0 of 1");
        let all = rc_refresh(&rows[1].0, &rows[1].1, &[], 1).expect("all");
        assert_eq!(all.hint, "0 of 1 on");
        assert_eq!(
            rc_refresh(&rows[0].0, "", &now, 1),
            None,
            "not a Remote Control row"
        );
    }

    #[test]
    fn the_question_counts_the_busy_sessions() {
        assert_eq!(ask_words(1).title, "1 session is working");
        let w = ask_words(3);
        assert_eq!(w.title, "3 sessions are working");
        assert_eq!((w.primary, w.alt), ("End now", "Wait"));
        assert!(!w.body.contains('\u{2014}') && !w.title.contains('\u{2014}'));
    }

    fn press(tab: &str, key: Press) -> Act {
        Act::Press {
            tab: tab.into(),
            key,
        }
    }

    /// A world of facts the test changes between steps.
    struct World(std::cell::RefCell<Vec<TabFacts>>);

    impl World {
        fn new(tabs: Vec<TabFacts>) -> Self {
            World(std::cell::RefCell::new(tabs))
        }
        fn set(&self, id: &str, f: impl FnOnce(&mut TabFacts)) {
            let mut v = self.0.borrow_mut();
            f(v.iter_mut().find(|t| t.id == id).expect("a tab"));
        }
        /// Claude's box shows what the keys typed: "/exit" after the exit, empty after the Enter.
        fn echo(&self, acts: &[Act]) {
            for a in acts {
                if let Act::Press { tab, key } = a {
                    match key {
                        Press::Exit => self.set(tab, |t| t.prompt_box = Some("/exit".into())),
                        Press::Compact => {
                            self.set(tab, |t| t.prompt_box = Some("/compact".into()));
                        }
                        Press::Enter => self.set(tab, |t| {
                            t.prompt_box = Some(String::new());
                            t.typed += 1;
                        }),
                        Press::Line(l) => self.set(tab, |t| {
                            t.prompt_box = Some(l.text());
                            t.typed += 1;
                            t.typed_ago = Some(0);
                        }),
                        Press::AccountExit | Press::Interrupt => {}
                    }
                }
            }
        }
        fn step(&self, r: &mut Runner, now: u64) -> Vec<Act> {
            let tabs = self.0.borrow().clone();
            let acts = r.step(now, &|id| tabs.iter().find(|t| t.id == id).cloned());
            self.echo(&acts);
            acts
        }
        fn end(&self, r: &mut Runner, interrupt: bool, now: u64) -> Vec<Act> {
            let acts = r.end(&self.all(), interrupt, now);
            self.echo(&acts);
            acts
        }
        fn all(&self) -> Vec<TabFacts> {
            self.0.borrow().clone()
        }
        /// Claude left the tab and the shell printed its prompt.
        fn left(&self, id: &str) {
            self.set(id, |t| {
                t.claude = false;
                t.other_agent = false;
                t.agent = None;
                t.prompts += 1;
                t.at_prompt = true;
            });
        }
    }

    /// Rule 1381: an idle Claude gets "/exit", then the Enter 300 ms later, and is done at the shell's next prompt.
    #[test]
    fn an_idle_claude_gets_exit_then_enter_and_the_tab_stays() {
        let w = World::new(vec![claude("a")]);
        let mut r = Runner::default();
        assert_eq!(w.end(&mut r, false, 1000), [press("a", Press::Exit)]);
        assert_eq!(r.next_due(1000), Some(1000 + ENTER_AFTER_MS));
        assert!(w.step(&mut r, 1000 + ENTER_AFTER_MS - 1).is_empty());
        assert_eq!(
            w.step(&mut r, 1000 + ENTER_AFTER_MS),
            [press("a", Press::Enter), Act::LookSoon]
        );
        // The prompt that was there before the Enter is not the shell coming back.
        assert!(w.step(&mut r, 1400).is_empty());
        w.left("a");
        assert_eq!(w.step(&mut r, 1500), [Act::LookSoon]);
        assert!(!r.active());
        assert_eq!(r.take_done(), [("a".to_string(), Outcome::Done)]);
    }

    /// Rule 1382: Wait ends a busy Claude once it is idle, however long that takes; the idle ones end at once.
    #[test]
    fn wait_ends_each_busy_claude_when_it_next_goes_idle() {
        let mut b = claude("b");
        b.busy = true;
        let w = World::new(vec![claude("a"), b]);
        let mut r = Runner::default();
        assert_eq!(
            w.end(&mut r, false, 0),
            [press("a", Press::Exit)],
            "no key for the busy one"
        );
        // Hours later it still works: nothing is pressed, and nothing is given up.
        assert!(
            !w.step(&mut r, 3_600_000)
                .iter()
                .any(|a| matches!(a, Act::Press { tab, .. } if tab == "b"))
        );
        assert!(r.tabs().contains(&"b".to_string()));
        w.set("b", |t| t.busy = false);
        let acts = w.step(&mut r, 3_600_100);
        assert!(acts.contains(&press("b", Press::Exit)), "{acts:?}");
    }

    /// Rule 1382: End now sends Escape to each busy Claude, waits for it to rest, then ends it; a turn that never rests
    /// is given up and left running.
    #[test]
    fn end_now_interrupts_first_and_gives_up_on_a_turn_that_never_rests() {
        let mut b = claude("b");
        b.busy = true;
        let mut c = claude("c");
        c.busy = true;
        let w = World::new(vec![claude("a"), b, c]);
        let mut r = Runner::default();
        let acts = w.end(&mut r, true, 0);
        assert_eq!(
            acts,
            [
                press("b", Press::Interrupt),
                press("c", Press::Interrupt),
                press("a", Press::Exit)
            ]
        );
        // Escape stops b at once, but it is looked at only after the settle.
        w.set("b", |t| t.busy = false);
        assert!(
            !w.step(&mut r, INTERRUPT_SETTLE_MS - 1)
                .contains(&press("b", Press::Exit))
        );
        assert!(
            w.step(&mut r, INTERRUPT_SETTLE_MS)
                .contains(&press("b", Press::Exit))
        );
        // c never rests: given up at the limit, never typed into.
        let acts = w.step(&mut r, INTERRUPT_WAIT_MS);
        assert!(
            !acts
                .iter()
                .any(|a| matches!(a, Act::Press { tab, .. } if tab == "c"))
        );
        assert!(r.take_done().contains(&("c".to_string(), Outcome::GaveUp)));
    }

    /// Rule 1381: a draft in Claude's prompt box keeps the tab (the Enter would send it), and an interrupted turn that
    /// put its words back is kept too.
    #[test]
    fn a_draft_keeps_the_tab() {
        let mut a = claude("a");
        a.prompt_box = Some("half a thought".into());
        let mut b = claude("b");
        b.busy = true;
        let w = World::new(vec![a, b]);
        let mut r = Runner::default();
        assert_eq!(w.end(&mut r, true, 0), [press("b", Press::Interrupt)]);
        w.set("b", |t| {
            t.busy = false;
            t.prompt_box = Some("the words it put back".into());
        });
        assert!(w.step(&mut r, INTERRUPT_SETTLE_MS).is_empty());
        let done = r.take_done();
        assert!(done.contains(&("a".to_string(), Outcome::KeptDraft)));
        assert!(done.contains(&("b".to_string(), Outcome::KeptDraft)));
    }

    /// Rule 1381: the Enter is checked again: a question that came up after "/exit" is never answered by it.
    #[test]
    fn a_question_after_exit_holds_the_enter_back() {
        let w = World::new(vec![claude("a")]);
        let mut r = Runner::default();
        w.end(&mut r, false, 0);
        w.set("a", |t| t.busy = true);
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        assert_eq!(r.take_done(), [("a".to_string(), Outcome::GaveUp)]);
    }

    /// Rule 1381: a shell that does not show its prompt again after the Enter is let go, as not back (the Enter went
    /// to Claude: rule 1544 still waits for the prompt).
    #[test]
    fn a_shell_that_never_comes_back_is_given_up() {
        let w = World::new(vec![claude("b")]);
        let mut r = Runner::default();
        w.end(&mut r, false, 0);
        w.step(&mut r, ENTER_AFTER_MS);
        assert!(w.step(&mut r, ENTER_AFTER_MS + LEAVE_WAIT_MS).is_empty());
        assert_eq!(r.take_done(), [("b".to_string(), Outcome::NotBack)]);
    }
    /// Rule 1380: a tab that closes, or turns remote, drops its job; nothing is typed into it.
    #[test]
    fn a_closed_tab_drops_its_job() {
        let mut b = claude("b");
        b.busy = true;
        let w = World::new(vec![b]);
        let mut r = Runner::default();
        w.end(&mut r, false, 0);
        w.set("b", |t| t.local = false);
        assert!(w.step(&mut r, 10).is_empty());
        assert_eq!(r.take_done(), [("b".to_string(), Outcome::Gone)]);
        assert!(r.step(20, &|_| None).is_empty());
    }

    /// Rule 1381: Start types the line in each tab that can take it, with its last session; none on zero tabs.
    #[test]
    fn start_types_the_line_in_each_free_shell() {
        let mut b = shell("b");
        b.session = Some(SID.into());
        let tabs = vec![shell("a"), b, claude("c")];
        assert_eq!(
            Runner::start(&tabs),
            [
                Act::Start {
                    tab: "a".into(),
                    shell: "pwsh".into(),
                    resume: None
                },
                Act::Start {
                    tab: "b".into(),
                    shell: "pwsh".into(),
                    resume: Some(SID.into())
                },
                Act::LookSoon
            ]
        );
        assert!(Runner::start(&[claude("c")]).is_empty());
    }

    /// A Wait for idle adds no deadline of its own (the window steps it as the tab's state moves); every timed phase
    /// does.
    #[test]
    fn only_timed_phases_are_due() {
        let mut b = claude("b");
        b.busy = true;
        let w = World::new(vec![b]);
        let mut r = Runner::default();
        w.end(&mut r, false, 0);
        assert_eq!(r.next_due(0), None);
        let mut r = Runner::default();
        w.end(&mut r, true, 0);
        assert_eq!(r.next_due(0), Some(INTERRUPT_SETTLE_MS));
        // Past the settle, the deadline is next: a time already gone would wake the timer on every tick.
        assert_eq!(r.next_due(INTERRUPT_SETTLE_MS + 1), Some(INTERRUPT_WAIT_MS));
        // "/exit" typed: the Enter, then the echo's deadline.
        let w = World::new(vec![claude("a")]);
        let mut r = Runner::default();
        r.end(&w.all(), false, 0);
        assert_eq!(r.next_due(0), Some(ENTER_AFTER_MS));
        assert_eq!(
            r.next_due(ENTER_AFTER_MS + 1),
            Some(ENTER_AFTER_MS + ECHO_WAIT_MS)
        );
    }

    /// Review: a second pick acts on its own tabs only; the jobs already under way go on.
    #[test]
    fn a_second_pick_leaves_the_other_jobs_alone() {
        let w = World::new(vec![claude("a"), claude("b")]);
        let mut r = Runner::default();
        let only_a: Vec<TabFacts> = w.all().into_iter().filter(|t| t.id == "a").collect();
        let acts = r.end(&only_a, false, 0);
        w.echo(&acts);
        w.step(&mut r, ENTER_AFTER_MS);
        let only_b: Vec<TabFacts> = w.all().into_iter().filter(|t| t.id == "b").collect();
        let acts = r.end(&only_b, false, 400);
        assert_eq!(acts, [press("b", Press::Exit)]);
        assert!(r.take_done().is_empty(), "a is not dropped");
        w.left("a");
        w.step(&mut r, 500);
        assert!(r.take_done().contains(&("a".to_string(), Outcome::Done)));
        assert_eq!(r.tabs(), ["b"]);
    }

    /// Review: picking again while "/exit" waits for its Enter types no second "/exit".
    #[test]
    fn a_pick_again_never_types_exit_twice() {
        let w = World::new(vec![claude("a")]);
        let mut r = Runner::default();
        assert_eq!(w.end(&mut r, false, 0), [press("a", Press::Exit)]);
        assert!(w.end(&mut r, false, 100).is_empty());
        assert_eq!(
            w.step(&mut r, ENTER_AFTER_MS),
            [press("a", Press::Enter), Act::LookSoon]
        );
        assert!(w.end(&mut r, true, 400).is_empty());
    }

    /// Review: the shell's prompt came after the last key, so the shell is in front, not Claude (a stale agent
    /// mark): nothing is typed.
    #[test]
    fn a_shell_at_its_prompt_gets_no_exit() {
        let mut a = claude("a");
        a.at_prompt = true;
        a.prompts = 1;
        let w = World::new(vec![a]);
        let mut r = Runner::default();
        assert!(w.end(&mut r, false, 0).is_empty());
        assert_eq!(r.take_done(), [("a".to_string(), Outcome::Done)]);
    }

    /// Review: no prompt box on the screen (a picker, a menu, an editor): "/exit" is never typed.
    #[test]
    fn no_prompt_box_gets_no_exit() {
        let mut a = claude("a");
        a.prompt_box = None;
        let w = World::new(vec![a]);
        let mut r = Runner::default();
        assert!(w.end(&mut r, false, 0).is_empty());
        assert_eq!(r.take_done(), [("a".to_string(), Outcome::NoPrompt)]);
    }

    /// Review: the Enter waits for "/exit" to show in the box, and is never pressed when the box shows anything
    /// else (the person typed meanwhile) or is gone.
    #[test]
    fn the_enter_waits_for_the_echo_and_never_sends_other_words() {
        let w = World::new(vec![claude("a"), claude("b"), claude("c")]);
        let mut r = Runner::default();
        r.end(&w.all(), false, 0);
        // a: the echo is late; b: the person typed too; c: the box went.
        w.set("b", |t| t.prompt_box = Some("/exit and more".into()));
        w.set("c", |t| t.prompt_box = None);
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        w.set("a", |t| t.prompt_box = Some("/exit".into()));
        assert_eq!(
            w.step(&mut r, ENTER_AFTER_MS + 100),
            [press("a", Press::Enter), Act::LookSoon]
        );
        assert!(w.step(&mut r, ENTER_AFTER_MS + ECHO_WAIT_MS).is_empty());
        let done = r.take_done();
        assert!(
            done.contains(&("b".to_string(), Outcome::GaveUp)),
            "{done:?}"
        );
        assert!(
            done.contains(&("c".to_string(), Outcome::GaveUp)),
            "{done:?}"
        );
    }

    impl World {
        fn compact(&self, r: &mut Runner, ids: &[&str], now: u64) -> Vec<Act> {
            let tabs: Vec<TabFacts> = self
                .all()
                .into_iter()
                .filter(|t| ids.contains(&t.id.as_str()))
                .collect();
            let acts = r.compact(&tabs, now);
            self.echo(&acts);
            acts
        }
    }

    /// Rule 1722: an idle Claude gets "/compact" at once, its Enter once the box shows it, and the job is done: Claude
    /// stays, nothing waits for a shell prompt.
    #[test]
    fn an_idle_claude_compacts_at_once_and_the_enter_waits_for_the_echo() {
        let w = World::new(vec![claude("a")]);
        let mut r = Runner::default();
        assert_eq!(w.compact(&mut r, &["a"], 0), [press("a", Press::Compact)]);
        assert!(!r.compact_queued("a"), "typed, no longer queued");
        assert!(w.step(&mut r, ENTER_AFTER_MS - 1).is_empty());
        assert_eq!(w.step(&mut r, ENTER_AFTER_MS), [press("a", Press::Enter)]);
        assert_eq!(r.take_compacts_done(), [("a".to_string(), Outcome::Sent)]);
        assert!(!r.active());
    }

    /// Rule 1722: a busy Claude's compact is queued, not refused, and fires once when the turn ends, with no limit on
    /// the wait; a second pick while it waits adds nothing.
    #[test]
    fn a_busy_claudes_compact_waits_for_the_turn_and_fires_once() {
        let mut b = claude("b");
        b.busy = true;
        let w = World::new(vec![b]);
        let mut r = Runner::default();
        assert!(w.compact(&mut r, &["b"], 0).is_empty());
        assert!(r.compact_queued("b"));
        assert_eq!(r.queued_compacts(), ["b"]);
        assert_eq!(r.next_due(0), None, "waits on the tab, not the clock");
        assert!(
            w.step(&mut r, 3_600_000).is_empty(),
            "an hour later still waits"
        );
        assert!(
            w.compact(&mut r, &["b"], 10).is_empty(),
            "a second pick adds nothing"
        );
        // The turn ends; a draft the person writes holds it back; the box shows no box at first.
        w.set("b", |t| {
            t.busy = false;
            t.prompt_box = None;
        });
        assert!(w.step(&mut r, 3_600_100).is_empty());
        w.set("b", |t| t.prompt_box = Some("half a thought".into()));
        assert!(w.step(&mut r, 3_600_200).is_empty());
        assert!(r.compact_queued("b"));
        // The draft is cleared: the compact waits for the box to settle, then fires on its own clock.
        w.set("b", |t| t.prompt_box = Some(String::new()));
        let settled = 3_600_200 + DRAFT_SETTLE_MS;
        assert!(w.step(&mut r, 3_600_300).is_empty(), "not at once");
        assert_eq!(r.next_due(3_600_300), Some(settled));
        assert_eq!(w.step(&mut r, settled), [press("b", Press::Compact)]);
        assert_eq!(
            w.step(&mut r, settled + ENTER_AFTER_MS),
            [press("b", Press::Enter)]
        );
        assert_eq!(r.take_compacts_done(), [("b".to_string(), Outcome::Sent)]);
        // Once: nothing more is typed.
        assert!(w.step(&mut r, 3_700_000).is_empty());
        assert!(!r.active());
    }

    /// Rule 1722: a queued compact goes with its tab, with its agent, or when taken back; one already typed goes on.
    #[test]
    fn a_queued_compact_is_dropped_with_its_tab_or_agent_or_on_cancel() {
        let mut a = claude("a");
        a.busy = true;
        let mut b = a.clone();
        b.id = "b".into();
        let mut c = a.clone();
        c.id = "c".into();
        let w = World::new(vec![a, b, c]);
        let mut r = Runner::default();
        w.compact(&mut r, &["a", "b", "c"], 0);
        assert_eq!(r.queued_compacts(), ["a", "b", "c"]);
        // a closes, b's agent leaves, c is taken back.
        w.set("a", |t| t.local = false);
        w.left("b");
        r.cancel_compact("c");
        assert!(w.step(&mut r, 10).is_empty());
        let done = r.take_compacts_done();
        assert!(done.contains(&("a".to_string(), Outcome::Gone)), "{done:?}");
        assert!(
            done.contains(&("b".to_string(), Outcome::Dropped)),
            "{done:?}"
        );
        assert!(
            done.contains(&("c".to_string(), Outcome::Dropped)),
            "{done:?}"
        );
        assert!(!r.active());
        // A compact already typed is not taken back.
        let w = World::new(vec![claude("d")]);
        w.compact(&mut r, &["d"], 0);
        r.cancel_compact("d");
        assert_eq!(w.step(&mut r, ENTER_AFTER_MS), [press("d", Press::Enter)]);
    }

    /// Rule 1799: a compact picked while a Remote Control job has the tab waits for that job, then goes.
    #[test]
    fn a_compact_waits_for_a_remote_control_job() {
        let mut run = Runner::default();
        let mut a = claude("a");
        a.rc_job = true;
        assert!(run.compact(std::slice::from_ref(&a), 0).is_empty());
        assert!(run.compact_queued("a"));
        assert!(run.step(60_000, &|_| Some(a.clone())).is_empty());
        a.rc_job = false;
        assert_eq!(
            run.step(60_010, &|_| Some(a.clone())),
            [Act::Press {
                tab: "a".into(),
                key: Press::Compact
            }]
        );
    }

    /// Rule 1722: an End picked while a compact waits takes its place; a compact never joins an End under way.
    #[test]
    fn end_takes_the_place_of_a_queued_compact() {
        let mut a = claude("a");
        a.busy = true;
        let w = World::new(vec![a, claude("b")]);
        let mut r = Runner::default();
        w.compact(&mut r, &["a"], 0);
        assert!(w.end(&mut r, false, 0).contains(&press("b", Press::Exit)));
        assert!(!r.compact_queued("a"), "the end waits there now");
        assert!(
            w.compact(&mut r, &["b"], 1).is_empty(),
            "b's exit goes on alone"
        );
        w.set("a", |t| t.busy = false);
        assert_eq!(w.step(&mut r, 2), [press("a", Press::Exit)]);
    }

    /// Rules 1722 and 1813: an agent Flare cannot read, a remote or a plain shell get no compact and no end.
    #[test]
    fn an_agent_flare_cannot_read_gets_no_key() {
        let mut unnamed = other("u", DetectedAgent::Other);
        unnamed.agent = None;
        let mut remote = other("r", DetectedAgent::Codex);
        remote.local = false;
        let all = vec![
            other("x", DetectedAgent::Other),
            unnamed,
            remote,
            shell("s"),
        ];
        let w = World::new(all);
        let mut r = Runner::default();
        assert!(w.compact(&mut r, &["x", "u", "r", "s"], 0).is_empty());
        assert!(w.end(&mut r, true, 0).is_empty());
        assert!(!r.active());
    }

    /// Rule 1813: Codex and agy take the same two words as Claude, each Enter only once the box shows the word.
    #[test]
    fn codex_and_agy_take_the_same_words_as_claude() {
        for kind in [DetectedAgent::Codex, DetectedAgent::Agy] {
            let w = World::new(vec![other("a", kind)]);
            let mut r = Runner::default();
            assert_eq!(w.compact(&mut r, &["a"], 0), [press("a", Press::Compact)]);
            w.set("a", |t| t.prompt_box = Some("/compact now".into()));
            assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty(), "other words");
            w.set("a", |t| t.prompt_box = Some("/compact".into()));
            assert_eq!(
                w.step(&mut r, ENTER_AFTER_MS + 1),
                [press("a", Press::Enter)]
            );
            assert_eq!(r.take_compacts_done(), [("a".to_string(), Outcome::Sent)]);
            assert_eq!(w.end(&mut r, false, 1000), [press("a", Press::Exit)]);
            assert_eq!(
                w.step(&mut r, 1000 + ENTER_AFTER_MS),
                [press("a", Press::Enter), Act::LookSoon]
            );
            w.left("a");
            w.step(&mut r, 1500);
            assert_eq!(r.take_done(), [("a".to_string(), Outcome::Done)]);
        }
    }

    /// Rules 1382 and 1813: End now presses Escape on a Codex or agy at work, never on a question of theirs (not
    /// measured): that one is left running when nobody answers it in time.
    #[test]
    fn end_now_sends_no_escape_to_a_question_of_codex_or_agy() {
        for kind in [DetectedAgent::Codex, DetectedAgent::Agy] {
            let mut works = other("w", kind);
            works.busy = true;
            let mut asks = other("q", kind);
            asks.busy = true;
            asks.question = true;
            let w = World::new(vec![works, asks]);
            let mut r = Runner::default();
            assert_eq!(w.end(&mut r, true, 0), [press("w", Press::Interrupt)]);
            assert!(w.step(&mut r, INTERRUPT_WAIT_MS).is_empty());
            assert!(r.take_done().contains(&("q".to_string(), Outcome::GaveUp)));
        }
        let mut c = claude("c");
        c.busy = true;
        c.question = true;
        let w = World::new(vec![c]);
        assert_eq!(
            w.end(&mut Runner::default(), true, 0),
            [press("c", Press::Interrupt)]
        );
    }

    /// Rule 1813: a box with rows out of sight is a draft, also when the one row on the screen is empty or holds the word;
    /// and agy's note counts in its box only, not as a message above a picker.
    #[test]
    fn rows_out_of_sight_are_a_draft_and_agys_note_counts_in_its_box_only() {
        let rule = "\u{2500}".repeat(40);
        let screen = |rows: &[&str], cursor| BoxScreen {
            lines: rows
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let mut l = BoxLine::text(i, &format!("{r:<40}"));
                    // agy writes its count of rows in grey.
                    if r.contains(" more line") {
                        l.cells.iter_mut().skip(2).for_each(|c| c.ghost = true);
                    }
                    l
                })
                .collect(),
            cols: 40,
            cursor,
        };
        for (word, col) in [("", 2), ("/exit", 7)] {
            let row = format!("  {word}");
            let s = screen(
                &[&rule, "> \u{2191} 5 more lines", &row, &rule],
                Some((2, col)),
            );
            let t = read_prompt(agent_prompt(AgentKind::Agy), &s).expect("a box");
            assert_eq!((t.text().as_str(), t.hidden), (word, (5, 0)));
            let read = box_text(AgentKind::Agy, &s).expect("a box");
            assert!(!read.is_empty() && read != word, "{read:?}");
        }
        let note = "> Nothing to compact yet.";
        let boxed = screen(&[&rule, note, &rule], None);
        assert_eq!(box_text(AgentKind::Agy, &boxed), Some(String::new()));
        let sent = screen(&[&rule, note, "", "Select a model", &rule], None);
        assert_eq!(box_text(AgentKind::Agy, &sent), None);
    }

    /// Rule 1813: a job is for the agent it was picked for: another one started in the tab meanwhile gets no key, nor the
    /// Enter of a word already typed.
    #[test]
    fn another_agent_in_the_tab_drops_the_job() {
        let mut x = other("x", DetectedAgent::Codex);
        x.busy = true;
        let w = World::new(vec![x, other("y", DetectedAgent::Codex)]);
        let mut r = Runner::default();
        assert_eq!(w.end(&mut r, false, 0), [press("y", Press::Exit)]);
        for id in ["x", "y"] {
            w.set(id, |t| {
                t.busy = false;
                t.claude = true;
                t.other_agent = false;
                t.agent = None;
            });
        }
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        assert!(!r.active());
    }

    /// A tab sitting on Claude's "This session belongs to another account" dialog exits with `n` (`Press::AccountExit`)
    /// instead of "/exit", and finishes Done once the shell prompt returns.
    #[test]
    fn the_account_mismatch_dialog_exits_with_n() {
        let mut a = claude("a");
        a.prompt_box = None;
        a.account_dialog = true;
        let w = World::new(vec![a]);
        let mut r = Runner::default();
        assert_eq!(
            w.end(&mut r, false, 0),
            [press("a", Press::AccountExit), Act::LookSoon]
        );
        assert!(r.take_done().is_empty());
        w.set("a", |t| {
            t.claude = false;
            t.account_dialog = false;
            t.at_prompt = true;
            t.prompts = 1;
        });
        assert_eq!(w.step(&mut r, 200), [Act::LookSoon]);
        assert_eq!(r.take_done(), [("a".to_string(), Outcome::Done)]);
    }

    /// An idle Claude a line of Flare's own may go into.
    fn free(id: &str) -> TabFacts {
        TabFacts {
            session_now: Some(SID.into()),
            typed: 3,
            typed_ago: Some(QUIET_MS),
            prompt_hooks: 2,
            looks: 5,
            look_claude: true,
            asks_nothing: true,
            ..claude(id)
        }
    }

    const LINE: FixedLine = FixedLine::Continue;

    fn look(tab: &str) -> Act {
        Act::Look { tab: tab.into() }
    }

    impl World {
        fn say(&self, r: &mut Runner, id: &str, now: u64) -> Vec<Act> {
            let all = self.all();
            let f = all.iter().find(|t| t.id == id).expect("a tab");
            r.say(f, LINE, now)
        }
        /// The process poll answered about the tab.
        fn looked(&self, id: &str, claude: bool) {
            self.set(id, |t| {
                t.looks += 1;
                t.look_claude = claude;
            });
        }
        /// A runner whose line is typed in "a" at 0 ms, its Enter not yet pressed.
        fn typed_line(&self) -> Runner {
            let mut r = Runner::default();
            assert_eq!(self.say(&mut r, "a", 0), [look("a")]);
            self.looked("a", true);
            assert_eq!(
                self.step(&mut r, 0),
                [press("a", Press::Line(LINE)), look("a")]
            );
            r
        }
    }

    fn ends(r: &mut Runner) -> Vec<Outcome> {
        assert!(r.take_done().is_empty() && r.take_compacts_done().is_empty());
        r.take_lines_done().into_iter().map(|d| d.why).collect()
    }

    /// Nothing is typed on the old answer of the process poll: a new one must say Claude, and one that says anything
    /// else ends it.
    #[test]
    fn a_line_is_typed_only_after_a_fresh_look_that_says_claude() {
        let w = World::new(vec![free("a")]);
        let mut r = Runner::default();
        assert_eq!(w.say(&mut r, "a", 0), [look("a")]);
        assert!(r.holds("a") && !r.typed("a"), "nothing typed yet");
        assert!(w.step(&mut r, 100).is_empty(), "the old answer");
        assert!(w.say(&mut r, "a", 100).is_empty(), "one line a tab");
        w.looked("a", true);
        assert_eq!(
            w.step(&mut r, 200),
            [press("a", Press::Line(LINE)), look("a")]
        );
        assert!(r.typed("a"), "every other typer waits");
        for left in [false, true] {
            let w = World::new(vec![free("a")]);
            let mut r = Runner::default();
            w.say(&mut r, "a", 0);
            w.looked("a", false);
            w.set("a", |t| t.claude = !left);
            assert!(w.step(&mut r, 100).is_empty());
            assert_eq!(ends(&mut r), [Outcome::NotTyped]);
        }
    }

    /// Every fact that must hold, one at a time: with it wrong a line neither starts nor, when it changes during the
    /// look, is typed.
    #[test]
    fn a_line_goes_nowhere_while_claude_works_asks_or_has_no_box() {
        let wrong: [fn(&mut TabFacts); 14] = [
            |t| t.busy = true,
            |t| t.asks_nothing = false,
            |t| t.prompt_box = None,
            |t| {
                t.prompt_box = None;
                t.account_dialog = true;
            },
            |t| t.rc_job = true,
            |t| t.held = true,
            |t| t.at_prompt = true,
            |t| t.look_claude = false,
            |t| t.session_now = None,
            |t| t.claude = false,
            |t| t.remote = true,
            |t| t.typed_ago = Some(0),
            |t| {
                t.claude = false;
                t.other_agent = true;
                t.agent = Some(DetectedAgent::Codex);
            },
            |t| t.prompt_box = Some("half a thought".into()),
        ];
        for (i, f) in wrong.into_iter().enumerate() {
            let w = World::new(vec![free("a")]);
            w.set("a", f);
            let mut r = Runner::default();
            assert!(w.say(&mut r, "a", 0).is_empty(), "{i}");
            assert!(!r.active() && r.take_lines_done().is_empty(), "{i}");
            let w = World::new(vec![free("a")]);
            w.say(&mut r, "a", 0);
            w.looked("a", true);
            w.set("a", f);
            assert!(w.step(&mut r, 100).is_empty(), "{i}");
            assert_eq!(ends(&mut r), [Outcome::NotTyped], "{i}");
        }
        // Facts that never read the whole screen take no line.
        assert!(
            !TabFacts {
                asks_nothing: false,
                ..free("a")
            }
            .takes_line()
        );
        // A pull request with nothing to tell.
        let none = FixedLine::PullRequest {
            number: std::num::NonZeroU32::MIN,
            checks: false,
            conflict: false,
            review: false,
        };
        assert!(Runner::default().say(&free("a"), none, 0).is_empty());
    }

    /// Words the person put in the box after the line went in: no Enter, and they stay.
    #[test]
    fn a_line_never_joins_a_draft() {
        for text in ["Continue where you left off. Not", "x", ""] {
            let w = World::new(vec![free("a")]);
            let mut r = w.typed_line();
            w.looked("a", true);
            w.set("a", |t| t.prompt_box = Some(text.into()));
            assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty(), "{text}");
            assert!(w.step(&mut r, LINE_LOOK_MS).is_empty(), "{text}");
            assert_eq!(ends(&mut r), [Outcome::GaveUp], "{text}");
        }
        // The box reads right again, but a key of somebody else came between.
        let w = World::new(vec![free("a")]);
        let mut r = w.typed_line();
        w.looked("a", true);
        w.set("a", |t| t.typed += 1);
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        assert_eq!(ends(&mut r), [Outcome::GaveUp]);
    }

    #[test]
    fn a_key_in_the_last_ten_seconds_holds_a_line_back() {
        let mut f = free("a");
        f.typed_ago = Some(QUIET_MS - 1);
        assert!(!f.takes_line());
        f.typed_ago = Some(QUIET_MS);
        assert!(f.takes_line());
        f.typed_ago = None;
        assert!(f.takes_line(), "never typed in");
    }

    #[test]
    fn a_key_typed_during_the_look_ends_the_job_with_nothing_written() {
        let w = World::new(vec![free("a")]);
        let mut r = Runner::default();
        w.say(&mut r, "a", 0);
        w.looked("a", true);
        // The count alone says it, whatever the time of the last key reads.
        w.set("a", |t| t.typed += 1);
        assert!(w.step(&mut r, 100).is_empty());
        assert_eq!(
            r.take_lines_done(),
            [LineDone {
                tab: "a".into(),
                line: LINE,
                typed: 3,
                why: Outcome::NotTyped
            }]
        );
    }

    /// Another session, a new prompt or another agent: no text before it is typed, no Enter after.
    #[test]
    fn another_session_or_agent_gets_no_text_and_no_enter() {
        let changes: [fn(&mut TabFacts); 4] = [
            |t| t.session_now = Some("b44e954e-a9cf-4ba9-a3c0-99ec6795d1d9".into()),
            |t| t.prompt_hooks += 1,
            |t| t.look_claude = false,
            |t| {
                t.claude = false;
                t.other_agent = true;
                t.agent = Some(DetectedAgent::Codex);
            },
        ];
        for change in changes {
            let w = World::new(vec![free("a")]);
            let mut r = Runner::default();
            w.say(&mut r, "a", 0);
            w.looked("a", true);
            w.set("a", change);
            assert!(w.step(&mut r, 100).is_empty());
            assert_eq!(ends(&mut r), [Outcome::NotTyped]);
            let w = World::new(vec![free("a")]);
            let mut r = w.typed_line();
            w.looked("a", true);
            w.set("a", change);
            assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
            assert_eq!(ends(&mut r), [Outcome::GaveUp]);
        }
    }

    #[test]
    fn the_enter_waits_for_the_exact_line_and_a_second_look() {
        let w = World::new(vec![free("a")]);
        let mut r = w.typed_line();
        assert_eq!(r.next_due(0), Some(ENTER_AFTER_MS));
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty(), "no second look");
        w.set("a", |t| t.prompt_box = Some("Continue where".into()));
        w.looked("a", true);
        assert!(w.step(&mut r, ENTER_AFTER_MS + 50).is_empty(), "half drawn");
        w.set("a", |t| t.prompt_box = Some(LINE.text()));
        assert_eq!(
            w.step(&mut r, ENTER_AFTER_MS + 100),
            [press("a", Press::Enter)]
        );
        assert!(!r.active());
        let done = r.take_lines_done();
        assert_eq!((done[0].typed, &done[0].why), (3, &Outcome::Sent));
        assert_eq!(w.all()[0].typed, 5, "the words and the Enter");
        // A question that comes up over the typed line gets no Enter.
        let w = World::new(vec![free("a")]);
        let mut r = w.typed_line();
        w.looked("a", true);
        w.set("a", |t| t.asks_nothing = false);
        assert!(w.step(&mut r, ENTER_AFTER_MS).is_empty());
        assert_eq!(ends(&mut r), [Outcome::GaveUp]);
    }

    /// The longest line in a narrow box: the reader joins its rows to the same words.
    #[test]
    fn a_line_that_wrapped_in_a_narrow_box_still_reads_the_same() {
        let line = FixedLine::PullRequest {
            number: std::num::NonZeroU32::new(12).unwrap(),
            checks: true,
            conflict: true,
            review: true,
        };
        let rule = "\u{2500}".repeat(32);
        let rows: Vec<String> = [
            rule.as_str(),
            "\u{276f} Pull request 12: checks failed,",
            "  merge conflict, new review or",
            "  comment from a member or",
            "  collaborator. Please look into",
            "  it.",
            rule.as_str(),
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(flare_agent::question::prompt_text(&rows), Some(line.text()));
    }

    #[test]
    fn a_look_that_never_answers_types_nothing() {
        let w = World::new(vec![free("a")]);
        let mut r = Runner::default();
        w.say(&mut r, "a", 0);
        assert_eq!(r.next_due(0), Some(LINE_LOOK_MS));
        assert!(w.step(&mut r, LINE_LOOK_MS - 1).is_empty());
        assert!(w.step(&mut r, LINE_LOOK_MS).is_empty());
        assert_eq!(ends(&mut r), [Outcome::NotTyped]);
        // The second look has a limit too: the words stay, with no Enter.
        let mut r = w.typed_line();
        assert!(w.step(&mut r, LINE_LOOK_MS).is_empty());
        assert_eq!(ends(&mut r), [Outcome::GaveUp]);
        assert_eq!(w.all()[0].prompt_box, Some(LINE.text()));
    }

    /// A hidden session and a remote tab are no local tab here: no line starts, and one under way goes with its tab.
    #[test]
    fn a_hidden_or_remote_tab_gets_no_line() {
        let w = World::new(vec![free("a")]);
        w.set("a", |t| t.local = false);
        let mut r = Runner::default();
        assert!(w.say(&mut r, "a", 0).is_empty());
        w.set("a", |t| t.local = true);
        w.say(&mut r, "a", 0);
        w.set("a", |t| t.local = false);
        w.looked("a", true);
        assert!(w.step(&mut r, 10).is_empty());
        assert_eq!(ends(&mut r), [Outcome::Gone]);
    }

    /// What the person picks goes first: before the words are typed it takes the line's place, after them it waits until
    /// the line is done and is not lost.
    #[test]
    fn a_pick_goes_before_an_untyped_line_and_after_a_typed_one() {
        let w = World::new(vec![free("a")]);
        let mut r = Runner::default();
        w.say(&mut r, "a", 0);
        assert_eq!(w.compact(&mut r, &["a"], 10), [press("a", Press::Compact)]);
        assert_eq!(r.take_lines_done()[0].why, Outcome::NotTyped);
        assert!(w.say(&mut r, "a", 20).is_empty(), "a job is there");

        for end in [false, true] {
            let w = World::new(vec![free("a")]);
            let mut r = w.typed_line();
            // The echo is late: the box still reads empty, and the pick must not type into it.
            w.set("a", |t| t.prompt_box = Some(String::new()));
            let acts = if end {
                w.end(&mut r, false, 10)
            } else {
                w.compact(&mut r, &["a"], 10)
            };
            assert!(acts.is_empty(), "{acts:?}");
            w.set("a", |t| t.prompt_box = Some(LINE.text()));
            w.looked("a", true);
            assert_eq!(w.step(&mut r, ENTER_AFTER_MS), [press("a", Press::Enter)]);
            assert_eq!(r.take_lines_done()[0].why, Outcome::Sent);
            assert!(w.step(&mut r, ENTER_AFTER_MS + 1).is_empty(), "settles");
            let word = if end { Press::Exit } else { Press::Compact };
            assert_eq!(
                w.step(&mut r, ENTER_AFTER_MS + DRAFT_SETTLE_MS),
                [press("a", word)]
            );
        }
    }
}
