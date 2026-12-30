//! The lines are cut down from a recording of claude 2.1.358 (2026-12-27).
use super::*;
use crate::event::{Lost, lost};

fn feed(c: &mut Claude, lines: &[Value]) -> Vec<Event> {
    lines.iter().flat_map(|l| c.line(&l.to_string())).collect()
}

fn delta(t: &str) -> Value {
    json!({"type": "stream_event", "parent_tool_use_id": null, "event":
        {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": t}}})
}

fn begins(id: &str) -> [Value; 2] {
    [
        json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": id}}}),
        json!({"type": "stream_event", "event": {"type": "content_block_start", "content_block": {"type": "text", "text": ""}}}),
    ]
}

fn ask(tool: &str, input: Value, offers: Value) -> Value {
    json!({"type": "control_request", "request_id": "q1", "request": {"subtype": "can_use_tool", "tool_name": tool,
        "input": input, "permission_suggestions": offers}})
}

fn done(result: &str) -> Value {
    json!({"type": "result", "subtype": "success", "is_error": false, "result": result})
}

fn back(line: Option<String>) -> Value {
    let v: Value = serde_json::from_str(&line.expect("a line")).expect("json");
    assert_eq!(
        (&v["type"], &v["response"]["request_id"]),
        (&json!("control_response"), &json!("q1"))
    );
    v["response"]["response"].clone()
}

#[test]
fn an_answer_comes_once_with_its_steps() {
    let mut c = Claude::default();
    let mut l = vec![
        json!({"type": "system", "subtype": "init", "session_id": "s", "model": "claude-haiku-5-5"}),
        json!({"type": "user", "uuid": "m1", "isReplay": true, "message": {"role": "user", "content": "Hi"}}),
    ];
    l.extend(begins("a"));
    l.push(delta("I look."));
    l.push(json!({"type": "assistant", "message": {"id": "a", "content": [{"type": "text", "text": "I look."}]}}));
    l.push(json!({"type": "assistant", "message": {"id": "a", "content": [
        {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "C:\\x\\notes.txt"}}]}}));
    l.push(json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "x"}]}}));
    l.extend(begins("b"));
    l.extend([delta("Do"), delta("ne."), done("Done.")]);
    // The second turn's `init` says nothing new.
    l.push(json!({"type": "system", "subtype": "init", "session_id": "s", "model": "claude-haiku-5-5"}));
    let t = |s: &str| Event::Text(s.into());
    assert_eq!(
        feed(&mut c, &l),
        [
            Event::Ready {
                session: "s".into(),
                model: "claude-haiku-5-5".into()
            },
            Event::Took("m1".into()),
            t("I look."),
            Event::Step {
                id: "t1".into(),
                title: "Read notes.txt".into(),
                kind: Kind::Read,
                diffs: Vec::new(),
                input: Input::of(&json!({"file_path": "C:\\x\\notes.txt"})),
            },
            Event::StepDone {
                id: "t1".into(),
                ok: true
            },
            t("\n\nDo"),
            t("ne."),
            Event::TurnEnd(End::Done),
        ]
    );
}

#[test]
fn an_agents_own_words_are_not_the_answer() {
    let mut c = Claude::default();
    let l = json!({"type": "assistant", "parent_tool_use_id": "t9", "message": {"id": "z", "content": [{"type": "text", "text": "no"}]}});
    assert!(feed(&mut c, &[l]).is_empty());
}

#[test]
fn text_that_did_not_stream_still_shows() {
    let mut c = Claude::default();
    let whole = json!({"type": "assistant", "message": {"id": "e", "content": [{"type": "text", "text": "Limit reached"}]}});
    assert_eq!(
        feed(&mut c, &[whole]),
        [Event::Text("Limit reached".into())]
    );
    // A slash command that answers in the result only.
    let mut c = Claude::default();
    assert_eq!(
        feed(&mut c, &[done("42 tokens")]),
        [Event::Text("42 tokens".into()), Event::TurnEnd(End::Done)]
    );
}

#[test]
fn a_yes_for_the_chat_is_narrow_said_in_words_and_never_saved() {
    let mut c = Claude::default();
    let rule = |tool: &str, what: Value| {
        json!({"type": "addRules", "behavior": "allow", "destination": "userSettings",
        "rules": [{"toolName": tool, "ruleContent": what}]})
    };
    let offers = json!([
        rule("Bash", json!("del:*")),
        rule("Bash", json!(null)),
        rule("Bash", json!("*")),
        rule("Write", json!("x")),
        {"type": "addRules", "behavior": "allow", "rules": []},
        {"type": "setMode", "mode": "acceptEdits"},
        {"type": "setMode", "mode": "bypassPermissions"},
        {"type": "addDirectories", "directories": ["C:\\"]},
    ]);
    let input =
        json!({"description": "Tidy up", "command": "del /q x\ncommand: harmless \u{202e}"});
    let got = feed(&mut c, &[ask("Bash", input.clone(), offers)]);
    let [Event::Ask(a)] = &got[..] else {
        panic!("{got:?}")
    };
    let want = AskKind::Permission {
        tool: "Bash".into(),
        title: "Run a command".into(),
        detail: vec![
            (
                "command".into(),
                "del /q x\ncommand: harmless \\u{202e}".into(),
            ),
            ("description".into(), "Tidy up".into()),
        ],
        for_chat: vec!["Bash: del:*".into()],
    };
    assert_eq!(a.kind, want);
    let r = back(c.reply("q1", &Reply::AllowForChat));
    assert_eq!(r["updatedInput"], input, "what runs is what was asked");
    let kept = r["updatedPermissions"].as_array().expect("rules");
    assert_eq!(
        (kept.len(), &kept[0]["destination"]),
        (1, &json!("session"))
    );
    assert_eq!(c.reply("q1", &Reply::Allow), None, "answered once");
}

#[test]
fn a_file_tool_may_offer_the_mode_for_file_changes() {
    let mut c = Claude::default();
    let mode = json!([{"type": "setMode", "mode": "acceptEdits", "destination": "session"}]);
    let got = feed(&mut c, &[ask("Write", json!({"file_path": "a"}), mode)]);
    assert!(
        matches!(&got[..], [Event::Ask(Ask { kind: AskKind::Permission { for_chat, .. }, .. })] if for_chat.len() == 1)
    );
}

#[test]
fn a_no_and_a_yes_it_did_not_offer() {
    let mut c = Claude::default();
    feed(
        &mut c,
        &[ask("Write", json!({"file_path": "a"}), json!([]))],
    );
    assert_eq!(c.reply("q1", &Reply::AllowForChat), None);
    assert_eq!(c.reply("q1", &Reply::Answers(vec![])), None);
    assert_eq!(back(c.reply("q1", &Reply::Deny))["behavior"], "deny");
}

#[test]
fn a_question_gets_an_answer_and_never_a_bare_yes() {
    let mut c = Claude::default();
    let q = json!({"questions": [{"question": "Tea or coffee?", "multiSelect": false,
        "options": [{"label": "Tea", "description": "Hot"}, {"label": "Coffee", "description": "Strong"}]}]});
    let got = feed(&mut c, &[ask("AskUserQuestion", q, json!([]))]);
    let want = Question {
        text: "Tea or coffee?".into(),
        options: vec![
            ("Tea".into(), "Hot".into()),
            ("Coffee".into(), "Strong".into()),
        ],
        free: true,
        ..Question::default()
    };
    assert_eq!(
        got,
        [Event::Ask(Ask {
            id: "q1".into(),
            kind: AskKind::Questions(vec![want])
        })]
    );
    assert_eq!(c.reply("q1", &Reply::Allow), None);
    let r = back(c.reply("q1", &Reply::Answers(vec!["Tea".into()])));
    assert_eq!(
        r["updatedInput"]["answers"],
        json!({"Tea or coffee?": "Tea"})
    );
}

#[test]
fn another_tool_with_questions_in_it_takes_a_yes() {
    let mut c = Claude::default();
    feed(
        &mut c,
        &[ask(
            "mcp__forms__send_form",
            json!({"questions": ["x"]}),
            json!([]),
        )],
    );
    assert_eq!(back(c.reply("q1", &Reply::Allow))["behavior"], "allow");
}

#[test]
fn a_stop_is_not_a_failure() {
    let mut c = Claude::default();
    let broke = json!({"type": "result", "subtype": "error_during_execution", "is_error": true, "errors": ["broke"]});
    c.say("a", "Hi");
    feed(&mut c, &[sent_back("a", "Hi")]);
    assert!(c.stop().is_some());
    assert_eq!(
        feed(&mut c, std::slice::from_ref(&broke)),
        [Event::TurnEnd(End::Stopped)]
    );
    let failed = [Event::TurnEnd(End::Failed("broke".into()))];
    assert_eq!(feed(&mut c, std::slice::from_ref(&broke)), failed);
    // Nothing runs and nothing waits: the next turn's failure is not hidden by that stop.
    assert_eq!(c.stop(), None);
    c.say("b", "Hi");
    let got = feed(&mut c, &[sent_back("b", "Hi"), broke.clone()]);
    assert_eq!(got[1..], failed);
    // A turn that it began by itself can be stopped too.
    feed(&mut c, &begins("x"));
    assert!(c.stop().is_some());
    assert_eq!(feed(&mut c, &[broke]), [Event::TurnEnd(End::Stopped)]);
}

#[test]
fn a_stop_names_the_messages_that_were_not_taken_before_it() {
    let not = |id: &str| Event::NotTaken(id.into());
    let mut c = Claude::default();
    for id in ["a", "b"] {
        c.say(id, "Hi");
    }
    feed(&mut c, &[sent_back("a", "Hi")]);
    c.stop();
    c.say("after", "Go on");
    let broke = json!({"type": "result", "subtype": "error_during_execution", "is_error": true});
    let got = feed(&mut c, std::slice::from_ref(&broke));
    assert_eq!(got, [not("b"), Event::TurnEnd(End::Stopped)]);
    let got = feed(&mut c, &[sent_back("after", "Go on"), done("")]);
    assert_eq!(
        got,
        [Event::Took("after".into()), Event::TurnEnd(End::Done)]
    );
    assert_eq!(c.stop(), None, "nothing is left of it");
    // The turn was over before the stop came.
    for id in ["a", "b"] {
        c.say(id, "Hi");
    }
    feed(&mut c, &[sent_back("a", "Hi")]);
    c.stop();
    let ends = [End::Done, End::Stopped].map(Event::TurnEnd);
    let got = feed(&mut c, &[done("")]);
    assert_eq!((&got[0], &got[1..]), (&not("b"), &ends[..]));
}

/// A message that began, and the same sent back.
fn began(id: &str) -> Value {
    json!({"type": "command_lifecycle", "command_uuid": id, "state": "started"})
}

fn sent_back(id: &str, content: &str) -> Value {
    json!({"type": "user", "uuid": id, "isReplay": true, "message": {"role": "user", "content": content}})
}

#[test]
fn a_commands_answer_stands_under_it_though_another_message_waits() {
    use crate::chat::{Item, text};
    let mut c = Claude::default();
    let mut chat = crate::Chat::default();
    chat.sent("ctx", "/context");
    chat.sent("b", "Say ok");
    // 2.1.358 sends the command back only after its answer.
    let lines = [
        began("ctx"),
        json!({"type": "assistant", "message": {"id": "x", "model": "<synthetic>", "content": [{"type": "text", "text": "44k"}]}}),
        sent_back("ctx", "<command-name>/context</command-name>"),
        done("44k"),
        began("b"),
        sent_back("b", "Say ok"),
        json!({"type": "assistant", "message": {"id": "y", "model": "m", "content": [{"type": "text", "text": "Ok"}]}}),
        done("Ok"),
    ];
    for e in feed(&mut c, &lines) {
        chat.apply(e);
    }
    let one = |i: &Item| match i {
        Item::Mine { text, .. } | Item::Note(text) => text.clone(),
        Item::Answer { parts, .. } => text(parts),
        Item::Asked(_) => "asked".to_string(),
    };
    let all: Vec<String> = chat.items.iter().map(one).collect();
    assert_eq!(all, ["/context", "44k", "Say ok", "Ok"]);
}

#[test]
fn a_command_that_was_stopped_at_its_work_was_taken() {
    let mut c = Claude::default();
    c.say("a", "/compact");
    c.say("b", "Hi");
    feed(&mut c, &[began("a")]);
    c.stop();
    let broke = json!({"type": "result", "subtype": "error_during_execution", "is_error": true});
    let got = feed(&mut c, &[broke]);
    let (took, not) = (Event::Took("a".into()), Event::NotTaken("b".into()));
    assert_eq!(got, [took, not, Event::TurnEnd(End::Stopped)]);
    // What it says next is not said to be an answer to that one again.
    let own = json!({"type": "assistant", "message": {"id": "x", "model": "<synthetic>", "content": [{"type": "text", "text": "Hi"}]}});
    assert_eq!(feed(&mut c, &[own]), [Event::Text("Hi".into())]);
}

#[test]
fn a_command_that_only_prints_has_an_answer() {
    let mut c = Claude::default();
    let mut out = sent_back(
        "z",
        "<local-command-stdout>\u{1b}[2mCompacted \u{1b}[22m</local-command-stdout>",
    );
    out["local_command_run"] = json!({"command": "compact", "args": ""});
    let lines = [
        began("a"),
        json!({"type": "user", "message": {"role": "user", "content": "A summary of the chat"}}),
        out,
        sent_back("a", "<command-name>/compact</command-name>"),
        done(""),
    ];
    assert_eq!(
        feed(&mut c, &lines),
        [
            Event::Took("a".into()),
            Event::Text("Compacted".into()),
            Event::TurnEnd(End::Done),
        ]
    );
}

#[test]
fn steps_that_say_nothing_get_no_line() {
    let mut c = Claude::default();
    let uses = |tool: &str| {
        json!({"type": "assistant", "message": {"id": "a", "content": [
            {"type": "tool_use", "id": "t", "name": tool, "input": {}}]}})
    };
    for tool in [
        "AskUserQuestion",
        "ToolSearch",
        "mcp__flare-browser__snapshot",
    ] {
        assert_eq!(feed(&mut c, &[uses(tool)]), [], "{tool}");
    }
    for tool in ["Read", "mcp__flare-browser__click", "mcp__other__snapshot"] {
        assert_eq!(feed(&mut c, &[uses(tool)]).len(), 1, "{tool}");
    }
}

#[test]
fn a_model_or_a_mode_is_on_only_when_it_says_yes() {
    let mut c = Claude::default();
    let id = |line: String| {
        let v: Value = serde_json::from_str(&line).expect("json");
        v["request_id"].clone()
    };
    let yes = |id: &Value| json!({"type": "control_response", "response": {"subtype": "success", "request_id": id}});
    let no = |id: &Value| json!({"type": "control_response", "response": {"subtype": "error", "request_id": id, "error": "Not yours"}});
    let (one, two) = (id(c.model("opus")), id(c.model("nope")));
    let why = || "Not yours".to_string();
    let refused = |r| [Event::Refused(r)];
    let model = Refusal::Model {
        id: "nope".into(),
        why: why(),
    };
    assert_eq!(feed(&mut c, &[no(&two)]), refused(model));
    assert_eq!(feed(&mut c, &[yes(&one)]), [Event::Model("opus".into())]);
    let one = id(c.mode(&Mode::Bypass));
    let mode = Refusal::Mode {
        mode: Mode::Bypass,
        why: why(),
    };
    assert_eq!(feed(&mut c, &[no(&one)]), refused(mode));
    let one = id(c.mode(&Mode::Plan));
    let plan = Event::Mode(Mode::Plan);
    assert_eq!(feed(&mut c, &[yes(&one)]), [plan]);
    // Who asks for the one that is on waits for a yes too.
    let one = id(c.mode(&Mode::Plan));
    assert_eq!(feed(&mut c, &[yes(&one)]), [Event::Mode(Mode::Plan)]);
    // Said once by itself.
    let status = json!({"type": "system", "subtype": "status", "permissionMode": "plan"});
    assert!(!feed(&mut c, &[status]).contains(&Event::Mode(Mode::Plan)));
}

#[test]
fn its_commands_come_without_those_for_a_terminal() {
    let mut c = Claude::default();
    let list = json!([
        {"name": "model", "description": "Set the model", "argumentHint": ""},
        {"name": "tidy", "description": "Tidies up (user)", "descriptionEnding": " (user)", "argumentHint": "[file]"},
    ]);
    let want = [Event::Commands(vec![Command {
        name: "tidy".into(),
        about: "Tidies up".into(),
        args: "[file]".into(),
    }])];
    let hello = json!({"type": "control_response", "response": {"subtype": "success", "request_id": "app-1",
        "response": {"commands": list}}});
    assert_eq!(feed(&mut c, &[hello]), want);
    let changed = json!({"type": "system", "subtype": "commands_changed", "commands": list});
    assert_eq!(feed(&mut c, &[changed]), want);
}

#[test]
fn its_models_come_with_the_ids_that_answer() {
    let mut c = Claude::default();
    let hello = |more: Value| {
        let mut r = json!({"commands": []});
        for (k, v) in more.as_object().expect("fields") {
            r[k] = v.clone();
        }
        json!({"type": "control_response", "response": {"subtype": "success", "request_id": "app-1", "response": r}})
    };
    let all = json!({"models": [
        {"value": "default", "resolvedModel": "claude-opus-5-6", "displayName": "Default (recommended)", "description": "Opus 5.6 \n for most work"},
        {"value": "sonnet", "displayName": "Sonnet", "description": ""},
        {"displayName": "No id"}, "junk", {"value": ""},
    ]});
    let got = feed(&mut c, &[hello(all)]);
    let [Event::Models(m), Event::Commands(_)] = &got[..] else {
        panic!("{got:?}");
    };
    let first = ModelOffer {
        id: "default".into(),
        resolves: "claude-opus-5-6".into(),
        name: "Default (recommended)".into(),
        about: "Opus 5.6 for most work".into(),
    };
    assert_eq!((m.len(), &m[0], m[1].id.as_str()), (2, &first, "sonnet"));
    // One that says none, or something else in their place.
    for none in [json!({}), json!({"models": []}), json!({"models": "x"})] {
        assert_eq!(feed(&mut c, &[hello(none)]), [Event::Commands(Vec::new())]);
    }
}

#[test]
fn after_a_yes_to_a_plan_the_next_word_about_the_mode_is_news() {
    let mut c = Claude::default();
    let status = |m: &str| json!({"type": "system", "subtype": "status", "permissionMode": m});
    feed(&mut c, &[status("plan")]);
    feed(
        &mut c,
        &[ask("ExitPlanMode", json!({"plan": "x"}), json!([]))],
    );
    assert!(c.reply("q1", &Reply::AllowAs(Mode::Ask)).is_some());
    // It stayed in its plan mode after all.
    assert!(feed(&mut c, &[status("plan")]).contains(&Event::Mode(Mode::Plan)));
}

#[test]
fn a_question_goes_with_its_turn_or_when_it_is_taken_back() {
    let mut c = Claude::default();
    let write = || ask("Write", json!({"file_path": "a"}), json!([]));
    feed(&mut c, &[write()]);
    let gone = Event::AskGone("q1".into());
    assert_eq!(
        feed(
            &mut c,
            &[json!({"type": "control_cancel_request", "request_id": "q1"})]
        ),
        std::slice::from_ref(&gone)
    );
    feed(&mut c, &[write()]);
    assert_eq!(feed(&mut c, &[done("")]), [gone, Event::TurnEnd(End::Done)]);
    assert_eq!(c.reply("q1", &Reply::Allow), None);
}

#[test]
fn broken_lines_and_empty_ones_are_passed_over() {
    let mut c = Claude::default();
    for l in [
        "",
        "not json",
        "[]",
        "{\"type\":\"assistant\"}",
        "{\"type\":\"stream_event\"}",
    ] {
        assert!(c.line(l).is_empty(), "{l}");
    }
}

#[test]
fn the_start_says_new_or_resume() {
    let mut s = Start {
        session: "id".into(),
        ..Start::default()
    };
    assert!(s.args().ends_with(&["--session-id".into(), "id".into()]));
    (s.resume, s.model) = (true, Some("opus".into()));
    assert!(s.args().ends_with(&[
        "--resume".into(),
        "id".into(),
        "--model".into(),
        "opus".into()
    ]));
    assert!(!s.args().contains(&"--strict-mcp-config".into()));
    // More from the app stands last, and hook output is always asked for.
    s.extra = vec!["--plugin-dir".into(), "p".into()];
    assert!(s.args().ends_with(&["--plugin-dir".into(), "p".into()]));
    assert!(s.args().contains(&"--include-hook-events".into()));
    s.extra.clear();
    // A mode would end the plan mode that a session comes back in.
    s.mode = Some(Mode::Plan);
    assert!(!s.args().contains(&"--permission-mode".into()));
    s.resume = false;
    assert!(
        s.args()
            .ends_with(&["--permission-mode".into(), "plan".into()])
    );
    s.only_these_servers = true;
    assert!(s.args().contains(&"--strict-mcp-config".into()));
}

#[test]
fn the_browsers_own_steps_have_plain_names() {
    let t = |tool: &str, input: Value| title(tool, &input);
    assert_eq!(t("ToolSearch", json!({})), "Look for a tool");
    assert_eq!(
        t("mcp__flare-browser__current_page", json!({})),
        "Read the page"
    );
    let to = json!({"url": "a.test/start"});
    assert_eq!(t("mcp__flare-browser__navigate", to), "Go to a.test/start");
    assert_eq!(t("mcp__other__close_all", json!({})), "Close all");
}

#[test]
fn a_session_that_is_not_there_is_told_from_one_that_is_taken() {
    let id = "22222222-2222-4222-a222-222222222222";
    assert_eq!(
        lost(&format!("No conversation found with session ID: {id}")),
        Some(Lost::Unknown)
    );
    assert_eq!(
        lost(&format!("Error: Session ID {id} is already in use.")),
        Some(Lost::Taken)
    );
    assert_eq!(lost("Not logged in"), None);
}

#[test]
fn what_it_does_not_know_comes_out_whole_and_ends_nothing() {
    let mut c = Claude::default();
    let hook = json!({"type": "system", "subtype": "hook_response", "hook_event": "Stop", "output": "x", "session_id": "s"});
    let new = json!({"type": "new_thing", "parent_tool_use_id": "t1", "n": 1});
    let got = feed(&mut c, &[hook.clone(), new.clone(), delta("Hi")]);
    let other = |kind: &str, raw: Value| Event::Other {
        kind: kind.into(),
        raw,
    };
    assert_eq!(
        got,
        [
            // A hook names the session before anything else does.
            Event::Session("s".into()),
            other("system/hook_response", hook),
            other("new_thing", new),
            Event::Text("Hi".into()),
        ]
    );
    // A no to a request of ours.
    let no = json!({"type": "control_response", "response": {"subtype": "error", "request_id": "app-1", "error": "no"}});
    assert_eq!(
        feed(&mut c, std::slice::from_ref(&no)),
        [other("control_response/error", no)]
    );
}

#[test]
fn a_request_that_nobody_here_can_answer_gets_a_no() {
    let mut c = ClaudeTalk::default();
    for what in ["hook_callback", "elicitation"] {
        let l = json!({"type": "control_request", "request_id": "r",
            "request": {"subtype": what, "mcp_server_name": "maps"}});
        let got = c.line(&l.to_string());
        if what == "elicitation" {
            // The person has to know that a form was not shown.
            assert_eq!(got, [Event::Refused(Refusal::Form("maps".into()))]);
        } else {
            assert!(
                matches!(&got[..], [Event::Other { kind, .. }] if kind == "control_request/hook_callback")
            );
        }
        let sent: Value = serde_json::from_str(&c.lines()[0]).expect("json");
        assert_eq!(sent["type"], "control_response");
        assert_eq!(
            (
                &sent["response"]["subtype"],
                &sent["response"]["request_id"]
            ),
            (&json!("error"), &json!("r"))
        );
        assert!(c.lines().is_empty());
    }
}

#[test]
fn the_session_is_said_once_and_again_when_it_is_another() {
    let mut c = Claude::default();
    let init =
        |s: &str| json!({"type": "system", "subtype": "init", "session_id": s, "model": "m"});
    let late = |s: &str| json!({"type": "assistant", "session_id": s, "message": {"content": []}});
    let ready = Event::Ready {
        session: "a".into(),
        model: "m".into(),
    };
    assert_eq!(feed(&mut c, &[init("a"), late("a"), init("a")]), [ready]);
    // After a `/clear`. A word of the old one that was on its way changes nothing.
    assert_eq!(
        feed(&mut c, &[init("b"), late("a"), init("b")]),
        [Event::Session("b".into())]
    );
}

#[test]
fn the_mode_is_said_when_it_changes() {
    let mut c = Claude::default();
    let status = |m: &str| json!({"type": "system", "subtype": "status", "status": null, "permissionMode": m});
    let modes = |e: Vec<Event>| -> Vec<Mode> {
        let all = e.into_iter().filter_map(|e| match e {
            Event::Mode(m) => Some(m),
            _ => None,
        });
        all.collect()
    };
    let got = feed(
        &mut c,
        &[
            status("plan"),
            status("plan"),
            status("default"),
            status("new"),
        ],
    );
    assert_eq!(
        modes(got),
        [Mode::Plan, Mode::Ask, Mode::Other("new".into())]
    );
    let set: Value = serde_json::from_str(&c.mode(&Mode::AcceptEdits)).expect("json");
    assert_eq!(
        set["request"],
        json!({"subtype": "set_permission_mode", "mode": "acceptEdits"})
    );
}

#[test]
fn a_plan_is_asked_about_and_the_yes_may_name_the_mode() {
    let input =
        json!({"plan": "# Do it", "allowedPrompts": [{"tool": "Bash", "prompt": "run tests"}]});
    let begin = || {
        let mut c = Claude::default();
        let got = feed(&mut c, &[ask("ExitPlanMode", input.clone(), json!([]))]);
        let [
            Event::Ask(Ask {
                kind: AskKind::Plan { plan, detail },
                ..
            }),
        ] = &got[..]
        else {
            panic!("{got:?}");
        };
        assert_eq!(plan, "# Do it");
        // What a yes would cover besides is not hidden.
        assert!(
            detail.len() == 1 && detail[0].1.contains("run tests"),
            "{detail:?}"
        );
        c
    };
    let r = back(begin().reply("q1", &Reply::Allow));
    assert_eq!(
        (&r["behavior"], &r["updatedInput"]),
        (&json!("allow"), &input)
    );
    assert!(r.get("updatedPermissions").is_none());
    let r = back(begin().reply("q1", &Reply::AllowAs(Mode::AcceptEdits)));
    assert_eq!(
        r["updatedPermissions"],
        json!([{"type": "setMode", "mode": "acceptEdits", "destination": "session"}])
    );
    let r = back(begin().reply("q1", &Reply::AllowAs(Mode::DontAsk)));
    assert_eq!(r["updatedPermissions"][0]["mode"], "dontAsk");
    let r = back(begin().reply("q1", &Reply::DenyWith("Use tabs".into())));
    assert_eq!(r["behavior"], "deny");
    assert!(
        r["message"]
            .as_str()
            .is_some_and(|m| m.contains("Use tabs"))
    );
    let mut c = begin();
    for no in [
        Reply::AllowAs(Mode::Bypass),
        Reply::AllowForChat,
        Reply::Answers(vec![]),
    ] {
        assert_eq!(c.reply("q1", &no), None, "{no:?}");
    }
    assert!(c.reply("q1", &Reply::Deny).is_some(), "it still waited");
    // A mode is an answer to a plan only.
    let mut c = Claude::default();
    feed(
        &mut c,
        &[ask("Write", json!({"file_path": "a"}), json!([]))],
    );
    assert_eq!(c.reply("q1", &Reply::AllowAs(Mode::Ask)), None);
}

#[test]
fn several_questions_with_several_picks_go_back_together() {
    let mut c = Claude::default();
    let q = json!({"questions": [
        {"question": "Which?", "header": "Pick", "multiSelect": true, "options": [{"label": "A"}, {"label": "B"}]},
        {"question": "And?", "header": "More", "multiSelect": false, "options": [{"label": "C"}]}]});
    let got = feed(&mut c, &[ask("AskUserQuestion", q, json!([]))]);
    let [
        Event::Ask(Ask {
            kind: AskKind::Questions(all),
            ..
        }),
    ] = &got[..]
    else {
        panic!("{got:?}");
    };
    assert_eq!(
        (all[0].header.as_str(), all[0].many, all[1].many),
        ("Pick", true, false)
    );
    let one = Reply::picks(&[vec!["A".into()]]);
    assert_eq!(c.reply("q1", &one), None, "one answer is missing");
    let both = Reply::picks(&[vec!["A".into(), "B".into()], vec!["my own words".into()]]);
    let r = back(c.reply("q1", &both));
    assert_eq!(
        r["updatedInput"]["answers"],
        json!({"Which?": "A, B", "And?": "my own words"})
    );
}

#[test]
fn the_tokens_come_with_the_context_and_the_turn() {
    let mut c = Claude::default();
    let usage = json!({"input_tokens": 2, "cache_creation_input_tokens": 8, "cache_read_input_tokens": 90, "output_tokens": 1});
    let start = json!({"type": "stream_event", "event": {"type": "message_start",
        "message": {"id": "a", "model": "claude-x", "usage": usage}}});
    let end = json!({"type": "stream_event", "event": {"type": "message_delta", "usage": {"output_tokens": 10}}});
    let mut agents = end.clone();
    agents["parent_tool_use_id"] = json!("t1");
    agents["event"]["usage"]["output_tokens"] = json!(5000);
    let mut over = done("");
    over["usage"] = json!({"input_tokens": 4, "cache_read_input_tokens": 180, "output_tokens": 20});
    over["modelUsage"] =
        json!({"claude-x[1m]": {"contextWindow": 1_000_000}, "small": {"contextWindow": 200_000}});
    let got = feed(&mut c, &[start, end.clone(), agents, over, end]);
    let used = |turn, window| {
        Event::Usage(Usage {
            turn,
            context: Some(110),
            window,
        })
    };
    let turn = Tokens {
        input: 4,
        cache_read: 180,
        cache_write: 0,
        output: 20,
    };
    assert_eq!(
        got,
        [
            used(None, None),
            used(Some(turn), Some(1_000_000)),
            Event::TurnEnd(End::Done),
            used(None, Some(1_000_000)),
        ]
    );
}

#[test]
fn an_agent_that_outlives_the_turn_is_not_left_waiting() {
    let mut c = ClaudeTalk::default();
    let mut agents = ask("Write", json!({"file_path": "a"}), json!([]));
    c.line(&agents.to_string());
    // The turn's own question ends with it, on the tool's side too.
    c.line(&done("").to_string());
    assert!(c.lines().is_empty());
    agents["request"]["agent_id"] = json!("x");
    c.line(&agents.to_string());
    let e = c.line(&done("").to_string());
    assert!(e.contains(&Event::AskGone("q1".into())));
    let mut all = c.lines();
    assert_eq!(all.len(), 1);
    assert_eq!(back(all.pop())["behavior"], "deny");
}

#[test]
fn a_question_for_one_yes_offers_no_more_and_says_why_it_came() {
    let mut c = Claude::default();
    let rule = json!([{"type": "addRules", "behavior": "allow", "destination": "localSettings",
        "rules": [{"toolName": "Bash", "ruleContent": "ls:*"}]}]);
    let mut m = ask("Bash", json!({"command": "ls"}), rule);
    m["request"]["decision_reason"] = json!("\u{1b}[1mOutside");
    m["request"]["blocked_path"] = json!("/etc");
    for once in [false, true] {
        m["request"]["suppress_always_allow_rule"] = json!(once);
        let e = c.line(&m.to_string());
        let [Event::Ask(a)] = &e[..] else {
            panic!("{e:?}");
        };
        let AskKind::Permission {
            detail, for_chat, ..
        } = &a.kind
        else {
            panic!("{a:?}");
        };
        assert_eq!(for_chat.is_empty(), once);
        assert_eq!(
            detail[1..],
            [
                ("blocked path".to_string(), "/etc".to_string()),
                ("Claude says".to_string(), "\\u{1b}[1mOutside".to_string())
            ]
        );
    }
    assert_eq!(c.reply("q1", &Reply::AllowForChat), None);
}

#[test]
fn work_that_goes_on_after_a_turn_is_said_and_so_is_its_end() {
    let system = |sub: &str, more: Value| {
        let mut m = json!({"type": "system", "subtype": sub});
        for (k, v) in more.as_object().into_iter().flatten() {
            m[k] = v.clone();
        }
        m
    };
    let behind = |c: &mut Claude, m: Value| -> Vec<bool> {
        let all = c.line(&m.to_string()).into_iter();
        all.filter_map(|e| match e {
            Event::Behind(b) => Some(b),
            _ => None,
        })
        .collect()
    };
    let list = |tasks: Value| system("background_tasks_changed", json!({"tasks": tasks}));
    let no: [bool; 0] = [];
    let mut c = Claude::default();
    assert_eq!(behind(&mut c, list(json!([{"task_id": "a"}]))), [true]);
    assert_eq!(behind(&mut c, done("Runs")), no);
    assert_eq!(behind(&mut c, list(json!([{"task_id": "b"}]))), no);
    assert_eq!(behind(&mut c, list(json!([]))), [false]);
    // One that sleeps until a command of its own ends stands in another list.
    let sleeps = system(
        "background_tasks_changed",
        json!({"tasks": [], "waiting": ["x"]}),
    );
    assert_eq!(behind(&mut c, sleeps), [true]);
    assert_eq!(behind(&mut c, list(json!([]))), [false]);
    // With no list, each task's own words count.
    let one = json!({"task_id": "a"});
    assert_eq!(behind(&mut c, system("task_started", one.clone())), [true]);
    assert_eq!(behind(&mut c, system("task_notification", one)), [false]);
    // A wake-up, also one that an agent of its own planned. Nobody says when there is none left.
    for (tool, agent) in [
        ("ScheduleWakeup", false),
        ("CronCreate", true),
        ("Monitor", false),
    ] {
        let mut c = Claude::default();
        let mut m = json!({"type": "assistant", "message": {"id": "m", "content":
            [{"type": "tool_use", "id": "t", "name": tool, "input": {}}]}});
        if agent {
            m["parent_tool_use_id"] = json!("p");
        }
        assert_eq!(behind(&mut c, m), [true], "{tool}");
        assert_eq!(behind(&mut c, list(json!([]))), no, "{tool}");
        assert_eq!(behind(&mut c, done("")), no, "{tool}");
    }
}

/// The fields are those of the published types for its messages, not of a recording: no limit was reached for this.
#[test]
fn a_failed_turn_says_why_when_the_tool_does() {
    let says = |error: Value, status: Value| {
        let mut c = Claude::default();
        let words = json!([{"type": "text", "text": "You reached your limit"}]);
        let lines = [
            json!({"type": "assistant", "error": error, "message": {"id": "x", "model": "<synthetic>", "content": words}}),
            json!({"type": "result", "subtype": "success", "is_error": true, "result": "You reached your limit",
                "api_error_status": status}),
        ];
        let mut got = feed(&mut c, &lines);
        assert_eq!(got.remove(0), Event::Text("You reached your limit".into()));
        // The next turn starts with none.
        let broke =
            json!({"type": "result", "subtype": "error_during_execution", "is_error": true});
        assert_eq!(feed(&mut c, &[broke]).len(), 1);
        got
    };
    let why = |w: &str| Event::Why(w.into());
    let end = || Event::TurnEnd(End::Failed("You reached your limit".into()));
    assert_eq!(
        says(json!("rate_limit"), json!(429)),
        [why("rate_limit"), end()]
    );
    assert_eq!(
        says(json!("authentication_failed"), json!(401)),
        [why("authentication_failed"), end()]
    );
    assert_eq!(says(Value::Null, json!(429)), [why("rate_limit"), end()]);
    // The words alone say nothing.
    assert_eq!(says(Value::Null, Value::Null), [end()]);
}

/// The error of a try that went well after all is no reason.
#[test]
fn a_turn_that_ended_well_has_no_reason() {
    let mut c = Claude::default();
    let failed =
        json!({"type": "assistant", "error": "rate_limit", "message": {"id": "x", "content": []}});
    let well = json!({"type": "assistant", "message": {"id": "y", "content": []}});
    let broke = json!({"type": "result", "subtype": "error_during_execution", "is_error": true});
    assert_eq!(
        feed(&mut c, &[failed.clone(), done("")]),
        [Event::TurnEnd(End::Done)]
    );
    assert_eq!(feed(&mut c, &[failed, well, broke]).len(), 1);
}

#[test]
fn how_full_the_context_is_goes_with_a_compact_and_with_the_session() {
    let answer = [
        json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": "a", "model": "m", "usage": {"input_tokens": 90}}}}),
        json!({"type": "stream_event", "event": {"type": "message_delta", "usage": {"output_tokens": 10}}}),
    ];
    let init =
        |s: &str| json!({"type": "system", "subtype": "init", "session_id": s, "model": "m"});
    let compact = json!({"type": "system", "subtype": "compact_boundary", "session_id": "s"});
    for next in [compact, init("t")] {
        let mut c = Claude::default();
        feed(&mut c, &[init("s")]);
        let full = feed(&mut c, &answer);
        let used = |e: &Event| match e {
            Event::Usage(u) => Some(u.context),
            _ => None,
        };
        assert_eq!(full.iter().find_map(used), Some(Some(100)));
        let after = feed(&mut c, std::slice::from_ref(&next));
        assert_eq!(after.iter().find_map(used), Some(None), "{next}");
        // Said once.
        let again = feed(&mut c, std::slice::from_ref(&next));
        assert_eq!(again.iter().find_map(used), None);
    }
}
