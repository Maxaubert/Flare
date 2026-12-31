//! What a tool says and what the person answers, the same for every tool.

use serde_json::Value;

use crate::input::Input;
use crate::step::{Diff, Kind};

/// Something the tool said.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The tool is up: its id for this session (to resume it later) and the model it runs.
    Ready { session: String, model: String },
    /// The session's id, when the tool names it before [`Event::Ready`], or when it goes on in another session (a
    /// `/clear`). What holds the session (`crate::writer`) moves with it.
    Session(String),
    /// How it asks for permission now.
    Mode(Mode),
    /// The model it was told to use is the one that answers from here on.
    Model(String),
    /// It refused something, or asked for something that no chat can show. What was on before stays on.
    Refused(Refusal),
    /// The slash commands and skills it offers.
    Commands(Vec<Command>),
    /// The models it offers.
    Models(Vec<ModelOffer>),
    /// It took the person's message with this id: what comes next answers it.
    Took(String),
    /// A stop came before it took the person's message with this id, and it dropped it. It may still take it after all
    /// ([`Event::Took`]).
    NotTaken(String),
    /// The next piece of the answer.
    Text(String),
    /// It began a step (reads a file, searches the web). `input`: what the tool was given, bounded.
    Step {
        id: String,
        title: String,
        kind: Kind,
        input: Input,
        /// What it changes, file by file. Read from the whole input, not from the bounded one.
        diffs: Vec<Diff>,
    },
    /// That step ended.
    StepDone { id: String, ok: bool },
    /// It asks the person, and waits.
    Ask(Ask),
    /// It no longer waits for the answer to the question with this id.
    AskGone(String),
    /// What it used, as far as the tool said it.
    Usage(Usage),
    /// Work that goes on after a turn: a command or an agent in the background, a wake-up it planned. True as long as there
    /// may be some, also when nobody can tell. The process must not be ended for being quiet then.
    Behind(bool),
    /// Why the turn that ends now failed, in the tool's own word for it (`rate_limit`, `authentication_failed`). It comes
    /// right before the [`Event::TurnEnd`] of a turn that failed, when the tool named a reason. Never read out of the text.
    Why(String),
    /// The usage limit that ended this turn takes work again at this second of the clock. Right before [`Event::Why`], when
    /// the tool said it.
    Resets(i64),
    /// A turn ended.
    TurnEnd(End),
    /// The chat with this process is over. `error`: its last words, when it did not end well. Only [`Event::Gone`] comes
    /// after it.
    Closed { error: Option<String> },
    /// The process and all that it started are gone: from here on another program may write to the session, not before.
    /// It comes right behind [`Event::Closed`], or later when the system could not end the process in time. It is the
    /// last one.
    Gone,
    /// Something this crate does not read, as it came: a newer tool, a hook's output, a task's news. `kind` is the
    /// tool's own name for it (`system/hook_response`, `turn/plan/updated`). It never ends the run. It may hold what the
    /// person or a page wrote: not for a log.
    Other { kind: String, raw: Value },
}

/// What did not go as asked ([`Event::Refused`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A form or a page of this server ("" when it has no name): nobody here can show it, so it got no answer.
    Form(String),
    /// A question that takes none of the answers that a chat can give. It got a no.
    Answers,
    /// The model that was picked, and why not.
    Model {
        id: String,
        why: String,
    },
    Mode {
        mode: Mode,
        why: String,
    },
}

/// Tokens and the context window. Each number is the tool's own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// The turn so far, without what the tool's own agents used. Claude Code says it at the turn's end only.
    pub turn: Option<Tokens>,
    /// The tokens in the context after the newest answer, and the most it takes. `None`: not said (yet).
    pub context: Option<u64>,
    pub window: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tokens {
    /// Read anew: what came from the cache is not in it.
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
}

/// How a tool asks for permission: Claude Code's modes. Codex has none here, its own settings decide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// It asks for what the settings do not allow (`default`).
    Ask,
    AcceptEdits,
    /// It only reads and plans, then asks about the plan ([`AskKind::Plan`]).
    Plan,
    /// A classifier decides.
    Auto,
    /// What the settings do not allow is refused without a question.
    DontAsk,
    /// Everything runs. Claude Code takes it only when it was started for it.
    Bypass,
    /// One we do not know, by its own name.
    Other(String),
}

impl Mode {
    /// Claude Code's name for it.
    pub fn name(&self) -> &str {
        match self {
            Mode::Ask => "default",
            Mode::AcceptEdits => "acceptEdits",
            Mode::Plan => "plan",
            Mode::Auto => "auto",
            Mode::DontAsk => "dontAsk",
            Mode::Bypass => "bypassPermissions",
            Mode::Other(n) => n,
        }
    }

    pub fn from_name(name: &str) -> Mode {
        let known = [
            Mode::Ask,
            Mode::AcceptEdits,
            Mode::Plan,
            Mode::Auto,
            Mode::DontAsk,
            Mode::Bypass,
        ];
        let found = known.into_iter().find(|m| m.name() == name);
        found.unwrap_or_else(|| Mode::Other(name.to_string()))
    }
}

/// Why a session did not go on, from the last words of a tool that ended ([`Event::Closed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// The tool does not have it (any more).
    Unknown,
    /// The tool has it already: Claude Code's `--session-id` is to be resumed, and a Codex session is open in another Codex.
    Taken,
}

/// Claude Code 2.1.358 and codex-cli 0.180.0.
pub fn lost(error: &str) -> Option<Lost> {
    if error.contains("No conversation found with session ID")
        || error.contains("no rollout found for thread id")
    {
        Some(Lost::Unknown)
    } else if (error.contains("Session ID") && error.contains("is already in use"))
        || error.contains("already has an active writer")
    {
        Some(Lost::Taken)
    } else {
        None
    }
}

/// How a turn ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    Done,
    /// The person stopped it.
    Stopped,
    /// It failed, with what the tool says about it.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub about: String,
    /// What may stand behind it ("[file]"), empty for nothing.
    pub args: String,
}

/// A model that a tool offers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelOffer {
    /// What the tool takes for it ("default", "opus").
    pub id: String,
    /// The id of the model that answers then ("claude-opus-5-6"), empty when the tool does not say it.
    pub resolves: String,
    /// The tool's own words for it.
    pub name: String,
    pub about: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub id: String,
    pub kind: AskKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AskKind {
    /// It wants to do something that its own settings do not allow by themselves.
    Permission {
        /// The tool's own name for it, whole ("Bash", "mcp__server__open_tab"): the title may not tell them apart.
        tool: String,
        /// "Write notes.txt", "Run a command". Never the tool's own description of what it does.
        title: String,
        /// All of what it would do, a name and a value each, the one that matters first. Never cut, and characters that
        /// do not show are written out. The page draws names apart from values: a value may hold line ends.
        detail: Vec<(String, String)>,
        /// What a yes for the rest of the chat would allow, a line each, to show beside that button. Empty: not offered.
        for_chat: Vec<String>,
    },
    Questions(Vec<Question>),
    /// It has a plan and wants to begin. Claude Code's plan mode only.
    Plan {
        /// Markdown. Empty when the tool did not send it.
        plan: String,
        /// What else it sent along, as in [`AskKind::Permission`]: a yes covers it.
        detail: Vec<(String, String)>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Question {
    /// A word or two over it ("Database"), empty for none.
    pub header: String,
    pub text: String,
    /// Each option: its label, and a line about it.
    pub options: Vec<(String, String)>,
    /// Several options may be picked.
    pub many: bool,
    /// The person may answer in words of their own.
    pub free: bool,
    /// The answer is a secret: drawn as dots, and kept nowhere.
    pub secret: bool,
}

/// The person's answer to an [`Ask`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Allow,
    /// Yes, and the same for the rest of this chat. Never saved in the tool's settings.
    AllowForChat,
    /// For [`AskKind::Plan`]: yes, and work in this mode from here on ([`Mode::Ask`], [`Mode::AcceptEdits`] or
    /// [`Mode::Auto`]). A bare [`Reply::Allow`] leaves the mode to the tool.
    AllowAs(Mode),
    Deny,
    /// No, with the person's words about it: what to do instead, what to change in the plan. Claude Code only: Codex
    /// takes no words with a no, so it is no answer there.
    DenyWith(String),
    /// For [`AskKind::Questions`]: an answer per question, in their order (several labels joined with ", ").
    Answers(Vec<String>),
}

impl Reply {
    /// The picks of each question, in their order.
    pub fn picks(all: &[Vec<String>]) -> Reply {
        Reply::Answers(all.iter().map(|p| p.join(", ")).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_keeps_its_name_also_one_we_do_not_know() {
        for n in [
            "default",
            "acceptEdits",
            "plan",
            "auto",
            "dontAsk",
            "bypassPermissions",
        ] {
            let m = Mode::from_name(n);
            assert!(!matches!(m, Mode::Other(_)), "{n}");
            assert_eq!(m.name(), n);
        }
        assert_eq!(Mode::from_name("new"), Mode::Other("new".into()));
        assert_eq!(Mode::from_name("new").name(), "new");
    }
}
