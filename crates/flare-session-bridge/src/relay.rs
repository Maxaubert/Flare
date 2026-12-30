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

/// The longest typed answer (characters), as Flare's `tabs.answer`.
pub const TEXT_MAX: usize = 500;
/// The most options one answer ticks, as Flare's `tabs.answer`.
pub const LABELS_MAX: usize = 10;

/// Why `text` may not be sent, or None. The same rules as Flare's `tabs.send`.
pub fn send_refusal(text: &str) -> Option<String> {
    text_refusal(text, SEND_MAX)
}

/// Why `text` may not be typed (a message, or with [`TEXT_MAX`] a typed answer), or None: one line of 1 to `max`
/// characters, no control or invisible character, no start with `/`, `!` or `#`.
pub fn text_refusal(text: &str, max: usize) -> Option<String> {
    if text.trim().is_empty() {
        return Some("text is required".into());
    }
    if text.chars().count() > max {
        return Some(format!("the text is at most {max} characters"));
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
            for key in [
                "title",
                "folder",
                "agent",
                "state",
                "session",
                "question",
                "workflows",
            ] {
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
            let mut out = json!({"tab": tab, "session": v["session"], "entries": entries});
            // A tab on another machine: Flare gives the rows it shows instead of the transcript (rule 2041).
            if v["screen"].is_array() {
                out["screen"] = v["screen"].clone();
            }
            Ok(out)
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
                    "option_labels",
                    "text",
                    "review_action",
                    "form",
                ],
            )?;
            let mut p = json!({
                "tab": string(args, "tab")?,
                "id": string(args, "question_id")?,
                "digest": string(args, "digest")?,
                "kind": "choice",
            });
            let ways = [
                "option_index",
                "option_label",
                "option_labels",
                "text",
                "review_action",
            ];
            let given: Vec<&str> = ways
                .iter()
                .copied()
                .filter(|k| args.get(*k).is_some())
                .collect();
            if given.len() != 1 {
                return Err(
                    "give exactly one of option_index, option_label, option_labels, text and review_action".into(),
                );
            }
            if args.get("form").is_some() && given[0] != "review_action" {
                return Err("form goes only with review_action".into());
            }
            match given[0] {
                "option_index" => {
                    let i = args["option_index"]
                        .as_u64()
                        .filter(|i| (1..=9).contains(i))
                        .ok_or("option_index is 1 to 9")?;
                    p["index"] = json!(i);
                }
                "option_label" => p["label"] = json!(string(args, "option_label")?),
                "option_labels" => {
                    let list = args["option_labels"]
                        .as_array()
                        .filter(|a| (1..=LABELS_MAX).contains(&a.len()))
                        .ok_or_else(|| {
                            format!("option_labels is a list of 1 to {LABELS_MAX} options' words")
                        })?;
                    let mut out = Vec::new();
                    for l in list {
                        match l.as_str() {
                            Some(s) if !s.trim().is_empty() && s.len() <= 200 => out.push(s),
                            _ => {
                                return Err(
                                    "each of option_labels is an option's exact words".into()
                                );
                            }
                        }
                    }
                    p["labels"] = json!(out);
                }
                "text" => {
                    let text = args["text"]
                        .as_str()
                        .ok_or("text is a typed answer: one line")?;
                    if let Some(why) = text_refusal(text, TEXT_MAX) {
                        return Err(why);
                    }
                    p["text"] = json!(text);
                }
                _ => {
                    let action = string(args, "review_action")?;
                    if !matches!(action, "submit" | "cancel") {
                        return Err("review_action is submit or cancel".into());
                    }
                    p["kind"] = json!("review");
                    p["action"] = json!(action);
                    p["form"] = json!(string(args, "form")?);
                }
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
                    {"id": "t3", "title": "Far", "folder": "/srv", "agent": "claude", "state": "working", "active": false,
                     "workflows": [{"name": "sweep", "done": 7, "total": 8, "time": "11m03s"}]},
                    {"id": "t2", "title": "pwsh", "folder": "C:\\", "agent": null, "state": "idle", "active": false}
                ]}),
                "session.read" if self.calls.last().is_some_and(|c| c.1["tab"] == "t3") => {
                    json!({"session": null, "entries": [], "screen": ["● Done."]})
                }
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
        assert_eq!(s.len(), 2);
        // Rule 2042: how far a running workflow is.
        assert!(s[0].get("workflows").is_none());
        assert_eq!(s[1]["workflows"][0]["done"], 7);
        // Rule 2041: a tab on another machine is read off its screen.
        let far = handle("read_session", &json!({"tab": "t3"}), &mut Fake::default()).unwrap();
        assert_eq!(far["screen"], json!(["● Done."]));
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
        assert!(v.get("screen").is_none());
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

    /// Rule 1506: several options, a typed answer and the review's submit or cancel map to Flare's `tabs.answer`;
    /// anything malformed reaches Flare not at all.
    #[test]
    fn form_answers_are_checked_before_flare() {
        let mut f = Fake::default();
        let base = json!({"tab": "t1", "question_id": "q1", "digest": "d1"});
        let with = |k: &str, v: Value| {
            let mut a = base.clone();
            a[k] = v;
            a
        };
        handle(
            "answer_question",
            &with("option_labels", json!(["Single choice", "Free text"])),
            &mut f,
        )
        .unwrap();
        assert_eq!(
            f.calls.last().unwrap().1,
            json!({"tab": "t1", "id": "q1", "digest": "d1", "kind": "choice", "labels": ["Single choice", "Free text"]})
        );
        handle(
            "answer_question",
            &with("text", json!("Dot run one")),
            &mut f,
        )
        .unwrap();
        assert_eq!(f.calls.last().unwrap().1["text"], "Dot run one");
        let mut review = with("review_action", json!("submit"));
        review["form"] = json!("f1");
        handle("answer_question", &review, &mut f).unwrap();
        assert_eq!(
            f.calls.last().unwrap().1,
            json!({"tab": "t1", "id": "q1", "digest": "d1", "kind": "review", "action": "submit", "form": "f1"})
        );
        let before = f.calls.len();
        let mut both = with("option_labels", json!(["A"]));
        both["text"] = json!("x");
        let mut stray_form = with("text", json!("x"));
        stray_form["form"] = json!("f1");
        for bad in [
            with("option_labels", json!([])),
            with("option_labels", json!("A")),
            with("option_labels", json!(["A", ""])),
            with(
                "option_labels",
                json!((0..11).map(|i| format!("o{i}")).collect::<Vec<_>>()),
            ),
            with("text", json!("two\nlines")),
            with("text", json!("/permissions")),
            with("text", json!("esc\u{1b}[200~")),
            with("text", json!("x".repeat(TEXT_MAX + 1))),
            with("text", json!("zero\u{200B}width")),
            with("review_action", json!("submit")),
            with("review_action", json!("chat")),
            both,
            stray_form,
        ] {
            assert!(handle("answer_question", &bad, &mut f).is_err(), "{bad}");
        }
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
