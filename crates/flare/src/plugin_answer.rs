//! A plugin answers a tab's question or sends a message to a waiting Claude tab (`tabs.answer`, `tabs.send`, session
//! bridge phase 3). Only a plugin that holds `input`, `tabs` and `sessions` may (`Grant::may_answer`); the agent never
//! may (rule S3).
//!
//! Flare holds every gate itself: a caller far away (a ChatGPT dot through a tunnel) asks no person before a write, so
//! nothing here trusts that someone confirmed it.
//! - The params are checked on the call's thread ([`AnswerReq::from_params`], [`send_refusal`]).
//! - The tab, the question's id, the live screen and the key are checked on the UI thread just before the key is
//!   pressed (`appctl::answer_glue`, with `flare_agent::live_prompt`).
//! - Every answer and send, done or refused there, is a line in `<profile>\plugins-logs\<id>.actions.log`
//!   ([`log_line`]), moved aside past [`LOG_MAX`].

use std::io::Write;
use std::path::{Path, PathBuf};

use flare_agent::live_prompt::{ChoicePick, PermissionAnswer};
use flare_ctl::proto::{CtlError, code};
use flare_ctl::text::clean_text;
use serde_json::{Value, json};

/// The longest message `tabs.send` types (characters).
pub const SEND_MAX: usize = 2000;
/// The longest text of a log line's `what` (characters): enough to know what was sent, never a whole paste.
pub const LOG_WHAT_MAX: usize = 300;
/// A log is moved to `.1` (the one before is dropped) past this many bytes.
pub const LOG_MAX: u64 = 256 * 1024;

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
}

impl AnswerReq {
    /// The answer of a `tabs.answer` call's params (`kind`, and `answer` and `tool`, or `index` or `label`).
    pub fn from_params(params: &Value) -> Result<AnswerReq, CtlError> {
        let bad = |m: &str| CtlError::new(code::BAD_PARAMS, m.to_string());
        let s = |k: &str| params.get(k).and_then(Value::as_str);
        match s("kind") {
            Some("permission") => {
                if params.get("index").is_some() || params.get("label").is_some() {
                    return Err(bad(
                        "a permission prompt takes answer, never index or label",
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
                if params.get("answer").is_some() {
                    return Err(bad("a choice takes index or label, never answer"));
                }
                match (params.get("index"), s("label")) {
                    (Some(i), None) => i
                        .as_u64()
                        .filter(|i| (1..=9).contains(i))
                        .map(|i| AnswerReq::Choice(ChoicePick::Index(i as u8)))
                        .ok_or_else(|| bad("index is an option's number, 1 to 9")),
                    (None, Some(l)) => {
                        let l = clean_text(l, crate::pending_question::LABEL_MAX);
                        if l.is_empty() {
                            return Err(bad("label is an option's words"));
                        }
                        Ok(AnswerReq::Choice(ChoicePick::Label(l)))
                    }
                    _ => Err(bad("a choice takes exactly one of index and label")),
                }
            }
            _ => Err(bad("kind must be permission or choice")),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            AnswerReq::Permission { .. } => "permission",
            AnswerReq::Choice(_) => "choice",
        }
    }

    /// What was asked, for the log.
    pub fn describe(&self) -> String {
        match self {
            AnswerReq::Permission { answer, tool } => format!("{} ({tool})", answer.name()),
            AnswerReq::Choice(ChoicePick::Index(i)) => format!("option {i}"),
            AnswerReq::Choice(ChoicePick::Label(l)) => format!("option \"{l}\""),
        }
    }
}

/// Why `tabs.send` refuses `text`, or None when it may be typed: 1 to [`SEND_MAX`] characters on one line, no control
/// character at all (the Enter is Flare's own, after it), and no start that Claude Code reads as a command instead of
/// a message: `/` (a slash command, `/permissions` among them), `!` (bash mode runs a shell command) or `#` (memory).
pub fn send_refusal(text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return Some("text is required".into());
    }
    if text.chars().count() > SEND_MAX {
        return Some(format!("text is at most {SEND_MAX} characters"));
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
    if text.trim_start().starts_with(['/', '!', '#']) {
        return Some(
            "a message may not start with /, ! or #: Claude Code reads those as a command, a shell line or a memory"
                .into(),
        );
    }
    None
}

/// The plugin's actions log: `<logs>\<id>.actions.log`.
pub fn log_file(logs: &Path, plugin: &str) -> PathBuf {
    logs.join(format!("{plugin}.actions.log"))
}

/// One line of the actions log: `{at, plugin, tab, title, action, what, done, why?}`. `what` and `title` are cleaned
/// and cut; the plugin's token and nothing else secret is ever in it.
#[allow(clippy::too_many_arguments)]
pub fn log_line(
    at_ms: u64,
    plugin: &str,
    tab: &str,
    title: &str,
    action: &str,
    what: &str,
    result: &Result<Value, CtlError>,
) -> String {
    let mut v = json!({
        "at": at_ms,
        "plugin": plugin,
        "tab": tab,
        "title": clean_text(title, 120),
        "action": action,
        "what": clean_text(what, LOG_WHAT_MAX),
        "done": result.is_ok(),
    });
    if let Err(e) = result {
        v["why"] = json!(clean_text(&format!("{}: {}", e.code, e.message), 300));
    }
    v.to_string()
}

/// Appends `line` to `file`, moving the file to `.1` first when it has passed `max` bytes. Errors are logged, never
/// raised: the answer itself already happened or was refused.
pub fn append(file: &Path, line: &str, max: u64) {
    let write = || -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?; // sync-ok: one small append per answer
        }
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
    };
    if let Err(e) = write() {
        log::warn!("the plugin actions log could not be written: {e}");
    }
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
        ] {
            assert!(send_refusal(bad).is_some(), "{bad:?}");
        }
        assert!(send_refusal(&"x".repeat(SEND_MAX)).is_none());
        assert!(send_refusal(&"x".repeat(SEND_MAX + 1)).is_some());
    }

    /// Rule 1449: the log is one line per action, cleaned and cut, and moved aside past its size.
    #[test]
    fn the_log_is_written_cut_and_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let file = log_file(dir.path(), "bridge");
        let long = "y".repeat(5000);
        let line = log_line(
            1,
            "bridge",
            "t1",
            "Flare\n(main)",
            "send",
            &long,
            &Ok(json!({})),
        );
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["done"], true);
        assert_eq!(v["title"], "Flare (main)");
        assert!(v["what"].as_str().unwrap().chars().count() <= LOG_WHAT_MAX + 3);
        append(&file, &line, 1000);
        append(&file, &line, 1000);
        let refused = log_line(
            2,
            "bridge",
            "t1",
            "Flare",
            "answer",
            "allow_once (Bash)",
            &Err(CtlError::new(code::BAD_PARAMS, "wrong prompt")),
        );
        append(&file, &refused, 100);
        assert!(file.with_extension("log.1").exists());
        let now = std::fs::read_to_string(&file).unwrap();
        assert_eq!(now.lines().count(), 1);
        assert!(now.contains("\"done\":false") && now.contains("wrong prompt"));
    }
}
