//! A plugin answers a tab's question or sends a message to a waiting Claude tab (`tabs.answer`, `tabs.send`, session
//! bridge phase 3). Only a plugin that holds `input`, `tabs` and `sessions` may (`Grant::may_answer`); the agent never
//! may (rule S3).
//!
//! Flare holds every gate itself: a caller far away (a ChatGPT dot through a tunnel) asks no person before a write, so
//! nothing here trusts that someone confirmed it.
//! - The params are checked on the call's thread ([`AnswerReq::from_params`], [`send_refusal`]).
//! - The tab, the question's id, the live screen and the key are checked on the UI thread just before the key is
//!   pressed (`appctl::answer_glue`, with `flare_agent::live_prompt`).
//! - Every answer and send that is carried out is a line in `<profile>\plugins-logs\<id>.actions.log`, written BEFORE
//!   the key or the paste (no line, no key), with what was pressed and the prompt's rows. Every refusal, on the call's
//!   thread or the window's, is a line in `<id>.refused.log`. The two roll apart ([`LOG_MAX`], [`REFUSED_MAX`]), so a
//!   flood of refused calls never pushes a real action out of its log.

use std::io::Write;
use std::path::{Path, PathBuf};

use flare_agent::form_widget::{FormPlan, ReviewAction};
use flare_agent::live_prompt::{ChoicePick, PermissionAnswer};
use flare_ctl::proto::{CtlError, code};
use flare_ctl::text::{clean_text, invisible};
use serde_json::{Value, json};

/// The longest message `tabs.send` types (characters).
pub const SEND_MAX: usize = 2000;
/// The longest text of a log line's `what` (characters): a whole message fits.
pub const LOG_WHAT_MAX: usize = SEND_MAX + 200;
/// The actions log is moved to `.1` (the one before is dropped) past this many bytes.
pub const LOG_MAX: u64 = 4 * 1024 * 1024;
/// The refused log is moved to `.1` past this many bytes.
pub const REFUSED_MAX: u64 = 256 * 1024;
/// How long after a key was typed into a tab (by the person or a plugin) an answer is refused: the screen may not
/// show the result yet, so a second digit could land in the next prompt.
pub const ANSWER_QUIET_MS: u64 = 1000;
/// How many answered prompts the window remembers, so the same prompt is never answered twice.
pub const ANSWERED_KEPT: usize = 256;

/// How long the call's thread waits between two looks at a form answer's screen (ms): one key, then a look.
pub const FORM_STEP_MS: u64 = 120;
/// How many looks a key's result may take to show before the answer stops (about 1.5 s with [`FORM_STEP_MS`]).
pub const FORM_WAITS: u32 = 12;
/// How long a whole form answer may run (ms); past it the answer stops and the tab is free again.
pub const FORM_RUN_MS: u64 = 12_000;
/// The same three for a tab on a linked machine (rule 2111), where each key's result shows only after a trip there and
/// back. The run stays under the session bridge's 20 s for one call.
pub const REMOTE_QUIET_MS: u64 = 2000;
pub const REMOTE_FORM_WAITS: u32 = 30;
pub const REMOTE_FORM_RUN_MS: u64 = 17_000;
/// How many looks in a row must show that the page is another one, or a wrong one, before that counts (about half a
/// second): the screen of a linked machine comes in pieces, so one look can find a page half drawn. No key is pressed
/// meanwhile.
pub const REMOTE_STEADY_LOOKS: u32 = 4;
/// How long a key may wait for its link before it is dropped.
pub const REMOTE_KEY_MS: u64 = 2000;

/// A form answer being typed into a tab (several ticks, a typed answer, the review): its plan, made from one reading of
/// the screen and logged before its first key, and how far it got. While one runs, the tab takes no other answer,
/// message or input from a plugin (`busy`).
pub struct FormRun {
    /// The run's number, the call's thread names it at each step.
    pub run: u64,
    pub plugin: String,
    pub generation: u64,
    /// What was asked, for the log.
    pub what: String,
    pub digest: String,
    pub plan: FormPlan,
    /// The step whose result is looked for next (its key was pressed).
    pub next: usize,
    /// Looks at the current step so far.
    pub waits: u32,
    /// When this run's last key was written: typing after it is someone else's, and stops the run.
    pub last_key: std::time::Instant,
    pub deadline: std::time::Instant,
    /// A tab on a linked machine (rule 2111): what its keys need and what became of the last one.
    pub far: Option<FarKeys>,
}

/// What became of a key sent to a linked machine: None until its host answered.
pub type KeyFate =
    std::sync::Arc<std::sync::Mutex<Option<Result<(), flare_term::remote_pty::KeyFail>>>>;

/// The keys of an answer in a tab on a linked machine (rule 2111).
pub struct FarKeys {
    /// The question's id and kind as its host reported them: the host types a key only while it still shows.
    pub id: String,
    pub kind: String,
    pub fate: KeyFate,
    /// Looks in a row that showed another page or a wrong one ([`REMOTE_STEADY_LOOKS`]).
    pub steady: u32,
    /// An answer of one digit: the reply once the host typed it. Its plan has no steps.
    pub digit: Option<serde_json::Value>,
}

/// Whether `s` is Claude Code's stand-in for a long paste in its prompt box: `[Pasted text #<n> ...]`, alone.
fn paste_stand_in(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("[Pasted text #") else {
        return false;
    };
    let Some(body) = rest.strip_suffix(']') else {
        return false;
    };
    body.starts_with(|c: char| c.is_ascii_digit()) && !body.contains(['[', ']'])
}

/// What a plugin asks `tabs.answer` to give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnswerReq {
    /// A permission prompt: allow once or deny, about this tool (as `tabs.list` named it).
    Permission {
        answer: PermissionAnswer,
        tool: String,
    },
    /// An AskUserQuestion: one of its reported options.
    Choice(ChoicePick),
    /// A question that takes several answers: the reported options to tick (words), then on to the next page.
    Several(Vec<String>),
    /// A typed answer in the "Type something" row of a question that takes one answer.
    Typed(String),
    /// The review of a form's answers: its own Submit or Cancel, for the form `tabs.list` named (its `form` key).
    Review { action: ReviewAction, form: String },
}

/// The most options one answer with several ticks names.
pub const SEVERAL_MAX: usize = crate::pending_question::OPTIONS_MAX;

impl AnswerReq {
    /// The answer of a `tabs.answer` call's params (`kind`, and `answer` and `tool`, or `index` or `label`).
    pub fn from_params(params: &Value) -> Result<AnswerReq, CtlError> {
        let bad = |m: &str| CtlError::new(code::BAD_PARAMS, m.to_string());
        let s = |k: &str| params.get(k).and_then(Value::as_str);
        match s("kind") {
            Some("permission") => {
                if ["index", "label", "labels", "text", "action", "form"]
                    .iter()
                    .any(|k| params.get(*k).is_some())
                {
                    return Err(bad(
                        "a permission prompt takes answer, never index, label, labels, text, action or form",
                    ));
                }
                let answer = s("answer")
                    .and_then(PermissionAnswer::parse)
                    .ok_or_else(|| {
                        bad("answer must be allow_once or deny: a standing allow is never given")
                    })?;
                let tool = s("tool")
                    .map(|t| clean_text(t, crate::pending_question::TOOL_MAX))
                    .filter(|t| !t.is_empty())
                    .ok_or_else(|| bad("tool is required: the tool tabs.list named"))?;
                Ok(AnswerReq::Permission { answer, tool })
            }
            Some("choice") => {
                if ["answer", "action", "form"]
                    .iter()
                    .any(|k| params.get(*k).is_some())
                {
                    return Err(bad(
                        "a choice takes index, label, labels or text, never answer, action or form",
                    ));
                }
                let given = ["index", "label", "labels", "text"]
                    .iter()
                    .filter(|k| params.get(**k).is_some())
                    .count();
                if given != 1 {
                    return Err(bad(
                        "a choice takes exactly one of index, label, labels and text",
                    ));
                }
                if let Some(i) = params.get("index") {
                    return i
                        .as_u64()
                        .filter(|i| (1..=9).contains(i))
                        .map(|i| AnswerReq::Choice(ChoicePick::Index(i as u8)))
                        .ok_or_else(|| bad("index is an option's number, 1 to 9"));
                }
                if let Some(l) = s("label") {
                    let l = clean_text(l, crate::pending_question::LABEL_MAX);
                    if l.is_empty() {
                        return Err(bad("label is an option's words"));
                    }
                    return Ok(AnswerReq::Choice(ChoicePick::Label(l)));
                }
                if let Some(v) = params.get("labels") {
                    let list = v
                        .as_array()
                        .filter(|a| (1..=SEVERAL_MAX).contains(&a.len()))
                        .ok_or_else(|| {
                            bad(&format!(
                                "labels is a list of 1 to {SEVERAL_MAX} options' words"
                            ))
                        })?;
                    let mut out = Vec::new();
                    for l in list {
                        let l = l
                            .as_str()
                            .map(|l| clean_text(l, crate::pending_question::LABEL_MAX))
                            .filter(|l| !l.is_empty())
                            .ok_or_else(|| bad("each of labels is an option's words"))?;
                        out.push(l);
                    }
                    return Ok(AnswerReq::Several(out));
                }
                let text = s("text").ok_or_else(|| bad("text is a typed answer: one line"))?;
                if let Some(why) = answer_text_refusal(text) {
                    return Err(bad(&why));
                }
                Ok(AnswerReq::Typed(text.to_string()))
            }
            Some("review") => {
                if ["answer", "tool", "index", "label", "labels", "text"]
                    .iter()
                    .any(|k| params.get(*k).is_some())
                {
                    return Err(bad("a review takes action and form only"));
                }
                let action = s("action")
                    .and_then(ReviewAction::parse)
                    .ok_or_else(|| bad("action must be submit or cancel"))?;
                let form = s("form")
                    .filter(|f| !f.is_empty() && f.len() <= 40 && f.is_ascii())
                    .ok_or_else(|| bad("form is required: the form key tabs.list gave"))?;
                Ok(AnswerReq::Review {
                    action,
                    form: form.to_string(),
                })
            }
            _ => Err(bad("kind must be permission, choice or review")),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            AnswerReq::Permission { .. } => "permission",
            AnswerReq::Choice(_) | AnswerReq::Several(_) | AnswerReq::Typed(_) => "choice",
            AnswerReq::Review { .. } => "review",
        }
    }

    /// What was asked, for the log.
    pub fn describe(&self) -> String {
        match self {
            AnswerReq::Permission { answer, tool } => format!("{} ({tool})", answer.name()),
            AnswerReq::Choice(ChoicePick::Index(i)) => format!("option {i}"),
            AnswerReq::Choice(ChoicePick::Label(l)) => format!("option \"{l}\""),
            AnswerReq::Several(l) => {
                format!("options {}", serde_json::to_string(l).unwrap_or_default())
            }
            AnswerReq::Typed(t) => format!("typed \"{t}\""),
            AnswerReq::Review { action, form } => format!("{} ({form})", action.name()),
        }
    }
}

/// Why `tabs.send` refuses `text`, or None when it may be typed: 1 to [`SEND_MAX`] characters on one line, no control
/// character at all (the Enter is Flare's own, after it), and no start that Claude Code reads as a command instead of
/// a message: `/` (a slash command, `/permissions` among them), `!` (bash mode runs a shell command) or `#` (memory).
pub fn send_refusal(text: &str) -> Option<String> {
    line_refusal(text, SEND_MAX)
}

/// Whether `text` could work as a key of a question or permission prompt (a number, one letter, only signs). While Claude
/// works such a prompt can come up between the look at the screen and the paste, so these are not sent then (rule 1802).
pub fn could_be_a_key(text: &str) -> bool {
    let t = text.trim();
    t.chars().count() < 2 || !t.chars().any(char::is_alphabetic)
}

/// Why a typed answer (the "Type something" row of a form's question) may not be typed, or None: the rules of a
/// message ([`send_refusal`]), at most [`flare_agent::form_widget::TEXT_MAX`] characters.
pub fn answer_text_refusal(text: &str) -> Option<String> {
    line_refusal(text, flare_agent::form_widget::TEXT_MAX)
}

fn line_refusal(text: &str, max: usize) -> Option<String> {
    if text.trim().is_empty() {
        return Some("text is required".into());
    }
    if text.chars().count() > max {
        return Some(format!("text is at most {max} characters"));
    }
    if let Some(c) = text.chars().find(|&c| {
        let n = c as u32;
        n < 0x20 || (0x7F..=0x9F).contains(&n) || matches!(c, '\u{2028}' | '\u{2029}')
    }) {
        return Some(format!(
            "text holds the control character U+{:04X}: a message is one line, and Flare presses its Enter",
            c as u32
        ));
    }
    if let Some(c) = text.chars().find(|&c| invisible(c)) {
        return Some(format!(
            "text holds the invisible character U+{:04X} (zero-width, direction marks, tags, variation selectors such \
             as an emoji's): Flare types only what can be seen",
            c as u32
        ));
    }
    if text.trim_start().starts_with(['/', '!', '#']) {
        return Some(
            "a message may not start with /, ! or #: Claude Code reads those as a command, a shell line or a memory"
                .into(),
        );
    }
    None
}

/// Whether Claude's prompt box, as `prompt_text` reads it, holds the message `sent`: the same characters once white
/// space is left out (the box wraps a long line over rows), or Claude Code's stand-in for a long paste.
pub fn box_holds(boxed: &str, sent: &str) -> bool {
    let squash = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let b = squash(boxed);
    !b.is_empty() && (b == squash(sent) || paste_stand_in(boxed.trim()))
}

/// The plugin's actions log: `<logs>\<id>.actions.log`, the answers and sends carried out.
pub fn log_file(logs: &Path, plugin: &str) -> PathBuf {
    logs.join(format!("{plugin}.actions.log"))
}

/// The plugin's refused log: `<logs>\<id>.refused.log`.
pub fn refused_file(logs: &Path, plugin: &str) -> PathBuf {
    logs.join(format!("{plugin}.refused.log"))
}

/// One line of a log: `{at, plugin, tab, title, action, what, done, why?}` and the fields of `extra` (for an answer:
/// `key`, `label`, `digest`, `detail`, `screen`). Text is cleaned and cut; the plugin's token and nothing else secret
/// is ever in it.
#[allow(clippy::too_many_arguments)]
pub fn log_line(
    at_ms: u64,
    plugin: &str,
    tab: &str,
    title: &str,
    action: &str,
    what: &str,
    extra: &Value,
    result: &Result<Value, CtlError>,
) -> String {
    let mut v = json!({
        "at": at_ms,
        "plugin": plugin,
        "tab": clean_text(tab, 64),
        "title": clean_text(title, 120),
        "action": action,
        "what": clean_text(what, LOG_WHAT_MAX),
        "done": result.is_ok(),
    });
    if let Err(e) = result {
        v["why"] = json!(clean_text(&format!("{}: {}", e.code, e.message), 300));
    }
    if let Value::Object(more) = extra {
        for (k, x) in more {
            v[k] = match x {
                Value::String(s) => json!(clean_text(s, LOG_WHAT_MAX)),
                Value::Array(a) => Value::Array(
                    a.iter()
                        .map(|r| json!(clean_text(r.as_str().unwrap_or(""), 400)))
                        .collect(),
                ),
                other => other.clone(),
            };
        }
    }
    v.to_string()
}

/// Appends `line` to `file`, moving the file to `.1` first when it has passed `max` bytes.
pub fn append(file: &Path, line: &str, max: u64) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?; // sync-ok: one small append per answer
    }
    // sync-ok: as above
    if std::fs::metadata(file).is_ok_and(|m| m.len() > max) {
        let old = file.with_extension("log.1");
        let _ = std::fs::remove_file(&old); // sync-ok: as above
        std::fs::rename(file, &old)?; // sync-ok: as above
    }
    let mut f = std::fs::OpenOptions::new() // sync-ok: as above
        .create(true)
        .append(true)
        .open(file)?;
    writeln!(f, "{line}")
}

/// Now, in ms since 1970, for the log.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rule 1446: a permission prompt takes only allow_once or deny, and names its tool.
    #[test]
    fn a_permission_answer_is_allow_once_or_deny_only() {
        let ok = AnswerReq::from_params(
            &json!({"kind": "permission", "answer": "allow_once", "tool": "Bash"}),
        )
        .unwrap();
        assert_eq!(
            ok,
            AnswerReq::Permission {
                answer: PermissionAnswer::AllowOnce,
                tool: "Bash".into()
            }
        );
        for bad in [
            json!({"kind": "permission", "answer": "always_allow", "tool": "Bash"}),
            json!({"kind": "permission", "answer": "allow", "tool": "Bash"}),
            json!({"kind": "permission", "answer": "2", "tool": "Bash"}),
            json!({"kind": "permission", "answer": "allow_once"}),
            json!({"kind": "permission", "answer": "deny", "tool": "Bash", "index": 1}),
            json!({"kind": "choice", "index": 0}),
            json!({"kind": "choice", "index": 10}),
            json!({"kind": "choice", "index": 1, "label": "Red"}),
            json!({"kind": "choice", "answer": "allow_once", "index": 1}),
            json!({"kind": "choice"}),
            json!({"kind": "other"}),
        ] {
            assert!(AnswerReq::from_params(&bad).is_err(), "{bad}");
        }
        assert_eq!(
            AnswerReq::from_params(&json!({"kind": "choice", "label": " Red "})).unwrap(),
            AnswerReq::Choice(ChoicePick::Label("Red".into()))
        );
    }

    /// Rule 1506: a form answer takes several labels, a typed text with a message's rules (at most 500 characters), or
    /// the review's submit or cancel with its form key; never two of them, never with a permission's fields.
    #[test]
    fn form_answers_are_checked_on_the_calls_thread() {
        assert_eq!(
            AnswerReq::from_params(&json!({"kind": "choice", "labels": ["A", " B "]})).unwrap(),
            AnswerReq::Several(vec!["A".into(), "B".into()])
        );
        assert_eq!(
            AnswerReq::from_params(&json!({"kind": "choice", "text": "Dot run one"})).unwrap(),
            AnswerReq::Typed("Dot run one".into())
        );
        assert_eq!(
            AnswerReq::from_params(&json!({"kind": "review", "action": "cancel", "form": "f1"}))
                .unwrap(),
            AnswerReq::Review {
                action: ReviewAction::Cancel,
                form: "f1".into()
            }
        );
        let many: Vec<String> = (0..=SEVERAL_MAX).map(|i| format!("o{i}")).collect();
        for bad in [
            json!({"kind": "choice", "labels": []}),
            json!({"kind": "choice", "labels": many}),
            json!({"kind": "choice", "labels": ["A", ""]}),
            json!({"kind": "choice", "labels": "A"}),
            json!({"kind": "choice", "labels": ["A"], "index": 1}),
            json!({"kind": "choice", "text": "x", "label": "A"}),
            json!({"kind": "choice", "text": "two\nlines"}),
            json!({"kind": "choice", "text": "\u{1b}[200~paste"}),
            json!({"kind": "choice", "text": "/exit"}),
            json!({"kind": "choice", "text": "zero\u{200B}width"}),
            json!({"kind": "choice", "text": "x".repeat(flare_agent::form_widget::TEXT_MAX + 1)}),
            json!({"kind": "choice", "action": "submit", "form": "f1"}),
            json!({"kind": "review", "action": "submit"}),
            json!({"kind": "review", "action": "chat", "form": "f1"}),
            json!({"kind": "review", "action": "submit", "form": "f1", "index": 1}),
            json!({"kind": "permission", "answer": "deny", "tool": "Bash", "labels": ["A"]}),
        ] {
            assert!(AnswerReq::from_params(&bad).is_err(), "{bad}");
        }
        assert!(answer_text_refusal(&"x".repeat(flare_agent::form_widget::TEXT_MAX)).is_none());
    }

    /// Rule 1448: a message is one short line with no control character and no command start.
    #[test]
    fn a_message_is_one_plain_line() {
        assert_eq!(send_refusal("Please run the tests again."), None);
        for bad in [
            "",
            "   ",
            "two\nlines",
            "tab\there",
            "esc\u{1b}[31m",
            "enter\r",
            "/permissions",
            "  /exit",
            "!rm -rf build",
            "# remember this",
            // Invisible characters: zero-width, a direction override, the byte-order mark, a tag, one in front of /.
            "run\u{200B}it",
            "abc\u{202E}def",
            "\u{FEFF}hello",
            "hi\u{E0041}",
            "\u{200B}/permissions",
        ] {
            assert!(send_refusal(bad).is_some(), "{bad:?}");
        }
        assert!(send_refusal(&"x".repeat(SEND_MAX)).is_none());
        assert!(send_refusal(&"x".repeat(SEND_MAX + 1)).is_some());
    }

    /// Rule 1448: the Enter follows only when the box holds the message (wrapped or not) or Claude's paste stand-in.
    #[test]
    fn the_box_holds_the_message_or_its_paste_stand_in() {
        assert!(box_holds("Run the tests", "Run the tests"));
        assert!(box_holds("Run the te sts", "Run the tests"));
        assert!(box_holds("[Pasted text #1 +0 lines]", &"x".repeat(1500)));
        assert!(!box_holds("", "Run the tests"));
        assert!(!box_holds("half a thought", "Run the tests"));
        assert!(!box_holds("Run the tests and push", "Run the tests"));
    }

    /// Rule 1449: a log line holds the whole message and the answer's extra fields, cleaned; the log moves aside past
    /// its size.
    #[test]
    fn the_log_is_written_whole_and_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let file = log_file(dir.path(), "bridge");
        let long = "y".repeat(SEND_MAX);
        let line = log_line(
            1,
            "bridge",
            "t1",
            "Flare\n(main)",
            "send",
            &long,
            &Value::Null,
            &Ok(json!({})),
        );
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["done"], true);
        assert_eq!(v["title"], "Flare (main)");
        assert_eq!(v["what"].as_str().unwrap(), long, "the whole message");
        append(&file, &line, 10_000).unwrap();
        append(&file, &line, 10_000).unwrap();
        let answer = log_line(
            2,
            "bridge",
            "t1",
            "Flare",
            "answer",
            "permission allow_once (Bash)",
            &json!({"key": 1, "label": "Yes", "digest": "d1", "screen": ["Bash command", "rm\u{200B} -rf x"]}),
            &Ok(json!({})),
        );
        let v: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(v["key"], 1);
        assert_eq!(v["screen"][1], "rm -rf x");
        append(&file, &answer, 100).unwrap();
        assert!(file.with_extension("log.1").exists());
        let now = std::fs::read_to_string(&file).unwrap();
        assert_eq!(now.lines().count(), 1);
        assert!(now.contains("\"label\":\"Yes\""));
        assert_ne!(refused_file(dir.path(), "bridge"), file);
    }
}
