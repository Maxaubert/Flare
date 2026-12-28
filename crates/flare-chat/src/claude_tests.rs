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
    c.stop();
    assert_eq!(
        feed(&mut c, std::slice::from_ref(&broke)),
        [Event::TurnEnd(End::Stopped)]
    );
    assert_eq!(
        feed(&mut c, &[broke]),
        [Event::TurnEnd(End::Failed("broke".into()))]
    );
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
    let to = json!({"url": "https://a.test/"});
    assert_eq!(
        t("mcp__flare-browser__navigate", to),
        "Go to https://a.test/"
    );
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
    let l = json!({"type": "control_request", "request_id": "r", "request": {"subtype": "elicitation"}});
    let got = c.line(&l.to_string());
    assert!(
        matches!(&got[..], [Event::Other { kind, .. }] if kind == "control_request/elicitation")
    );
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
