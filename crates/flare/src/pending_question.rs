//! A tab's pending question as a plugin reads it in the wide `tabs.list` (question bridge, phases 1 and 2).
//!
//! Phase 1, the screen: the question widget's text (`choice`), the review of the answers (`review`), the permission
//! prompt's "Do you want to ...?" line (`permission`), or a question state with neither (`unknown`).
//!
//! Phase 2, the hooks: the agent's own `flare-mcp --hook-context --question` reports what it is about to ask
//! (`convo.question`): for a permission prompt the tool and a short preview of its input, for an AskUserQuestion its
//! questions and their options. The report is outside words from a process in the tab, so every field is cleaned and
//! capped here again, whatever the hook did. A report is paired with one appearance of the question only: it must come
//! at most [`HOOK_PAIR_MS`] before the question shows, and it goes when the question goes. Options are given only
//! when they belong to the question on screen (its words match exactly one reported question), since a later answer
//! may press their numbers. With nothing read off the screen (`unknown`), a report gives its kind and tool only: no
//! words, options or preview that the screen has not backed.
//!
//! Who may read it is [`flare_ctl::Grant::may_read_questions`]: a plugin with `tabs` and `sessions`, never the agent.

use flare_ctl::text::clean_text;
use serde_json::{Value, json};

/// The longest question text handed on (characters), as the remote link's.
pub const TEXT_MAX: usize = 500;
/// The longest tool name.
pub const TOOL_MAX: usize = 100;
/// The longest preview of a tool's input.
pub const DETAIL_MAX: usize = 500;
/// The longest option label.
pub const LABEL_MAX: usize = 200;
/// The longest option description.
pub const DESCRIPTION_MAX: usize = 300;
/// The most questions of one AskUserQuestion kept (Claude Code asks one to four).
pub const QUESTIONS_MAX: usize = 4;
/// The most options of one question kept.
pub const OPTIONS_MAX: usize = 10;
/// How long before the question shows its hook report may have come (ms). An older one belonged to something else (a
/// prompt another hook allowed, say), and is dropped. A report and its dialog are well under this apart: the report's
/// hook runs beside the dialog's state hook, and gives up after 2.5 s.
pub const HOOK_PAIR_MS: u64 = 5_000;
/// How long a matched text may be when the words on screen are compared with the hook's (characters).
const MATCH_MAX: usize = 2000;

/// One option of an AskUserQuestion, cleaned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookOption {
    pub label: String,
    pub description: Option<String>,
}

/// One question of an AskUserQuestion, cleaned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookAsk {
    pub text: String,
    /// The question's tab label (AskUserQuestion's `header`), when the hook gave one.
    pub header: Option<String>,
    pub options: Vec<HookOption>,
    pub multi: bool,
}

/// What the agent's hook said it is about to ask, cleaned and capped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HookQuestion {
    /// A permission prompt: the tool and a short preview of its input. The choices on screen are not in the hook's
    /// input, so there are none here.
    Permission {
        tool: String,
        detail: Option<String>,
    },
    /// An AskUserQuestion: its questions, in order.
    Choice { questions: Vec<HookAsk> },
}

fn text_field(v: &Value, key: &str, max: usize) -> Option<String> {
    let s = clean_text(v.get(key)?.as_str()?, max);
    (!s.is_empty()).then_some(s)
}

impl HookQuestion {
    /// The report of a `convo.question` call, or None when it holds nothing usable. Unknown fields are ignored.
    pub fn from_params(params: &Value) -> Option<HookQuestion> {
        match params.get("kind").and_then(Value::as_str)? {
            "permission" => Some(HookQuestion::Permission {
                tool: text_field(params, "tool", TOOL_MAX)?,
                detail: text_field(params, "detail", DETAIL_MAX),
            }),
            "choice" => {
                let questions: Vec<HookAsk> = params
                    .get("questions")?
                    .as_array()?
                    .iter()
                    .take(QUESTIONS_MAX)
                    .filter_map(|q| {
                        let options = q
                            .get("options")
                            .and_then(Value::as_array)
                            .map(|o| {
                                o.iter()
                                    .take(OPTIONS_MAX)
                                    .filter_map(|o| {
                                        Some(HookOption {
                                            label: text_field(o, "label", LABEL_MAX)?,
                                            description: text_field(
                                                o,
                                                "description",
                                                DESCRIPTION_MAX,
                                            ),
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        Some(HookAsk {
                            text: text_field(q, "text", MATCH_MAX)?,
                            header: text_field(q, "header", LABEL_MAX),
                            options,
                            multi: q.get("multi").and_then(Value::as_bool) == Some(true),
                        })
                    })
                    .collect();
                (!questions.is_empty()).then_some(HookQuestion::Choice { questions })
            }
            _ => None,
        }
    }
}

/// What the screen shows of the question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen<'a> {
    /// The question widget's text.
    Choice(&'a str),
    /// The review of the answers after the last question.
    Review,
    /// The permission prompt's "Do you want to ...?" line.
    Permission(&'a str),
    /// The tab is in the question state, and the screen gave neither.
    Unknown,
}

/// The question's id: a short hash of the tab, the time the question state began and `seq`, a count the hub takes anew
/// when a question state begins and when the words on screen change to other words in it. Asked again is a new id; the next of
/// several questions is a new id; the screen read late, the review, a flicker of the screen or a hook report coming
/// later is not.
pub fn question_id(tab: &str, since: u64, seq: u64) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in tab
        .bytes()
        .chain([0u8])
        .chain(since.to_le_bytes())
        .chain(seq.to_le_bytes())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("q{hash:016x}")
}

/// Words compared the way the screen joins them: one line, case ignored.
fn same_words(a: &str, b: &str) -> bool {
    clean_text(a, MATCH_MAX).to_lowercase() == clean_text(b, MATCH_MAX).to_lowercase()
}

fn options_json(ask: &HookAsk) -> Value {
    Value::Array(
        ask.options
            .iter()
            .map(|o| match &o.description {
                Some(d) => json!({"label": o.label, "description": d}),
                None => json!({"label": o.label}),
            })
            .collect(),
    )
}

/// The `question` object of one tab: `{id, kind, text?, tool?, detail?, options?, multi?}`.
pub fn pending_json(
    tab: &str,
    since: u64,
    seq: u64,
    screen: Screen,
    hook: Option<&HookQuestion>,
) -> Value {
    let mut v = json!({"id": question_id(tab, since, seq)});
    let set_choice = |v: &mut Value, ask: &HookAsk| {
        v["tool"] = json!("AskUserQuestion");
        v["options"] = options_json(ask);
        v["multi"] = json!(ask.multi);
    };
    match screen {
        Screen::Choice(t) => {
            v["kind"] = json!("choice");
            v["text"] = json!(clean_text(t, TEXT_MAX));
            if let Some(HookQuestion::Choice { questions }) = hook {
                v["tool"] = json!("AskUserQuestion");
                // Exactly one: two reported questions with the same words cannot be told apart on screen.
                let mut matched = questions
                    .iter()
                    .enumerate()
                    .filter(|(_, q)| same_words(&q.text, t));
                if let (Some((i, ask)), None) = (matched.next(), matched.next()) {
                    set_choice(&mut v, ask);
                    // Which of the form's questions this is (rule 1504): 1-based, of how many.
                    v["index"] = json!(i + 1);
                    v["total"] = json!(questions.len());
                }
            }
        }
        Screen::Review => {
            v["kind"] = json!("review");
            if let Some(HookQuestion::Choice { questions }) = hook {
                v["tool"] = json!("AskUserQuestion");
                // The form's questions, so a review answer can check that the review lists only them (rule 1505).
                v["questions"] = json!(
                    questions
                        .iter()
                        .map(|q| clean_text(&q.text, TEXT_MAX))
                        .collect::<Vec<_>>()
                );
                // Their tab labels: Claude Code 2.1.351 lists the review's answers by these (rule 1683).
                v["headers"] = json!(
                    questions
                        .iter()
                        .filter_map(|q| q.header.as_deref())
                        .collect::<Vec<_>>()
                );
            }
        }
        Screen::Permission(line) => {
            v["kind"] = json!("permission");
            v["text"] = json!(clean_text(line, TEXT_MAX));
            if let Some(HookQuestion::Permission { tool, detail }) = hook {
                v["tool"] = json!(tool);
                if let Some(d) = detail {
                    v["detail"] = json!(d);
                }
            }
        }
        // Nothing on screen backs the report: it may belong to a dialog that never showed (another hook decided it)
        // while another kind of question is up. Its kind and tool only, never words, options or a preview.
        Screen::Unknown => match hook {
            Some(HookQuestion::Permission { tool, .. }) => {
                v["kind"] = json!("permission");
                v["tool"] = json!(tool);
            }
            Some(HookQuestion::Choice { .. }) => {
                v["kind"] = json!("choice");
                v["tool"] = json!("AskUserQuestion");
            }
            None => v["kind"] = json!("unknown"),
        },
    }
    v
}

/// The question a linked machine says one of its tabs waits on (`asks` in `remote.status`, rule 2111), built again from
/// the known fields only, each cleaned and capped here: the host's words are outside words. None when it has no usable
/// id or kind. Its options and lists come whole or not at all, since an answer may press an option's number.
pub fn from_host(v: &Value) -> Option<Value> {
    // A text the host cut ends in "..." past its cap: cleaned again it must stay the same words.
    let text = |v: &Value, key: &str, max: usize| text_field(v, key, max + 3);
    let id = v["id"].as_str().filter(|i| {
        !i.is_empty() && i.len() <= 40 && i.bytes().all(|b| b.is_ascii_alphanumeric())
    })?;
    let kind = v["kind"]
        .as_str()
        .filter(|k| ["choice", "review", "permission", "unknown"].contains(k))?;
    let mut q = json!({"id": id, "kind": kind});
    for (key, max) in [
        ("text", TEXT_MAX),
        ("tool", TOOL_MAX),
        ("detail", DETAIL_MAX),
    ] {
        if let Some(t) = text(v, key, max) {
            q[key] = json!(t);
        }
    }
    if kind == "choice"
        && let Some(multi) = v["multi"].as_bool()
        && let Some(options) = v["options"].as_array().filter(|o| o.len() <= OPTIONS_MAX)
        && let Some(options) = options
            .iter()
            .map(|o| {
                let mut out = json!({"label": text(o, "label", LABEL_MAX)?});
                if let Some(d) = text(o, "description", DESCRIPTION_MAX) {
                    out["description"] = json!(d);
                }
                Some(out)
            })
            .collect::<Option<Vec<_>>>()
    {
        q["options"] = json!(options);
        q["multi"] = json!(multi);
        if let (Some(i), Some(n)) = (v["index"].as_u64(), v["total"].as_u64())
            && 1 <= i
            && i <= n
            && n <= QUESTIONS_MAX as u64
        {
            q["index"] = json!(i);
            q["total"] = json!(n);
        }
    }
    if kind == "review" {
        for (key, max) in [("questions", TEXT_MAX), ("headers", LABEL_MAX)] {
            if let Some(all) = v[key].as_array().filter(|a| a.len() <= QUESTIONS_MAX)
                && let Some(all) = all
                    .iter()
                    .map(|t| {
                        t.as_str()
                            .map(|t| clean_text(t, max + 3))
                            .filter(|t| !t.is_empty())
                    })
                    .collect::<Option<Vec<_>>>()
            {
                q[key] = json!(all);
            }
        }
    }
    Some(q)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rule 2111: what this end reports comes out the same on the other end, cut words too; anything else is dropped,
    /// and options come whole or not at all.
    #[test]
    fn a_hosts_question_is_read_again_from_known_fields_only() {
        let long = format!("{} b", "a".repeat(TEXT_MAX - 1));
        let hook = HookQuestion::from_params(&json!({"kind": "choice", "questions": [
            {"text": long, "header": "Long", "options": [{"label": "Red", "description": "warm"}, {"label": "Blue"}]},
            {"text": "Which size?", "options": [{"label": "S"}, {"label": "L"}], "multi": true},
        ]}));
        for screen in [
            Screen::Choice(&long),
            Screen::Choice("Which size?"),
            Screen::Review,
            Screen::Unknown,
        ] {
            let q = pending_json("t1", 5, 1, screen, hook.as_ref());
            assert_eq!(from_host(&q), Some(q));
        }
        let bash = HookQuestion::from_params(
            &json!({"kind": "permission", "tool": "Bash", "detail": "ls"}),
        );
        let q = pending_json("t1", 5, 1, Screen::Permission("Go on?"), bash.as_ref());
        assert_eq!(from_host(&q), Some(q));

        let dirty = from_host(
            &json!({"id": "q1", "kind": "choice", "text": "a\u{1b}[31m\nb", "digest": "d1",
            "screen": ["x"], "answers": ["allow_once"], "multi": false, "index": 9, "total": 2,
            "options": [{"label": "Red", "extra": 1}]}),
        )
        .unwrap();
        assert_eq!(
            dirty,
            json!({"id": "q1", "kind": "choice", "text": "a [31m b", "options": [{"label": "Red"}], "multi": false})
        );
        let many: Vec<Value> = (0..=OPTIONS_MAX)
            .map(|i| json!({"label": format!("o{i}")}))
            .collect();
        for bad in [
            json!([{"label": "Red"}, {"label": ""}]),
            json!(many),
            json!("Red"),
        ] {
            let q =
                from_host(&json!({"id": "q1", "kind": "choice", "multi": false, "options": bad}))
                    .unwrap();
            assert!(
                q.get("options").is_none() && q.get("multi").is_none(),
                "{q}"
            );
        }
        for bad in [
            json!(null),
            json!("q1"),
            json!({"kind": "choice"}),
            json!({"id": "", "kind": "choice"}),
            json!({"id": "q 1", "kind": "choice"}),
            json!({"id": "q".repeat(41), "kind": "choice"}),
            json!({"id": "q1", "kind": "run"}),
        ] {
            assert_eq!(from_host(&bad), None, "{bad}");
        }
    }

    fn ask_params() -> Value {
        json!({"kind": "choice", "questions": [
            {"text": "Which colour?", "options": [{"label": "Red", "description": "warm"}, {"label": "Blue"}]},
            {"text": "Which size?", "options": [{"label": "S"}, {"label": "L"}], "multi": true},
        ]})
    }

    /// Rule 1442: a hook's report is cleaned and capped on Flare's side, whatever the hook did.
    #[test]
    fn a_report_is_cleaned_and_capped_here_again() {
        let long = "x".repeat(5000);
        let q = HookQuestion::from_params(&json!({
            "kind": "permission",
            "tool": "Bash\u{202e}\u{1b}[31m",
            "detail": format!("rm -rf\n/tmp {long}"),
        }))
        .expect("a permission report");
        let HookQuestion::Permission { tool, detail } = q else {
            panic!("permission");
        };
        assert_eq!(tool, "Bash [31m");
        let detail = detail.expect("detail");
        assert!(detail.starts_with("rm -rf /tmp x") && detail.chars().count() <= DETAIL_MAX + 3);
        let many: Vec<Value> = (0..20).map(|i| json!({"label": format!("o{i}")})).collect();
        let qs: Vec<Value> = (0..9)
            .map(|i| json!({"text": format!("q{i}?"), "options": many}))
            .collect();
        let Some(HookQuestion::Choice { questions }) =
            HookQuestion::from_params(&json!({"kind": "choice", "questions": qs}))
        else {
            panic!("choice");
        };
        assert_eq!(questions.len(), QUESTIONS_MAX);
        assert!(questions.iter().all(|q| q.options.len() == OPTIONS_MAX));
        for bad in [
            json!({}),
            json!({"kind": "permission"}),
            json!({"kind": "permission", "tool": "  "}),
            json!({"kind": "choice", "questions": []}),
            json!({"kind": "choice", "questions": [{"options": []}]}),
            json!({"kind": "other", "tool": "Bash"}),
        ] {
            assert_eq!(HookQuestion::from_params(&bad), None, "{bad}");
        }
    }

    /// Rule 1440: the id holds while the same question shows, whatever the screen gave of it (nothing yet, its words,
    /// the review) and whether a hook report came; the same words asked again (a new start) or the next of several
    /// questions (the hub's count goes up) get a new one.
    #[test]
    fn the_id_is_stable_for_one_question_and_new_for_the_next() {
        let hook = HookQuestion::from_params(&ask_params());
        let a = pending_json("t1", 1000, 0, Screen::Choice("Which colour?"), None);
        for same in [
            pending_json(
                "t1",
                1000,
                0,
                Screen::Choice("Which colour?"),
                hook.as_ref(),
            ),
            pending_json("t1", 1000, 0, Screen::Unknown, None),
            pending_json("t1", 1000, 0, Screen::Unknown, hook.as_ref()),
            pending_json("t1", 1000, 0, Screen::Review, hook.as_ref()),
        ] {
            assert_eq!(a["id"], same["id"]);
        }
        let again = pending_json("t1", 9000, 0, Screen::Choice("Which colour?"), None);
        assert_ne!(a["id"], again["id"]);
        let next = pending_json("t1", 1000, 1, Screen::Choice("Which size?"), None);
        assert_ne!(a["id"], next["id"]);
        let other_tab = pending_json("t2", 1000, 0, Screen::Choice("Which colour?"), None);
        assert_ne!(a["id"], other_tab["id"]);
        // A permission prompt's id does not move when the screen's line comes after the hook's report.
        let p = HookQuestion::from_params(&json!({"kind": "permission", "tool": "Bash"}));
        assert_eq!(
            pending_json("t1", 5, 0, Screen::Unknown, p.as_ref())["id"],
            pending_json(
                "t1",
                5,
                0,
                Screen::Permission("Do you want to proceed?"),
                p.as_ref()
            )["id"]
        );
    }

    /// Rule 1443: two reported questions with the same words cannot be told apart on screen, so neither's options go.
    #[test]
    fn the_same_words_twice_give_no_options() {
        let twice = HookQuestion::from_params(&json!({"kind": "choice", "questions": [
            {"text": "Keep it?", "options": [{"label": "Yes"}, {"label": "No"}]},
            {"text": "Keep it?", "options": [{"label": "Later"}, {"label": "Never"}]}]}));
        let v = pending_json("t", 1, 0, Screen::Choice("Keep it?"), twice.as_ref());
        assert_eq!(v["tool"], "AskUserQuestion");
        assert!(v.get("options").is_none() && v.get("multi").is_none());
    }

    /// Rule 1443: options are given only for the question on screen; with several questions and none matched, none.
    #[test]
    fn options_go_only_with_the_question_they_belong_to() {
        let hook = HookQuestion::from_params(&ask_params());
        let v = pending_json("t", 1, 0, Screen::Choice("Which  size?"), hook.as_ref());
        assert_eq!(v["kind"], "choice");
        assert_eq!(v["tool"], "AskUserQuestion");
        assert_eq!(v["options"], json!([{"label": "S"}, {"label": "L"}]));
        assert_eq!(v["multi"], true);
        let v = pending_json("t", 1, 0, Screen::Choice("Which colour?"), hook.as_ref());
        assert_eq!(
            v["options"],
            json!([{"label": "Red", "description": "warm"}, {"label": "Blue"}])
        );
        let v = pending_json("t", 1, 0, Screen::Choice("Something else?"), hook.as_ref());
        assert!(v.get("options").is_none());
        let v = pending_json("t", 1, 0, Screen::Unknown, hook.as_ref());
        assert_eq!(v["kind"], "choice");
        assert!(v.get("options").is_none() && v.get("text").is_none());
        // A permission report never lends its tool to a question widget, and a choice report never to a prompt.
        let perm = HookQuestion::from_params(
            &json!({"kind": "permission", "tool": "Bash", "detail": "ls"}),
        );
        let v = pending_json("t", 1, 0, Screen::Choice("Which colour?"), perm.as_ref());
        assert!(v.get("tool").is_none() && v.get("detail").is_none());
        let v = pending_json(
            "t",
            1,
            0,
            Screen::Permission("Do you want to proceed?"),
            hook.as_ref(),
        );
        assert!(v.get("tool").is_none() && v.get("options").is_none());
    }

    /// Rule 1683: the review carries the form's tab labels (the hooks' headers), which Claude Code 2.1.351 lists the
    /// answers by; a question without one adds none.
    #[test]
    fn the_review_carries_the_tab_labels() {
        let hook = HookQuestion::from_params(&json!({"kind": "choice", "questions": [
            {"text": "Which fruits?", "header": "Fruits", "options": [{"label": "Apple"}], "multi": true},
            {"text": "Which colour?", "options": [{"label": "Red"}]},
        ]}));
        let v = pending_json("t", 1, 0, Screen::Review, hook.as_ref());
        assert_eq!(v["questions"], json!(["Which fruits?", "Which colour?"]));
        assert_eq!(v["headers"], json!(["Fruits"]));
    }

    /// Rules 1440 and 1442: what each screen gives, with and without a report.
    #[test]
    fn each_kind_reads_as_the_protocol_says() {
        let v = pending_json(
            "t",
            1,
            0,
            Screen::Permission(" Do you want to proceed?"),
            None,
        );
        assert_eq!(v["kind"], "permission");
        assert_eq!(v["text"], "Do you want to proceed?");
        assert!(v.get("tool").is_none());
        let perm = HookQuestion::from_params(
            &json!({"kind": "permission", "tool": "Edit", "detail": "C:\\a.rs"}),
        );
        let v = pending_json(
            "t",
            1,
            0,
            Screen::Permission("Do you want to make this edit?"),
            perm.as_ref(),
        );
        assert_eq!(
            (v["tool"].as_str(), v["detail"].as_str()),
            (Some("Edit"), Some("C:\\a.rs"))
        );
        // Nothing read off the screen: a report gives its kind and tool, never its preview, words or options.
        let v = pending_json("t", 1, 0, Screen::Unknown, perm.as_ref());
        assert_eq!(
            (v["kind"].as_str(), v["tool"].as_str()),
            (Some("permission"), Some("Edit"))
        );
        assert!(v.get("text").is_none() && v.get("detail").is_none());
        assert_eq!(
            pending_json("t", 1, 0, Screen::Unknown, None)["kind"],
            "unknown"
        );
        assert_eq!(
            pending_json("t", 1, 0, Screen::Review, None)["kind"],
            "review"
        );
        let one = HookQuestion::from_params(&json!({"kind": "choice", "questions": [
            {"text": "Ship it?", "options": [{"label": "Yes"}, {"label": "No"}]}]}));
        let v = pending_json("t", 1, 0, Screen::Unknown, one.as_ref());
        assert_eq!(
            (v["kind"].as_str(), v["tool"].as_str()),
            (Some("choice"), Some("AskUserQuestion"))
        );
        assert!(v.get("text").is_none() && v.get("options").is_none() && v.get("multi").is_none());
        let long = "w ".repeat(400);
        let v = pending_json("t", 1, 0, Screen::Choice(&long), None);
        assert!(v["text"].as_str().unwrap().chars().count() <= TEXT_MAX + 3);
    }
}
