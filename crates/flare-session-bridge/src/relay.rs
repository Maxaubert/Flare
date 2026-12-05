//! The helper's side: one bridge tool call in, the Flare methods it needs out. Only the five tools are served; no
//! raw method, no other tab action, no store. Every argument is checked here before Flare checks it again
//! (`tabs.answer`, `tabs.send` hold the hard gates and the log).

use flare_ctl::text::{clean_text, invisible};
use serde_json::{Map, Value, json};

/// How many of a session's last entries `read_session` gives by default, and at most.
pub const READ_DEFAULT: u64 = 20;
pub const READ_MAX: u64 = 50;
/// The longest text of one entry `read_session` gives (characters).
pub const ENTRY_MAX: usize = 1000;
/// The longest message (characters), as Flare's `tabs.send`.
pub const SEND_MAX: usize = 2000;

/// Flare's channel, as the helper speaks it (or a fake in tests). `Err` is the text the model reads.
pub trait Flare {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String>;
}

fn only(args: &Value, allowed: &[&str]) -> Result<(), String> {
    match args {
        Value::Object(o) => match o.keys().find(|k| !allowed.contains(&k.as_str())) {
            Some(k) => Err(format!("{k} is not an argument of this tool")),
            None => Ok(()),
        },
        _ => Err("the arguments must be an object".into()),
    }
}

fn string<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    match args.get(key).and_then(Value::as_str) {
        Some(s) if !s.trim().is_empty() && s.len() <= 200 => Ok(s),
        _ => Err(format!("{key} is required")),
    }
}

/// Why `text` may not be sent, or None. The same rules as Flare's `tabs.send`.
pub fn send_refusal(text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return Some("text is required".into());
    }
    if text.chars().count() > SEND_MAX {
        return Some(format!("a message is at most {SEND_MAX} characters"));
    }
    if text
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Some(
            "a message is one line with no control character; Flare presses its Enter".into(),
        );
    }
    if text.chars().any(invisible) {
        return Some(
            "a message may hold no invisible character (zero-width, direction marks, tags, variation selectors such \
             as an emoji's)"
                .into(),
        );
    }
    if text.trim_start().starts_with(['/', '!', '#']) {
        return Some("a message may not start with /, ! or #".into());
    }
    None
}

/// The sessions as the model reads them: each tab with an agent, and its pending question. A question's `detail` (the
/// hooks' short preview, which may be cut or belong to another prompt) is left out: the model decides on `screen`,
/// the prompt's own rows that the digest covers.
fn sessions(list: &Value) -> Value {
    let tabs = list["tabs"].as_array().cloned().unwrap_or_default();
    let out: Vec<Value> = tabs
        .iter()
        .filter(|t| t["agent"].is_string())
        .map(|t| {
            let mut m = Map::new();
            for key in ["title", "folder", "agent", "state", "session", "question"] {
                if !t[key].is_null() {
                    m.insert(key.into(), t[key].clone());
                }
            }
            if let Some(Value::Object(q)) = m.get_mut("question") {
                q.remove("detail");
                q.remove("detail_cut");
            }
            m.insert("tab".into(), t["id"].clone());
            Value::Object(m)
        })
        .collect();
    json!({"sessions": out})
}

/// One bridge tool call.
pub fn handle(tool: &str, args: &Value, flare: &mut dyn Flare) -> Result<Value, String> {
    match tool {
        "list_sessions" => {
            only(args, &[])?;
            Ok(sessions(&flare.call("tabs.list", json!({}))?))
        }
        "read_session" => {
            only(args, &["tab", "entries"])?;
            let tab = string(args, "tab")?;
            let n = match args.get("entries") {
                None | Some(Value::Null) => READ_DEFAULT,
                Some(v) => v
                    .as_u64()
                    .filter(|n| (1..=READ_MAX).contains(n))
                    .ok_or_else(|| format!("entries is 1 to {READ_MAX}"))?,
            };
            let v = flare.call("session.read", json!({"tab": tab}))?;
            let all = v["entries"].as_array().cloned().unwrap_or_default();
            let skip = all.len().saturating_sub(n as usize);
            let entries: Vec<Value> = all[skip..]
                .iter()
                .map(|e| {
                    let mut m = json!({
                        "role": e["role"],
                        "text": clean_text(e["text"].as_str().unwrap_or(""), ENTRY_MAX),
                    });
                    if let Some(t) = e["tool"].as_str() {
                        m["tool"] = json!(clean_text(t, 100));
                    }
                    m
                })
                .collect();
            Ok(json!({"tab": tab, "session": v["session"], "entries": entries}))
        }
        "send_message" => {
            only(args, &["tab", "text"])?;
            let tab = string(args, "tab")?;
            let text = args
                .get("text")
                .and_then(Value::as_str)
                .ok_or("text is required")?;
            if let Some(why) = send_refusal(text) {
                return Err(why);
            }
            flare.call("tabs.send", json!({"tab": tab, "text": text}))
        }
        "answer_question" => {
            only(
                args,
                &[
                    "tab",
                    "question_id",
                    "digest",
                    "option_index",
                    "option_label",
                ],
            )?;
            let mut p = json!({
                "tab": string(args, "tab")?,
                "id": string(args, "question_id")?,
                "digest": string(args, "digest")?,
                "kind": "choice",
            });
            match (args.get("option_index"), args.get("option_label")) {
                (Some(i), None) => {
                    let i = i
                        .as_u64()
                        .filter(|i| (1..=9).contains(i))
                        .ok_or("option_index is 1 to 9")?;
                    p["index"] = json!(i);
                }
                (None, Some(_)) => p["label"] = json!(string(args, "option_label")?),
                _ => return Err("give exactly one of option_index and option_label".into()),
            }
            flare.call("tabs.answer", p)
        }
        "answer_permission" => {
            only(args, &["tab", "question_id", "digest", "tool", "decision"])?;
            let decision = string(args, "decision")?;
            if !matches!(decision, "allow_once" | "deny") {
                return Err(
                    "decision is allow_once or deny; a standing allow is never given".into(),
                );
            }
            flare.call(
                "tabs.answer",
                json!({
                    "tab": string(args, "tab")?,
                    "id": string(args, "question_id")?,
                    "digest": string(args, "digest")?,
                    "kind": "permission",
                    "answer": decision,
                    "tool": string(args, "tool")?,
                }),
            )
        }
        _ => Err(format!("{tool} is not a bridge tool")),
    }
}

/// A line for the helper's own log (its stderr, which Flare keeps in `plugins-logs\session-bridge.log`): the tool,
/// the tab and whether it was done. Never the token; the text of a message stays in Flare's actions log.
pub fn log_line(tool: &str, args: &Value, r: &Result<Value, String>) -> String {
    let tab = args["tab"].as_str().unwrap_or("-");
    match r {
        Ok(_) => format!("{tool} tab={} done", clean_text(tab, 64)),
        Err(e) => format!(
            "{tool} tab={} refused: {}",
            clean_text(tab, 64),
            clean_text(e, 200)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        calls: Vec<(String, Value)>,
    }

    impl Flare for Fake {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            self.calls.push((method.to_string(), params));
            Ok(match method {
                "tabs.list" => json!({"tabs": [
                    {"id": "t1", "title": "Flare", "folder": "C:\\f", "agent": "claude", "state": "question", "active": true,
                     "question": {"id": "q1", "digest": "d1", "kind": "permission", "tool": "Bash", "answers": ["allow_once", "deny"],
                                  "detail": "echo hi", "detail_cut": false, "screen": ["Bash command", "echo hi", "Do you want to proceed?", "1. Yes", "2. No"]}},
                    {"id": "t2", "title": "pwsh", "folder": "C:\\", "agent": null, "state": "idle", "active": false}
                ]}),
                "session.read" => {
                    json!({"session": "s", "entries": (0..60).map(|i| json!({"role": "user", "text": format!("{i}\n{}", "x".repeat(3000))})).collect::<Vec<_>>()})
                }
                _ => json!({"ok": true}),
            })
        }
    }

    /// Rule 1450: only agent tabs are listed, with their question; a read is capped.
    #[test]
    fn sessions_and_reads_are_shaped_and_capped() {
        let mut f = Fake::default();
        let v = handle("list_sessions", &json!({}), &mut f).unwrap();
        let s = v["sessions"].as_array().unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!(s[0]["tab"], "t1");
        assert_eq!(s[0]["question"]["digest"], "d1");
        assert_eq!(s[0]["question"]["screen"][1], "echo hi");
        assert!(
            s[0]["question"].get("detail").is_none(),
            "decide on the screen"
        );
        assert!(s[0]["question"].get("detail_cut").is_none());
        assert!(s[0].get("active").is_none());
        let v = handle("read_session", &json!({"tab": "t1"}), &mut f).unwrap();
        let e = v["entries"].as_array().unwrap();
        assert_eq!(e.len(), READ_DEFAULT as usize);
        assert!(e[0]["text"].as_str().unwrap().starts_with("40 x"));
        assert!(
            e.iter()
                .all(|e| e["text"].as_str().unwrap().chars().count() <= ENTRY_MAX + 3)
        );
        assert!(handle("read_session", &json!({"tab": "t1", "entries": 51}), &mut f).is_err());
    }

    /// Rule 1451: a permission prompt is answered allow_once or deny only, mapped to Flare's `tabs.answer`; anything
    /// else reaches Flare not at all.
    #[test]
    fn a_permission_answer_never_asks_flare_for_a_standing_allow() {
        let mut f = Fake::default();
        let ok = json!({"tab": "t1", "question_id": "q1", "digest": "d1", "tool": "Bash", "decision": "allow_once"});
        handle("answer_permission", &ok, &mut f).unwrap();
        assert_eq!(
            f.calls.last().unwrap(),
            &(
                "tabs.answer".to_string(),
                json!({"tab": "t1", "id": "q1", "digest": "d1", "kind": "permission", "answer": "allow_once", "tool": "Bash"})
            )
        );
        let before = f.calls.len();
        for decision in ["always_allow", "allow", "2", "yes", "allow_always"] {
            let mut bad = ok.clone();
            bad["decision"] = json!(decision);
            assert!(
                handle("answer_permission", &bad, &mut f).is_err(),
                "{decision}"
            );
        }
        let mut extra = ok.clone();
        extra["key"] = json!("2");
        assert!(handle("answer_permission", &extra, &mut f).is_err());
        assert!(handle("tabs.input", &json!({"tab": "t1", "text": "x"}), &mut f).is_err());
        assert_eq!(f.calls.len(), before, "nothing reached Flare");
    }

    /// Rule 1451: a choice takes one of index and label; a message is one plain line.
    #[test]
    fn choices_and_messages_are_checked_before_flare() {
        let mut f = Fake::default();
        let base = json!({"tab": "t1", "question_id": "q1", "digest": "d1"});
        let mut by_index = base.clone();
        by_index["option_index"] = json!(2);
        handle("answer_question", &by_index, &mut f).unwrap();
        assert_eq!(f.calls.last().unwrap().1["index"], 2);
        let mut both = by_index.clone();
        both["option_label"] = json!("Red");
        assert!(handle("answer_question", &both, &mut f).is_err());
        assert!(handle("answer_question", &base, &mut f).is_err());
        let before = f.calls.len();
        for bad in [
            "",
            "two\nlines",
            "/permissions",
            "!ls",
            "# note",
            "esc\u{1b}[2J",
            "zero\u{200B}width",
            "\u{202E}reversed",
            "tag\u{E0041}",
            "\u{FEFF}/permissions",
        ] {
            assert!(
                handle("send_message", &json!({"tab": "t1", "text": bad}), &mut f).is_err(),
                "{bad:?}"
            );
        }
        assert!(
            handle(
                "send_message",
                &json!({"tab": "t1", "text": "x".repeat(SEND_MAX + 1)}),
                &mut f
            )
            .is_err()
        );
        assert_eq!(f.calls.len(), before);
        handle(
            "send_message",
            &json!({"tab": "t1", "text": "Run the tests."}),
            &mut f,
        )
        .unwrap();
        assert_eq!(f.calls.last().unwrap().0, "tabs.send");
    }
}
