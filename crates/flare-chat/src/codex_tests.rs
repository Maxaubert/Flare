//! Lines as codex-cli 0.180.0 says them, written by hand after a recording (2026-12-27).

use super::*;

const T: &str = "01a2b933-0000-7000-8000-000000000001";

fn codex(session: Option<&str>) -> Codex {
    Codex::new(Start {
        model: Some("gpt-6-luna".into()),
        session: session.map(String::from),
        folder: "C:\\chat".into(),
        instructions: "Be short.".into(),
        config: json!({"mcp_servers.x": {"command": "x"}}),
        client: "test".into(),
        extra: Vec::new(),
        secrets: vec!["ANOTHER_KEY".into()],
    })
}

fn sent(c: &mut Codex) -> Vec<Value> {
    let all = c.lines();
    all.iter()
        .map(|l| serde_json::from_str(l).expect("a line"))
        .collect()
}

/// The one line sent: its method and parameters.
fn one(c: &mut Codex) -> (String, Value) {
    let mut all = sent(c);
    assert_eq!(all.len(), 1, "{all:?}");
    let m = all.remove(0);
    (text(&m["method"]), m["params"].clone())
}

/// Codex answers our last request.
fn ok(c: &mut Codex, r: &Value) -> Vec<Event> {
    let id = c.requests;
    c.line(&json!({"id": id, "result": r}).to_string())
}

fn no(c: &mut Codex, why: &str) -> Vec<Event> {
    let id = c.requests;
    c.line(&json!({"id": id, "error": {"code": -32600, "message": why}}).to_string())
}

fn hear(c: &mut Codex, method: &str, mut p: Value) -> Vec<Event> {
    p["threadId"] = json!(T);
    c.line(&json!({"method": method, "params": p}).to_string())
}

fn ask(c: &mut Codex, id: &Value, method: &str, mut p: Value) -> Vec<Event> {
    p["threadId"] = json!(T);
    c.line(&json!({"id": id, "method": method, "params": p}).to_string())
}

fn took(c: &mut Codex, id: &str) -> Vec<Event> {
    let item = json!({"type": "userMessage", "id": "u", "clientId": id, "content": []});
    hear(c, "item/started", json!({"item": item}))
}

fn end(c: &mut Codex, status: &str, error: &Value) -> Vec<Event> {
    let turn = json!({"id": c.turn, "status": status, "error": error, "items": []});
    hear(c, "turn/completed", json!({"turn": turn}))
}

/// Up, with nothing said.
fn up() -> Codex {
    let mut c = codex(None);
    c.hello();
    assert_eq!(one(&mut c).0, "initialize");
    ok(&mut c, &json!({"userAgent": "x"}));
    let all = sent(&mut c);
    assert_eq!(all[0], json!({"method": "initialized"}));
    assert_eq!(all[1]["method"], "account/read");
    let account = json!({"account": {"type": "chatgpt"}, "requiresOpenaiAuth": true});
    ok(&mut c, &account);
    let (how, p) = one(&mut c);
    assert_eq!(
        (how.as_str(), &p["cwd"]),
        ("thread/start", &json!("C:\\chat"))
    );
    assert_eq!(p["config"]["mcp_servers.x"]["command"], "x");
    // Codex's own settings decide what it may do.
    assert!(p.get("approvalPolicy").is_none() && p.get("sandbox").is_none());
    let ready = ok(&mut c, &json!({"thread": {"id": T}, "model": "gpt-6-luna"}));
    let want = Event::Ready {
        session: T.into(),
        model: "gpt-6-luna".into(),
    };
    assert_eq!(ready, [want]);
    c
}

/// In a turn for the message "a".
fn in_turn() -> Codex {
    let mut c = up();
    c.say("a", "Hi");
    let (how, p) = one(&mut c);
    assert_eq!(
        (how.as_str(), &p["model"]),
        ("turn/start", &json!("gpt-6-luna"))
    );
    assert_eq!(p["clientUserMessageId"], "a");
    assert_eq!(p["input"][0]["text"], "Hi");
    assert_eq!(ok(&mut c, &json!({"turn": {"id": "t1"}})), []);
    assert_eq!(took(&mut c, "a"), [Event::Took("a".into())]);
    c
}

#[test]
fn an_answer_in_pieces_with_a_step_between() {
    let mut c = in_turn();
    let msg = |id: &str, t: &str| json!({"item": {"type": "agentMessage", "id": id, "text": t}});
    hear(&mut c, "item/started", msg("m1", ""));
    let t = hear(
        &mut c,
        "item/agentMessage/delta",
        json!({"itemId": "m1", "delta": "One"}),
    );
    assert_eq!(t, [Event::Text("One".into())]);
    assert_eq!(hear(&mut c, "item/completed", msg("m1", "One")), []);
    let step = |s: &str| {
        json!({"item": {"type": "commandExecution", "id": "e", "status": s, "command": "\"pwsh.exe\" -Command 'dir'",
            "commandActions": [{"type": "unknown", "command": "dir"}]}})
    };
    let began = hear(&mut c, "item/started", step("inProgress"));
    let title = "Run dir".to_string();
    assert_eq!(
        began,
        [Event::Step {
            id: "e".into(),
            title,
            kind: Kind::Run,
            input: Input::of(&json!({"command": "dir", "cwd": null})),
            diffs: Vec::new(),
        }]
    );
    let done = hear(&mut c, "item/completed", step("failed"));
    assert_eq!(
        done,
        [Event::StepDone {
            id: "e".into(),
            ok: false
        }]
    );
    // One that did not come in pieces.
    hear(&mut c, "item/started", msg("m2", ""));
    let t = hear(&mut c, "item/completed", msg("m2", "Two"));
    assert_eq!(t, [Event::Text("\n\nTwo".into())]);
    assert_eq!(
        end(&mut c, "completed", &Value::Null),
        [Event::TurnEnd(End::Done)]
    );
    // Another model is for the next turn.
    c.model("gpt-6-sol");
    assert_eq!(sent(&mut c).len(), 0);
    c.say("b", "More");
    let (how, p) = one(&mut c);
    assert_eq!(
        (how.as_str(), &p["model"]),
        ("turn/start", &json!("gpt-6-sol"))
    );
}

#[test]
fn what_is_said_before_it_is_up_waits() {
    let mut c = codex(Some(T));
    c.hello();
    c.say("a", "Hi");
    c.say("b", "And");
    assert_eq!(one(&mut c).0, "initialize");
    ok(&mut c, &json!({}));
    c.lines();
    ok(
        &mut c,
        &json!({"account": null, "requiresOpenaiAuth": false}),
    );
    let (how, p) = one(&mut c);
    assert_eq!((how.as_str(), &p["threadId"]), ("thread/resume", &json!(T)));
    ok(&mut c, &json!({"thread": {"id": T}}));
    assert_eq!(one(&mut c).1["clientUserMessageId"], "a");
    // The second goes into the first one's turn, once that has an id.
    hear(&mut c, "turn/started", json!({"turn": {"id": "t1"}}));
    let (how, p) = one(&mut c);
    assert_eq!(
        (how.as_str(), &p["expectedTurnId"]),
        ("turn/steer", &json!("t1"))
    );
    assert_eq!(p["clientUserMessageId"], "b");
}

#[test]
fn a_message_the_turn_did_not_take_begins_the_next_one() {
    // Refused while the turn runs: it waits for its end.
    let mut c = in_turn();
    c.say("b", "Two");
    assert_eq!(one(&mut c).0, "turn/steer");
    assert_eq!(no(&mut c, "no active turn to steer"), []);
    c.say("c", "Three");
    assert_eq!(sent(&mut c).len(), 0);
    assert_eq!(
        end(&mut c, "completed", &Value::Null),
        [Event::TurnEnd(End::Done)]
    );
    let (how, p) = one(&mut c);
    assert_eq!(
        (how.as_str(), &p["clientUserMessageId"]),
        ("turn/start", &json!("b"))
    );
    ok(&mut c, &json!({"turn": {"id": "t2"}}));
    assert_eq!(one(&mut c).1["clientUserMessageId"], "c");

    // The turn ended before the answer to it: it goes once.
    let mut c = in_turn();
    c.say("b", "Two");
    let steer = c.requests;
    c.lines();
    end(&mut c, "completed", &Value::Null);
    assert_eq!(one(&mut c).0, "turn/start");
    c.line(&json!({"id": steer, "error": {"message": "no active turn to steer"}}).to_string());
    assert_eq!(sent(&mut c).len(), 0);
    ok(&mut c, &json!({"turn": {"id": "t2"}}));
    assert_eq!(took(&mut c, "b"), [Event::Took("b".into())]);
}

#[test]
fn a_turn_that_fails_before_it_took_the_message_is_its_answer() {
    let why = json!({"message": "The 'x' model is not supported."});
    let failed = || Event::TurnEnd(End::Failed("The 'x' model is not supported.".into()));
    let mut c = up();
    c.say("a", "Hi");
    ok(&mut c, &json!({"turn": {"id": "t1"}}));
    let got = end(&mut c, "failed", &why);
    assert_eq!(got, [Event::Took("a".into()), failed()]);
    c.lines();
    c.say("b", "Hi");
    let got = no(&mut c, "The 'x' model is not supported.");
    assert_eq!(got, [Event::Took("b".into()), failed()]);
    // A try of its own again is no end.
    let mut c = in_turn();
    let again = json!({"error": why, "willRetry": true, "turnId": "t1"});
    let got = hear(&mut c, "error", again);
    assert!(matches!(&got[..], [Event::Other { kind, .. }] if kind == "error"));
}

#[test]
fn a_stop_reaches_a_turn_that_has_no_id_yet() {
    let not = |id: &str| Event::NotTaken(id.into());
    let stopped = [not("a"), Event::TurnEnd(End::Stopped)];
    let mut c = up();
    assert!(!c.stop(), "there is nothing to stop");
    c.say("a", "Hi");
    assert!(c.stop());
    c.lines();
    ok(&mut c, &json!({"turn": {"id": "t1"}}));
    let (how, p) = one(&mut c);
    assert_eq!(
        (how.as_str(), &p["turnId"]),
        ("turn/interrupt", &json!("t1"))
    );
    // Said after the stop: it is the next turn's.
    c.say("b", "Go on");
    assert_eq!(sent(&mut c).len(), 0);
    assert_eq!(end(&mut c, "interrupted", &Value::Null), stopped);
    assert_eq!(one(&mut c).1["clientUserMessageId"], "b");

    // A stop is for all that was said before it, however the turn ends.
    for refused in [false, true] {
        let mut c = in_turn();
        c.say("b", "Two");
        let steer = c.requests;
        c.stop();
        if refused {
            c.line(
                &json!({"id": steer, "error": {"message": "no active turn to steer"}}).to_string(),
            );
        }
        c.lines();
        let got = end(&mut c, "completed", &Value::Null);
        assert_eq!(
            got,
            [
                not("b"),
                Event::TurnEnd(End::Done),
                Event::TurnEnd(End::Stopped)
            ]
        );
        assert_eq!(sent(&mut c).len(), 0, "refused: {refused}");
        c.say("c", "Three");
        assert_eq!(one(&mut c).1["clientUserMessageId"], "c");
    }

    // The turn was done: it answered the message it began with, also when Codex never named that one.
    let mut c = up();
    c.say("a", "Hi");
    ok(&mut c, &json!({"turn": {"id": "t1"}}));
    c.say("b", "Two");
    c.stop();
    let got = end(&mut c, "completed", &Value::Null);
    let ends = [End::Done, End::Stopped].map(Event::TurnEnd);
    assert_eq!(got[..2], [Event::Took("a".into()), not("b")]);
    assert_eq!(got[2..], ends);

    // Before the session is up.
    let mut c = codex(None);
    c.hello();
    c.say("a", "Hi");
    c.stop();
    ok(&mut c, &json!({}));
    ok(&mut c, &json!({"account": {}, "requiresOpenaiAuth": true}));
    c.lines();
    let got = ok(&mut c, &json!({"thread": {"id": T}}));
    assert_eq!(got[1..], stopped);
    assert_eq!(sent(&mut c).len(), 0);
}

#[test]
fn a_model_that_codex_refuses_is_not_sent_again() {
    let mut c = in_turn();
    end(&mut c, "completed", &Value::Null);
    c.model("nope");
    c.say("b", "Hi");
    assert_eq!(one(&mut c).1["model"], "nope");
    ok(&mut c, &json!({"turn": {"id": "t2"}}));
    took(&mut c, "b");
    // Any other failure is no reason to go back.
    let got = end(&mut c, "failed", &json!({"message": "Limit reached"}));
    assert_eq!(got, [Event::TurnEnd(End::Failed("Limit reached".into()))]);
    c.say("d", "Hi");
    assert_eq!(one(&mut c).1["model"], "nope");
    let why = "The 'nope' model is not supported.";
    let got = no(&mut c, why);
    let refused = Refusal::Model {
        id: "nope".into(),
        why: why.into(),
    };
    assert_eq!(got.last(), Some(&Event::Refused(refused)));
    c.say("e", "Hi");
    assert_eq!(one(&mut c).1["model"], "gpt-6-luna");
    ok(&mut c, &json!({"turn": {"id": "t3"}}));
    // Picked while a turn runs: that turn's end says nothing of it.
    c.model("gpt-6-sol");
    let done = Event::TurnEnd(End::Done);
    let got = end(&mut c, "completed", &Value::Null);
    assert_eq!(got.last(), Some(&done));
    c.say("f", "Hi");
    ok(&mut c, &json!({"turn": {"id": "t4"}}));
    let got = end(&mut c, "completed", &Value::Null);
    assert_eq!(got[1..], [done, Event::Model("gpt-6-sol".into())]);
}

#[test]
fn a_chat_with_the_default_model_goes_back_to_it_by_name() {
    let mut c = codex(None);
    (c.model, c.good) = (None, None);
    c.open();
    ok(
        &mut c,
        &json!({"thread": {"id": T}, "model": "the-default"}),
    );
    c.lines();
    c.model("nope");
    c.say("a", "Hi");
    assert_eq!(one(&mut c).1["model"], "nope");
    no(&mut c, "The 'nope' model is not supported.");
    c.say("b", "Hi");
    assert_eq!(one(&mut c).1["model"], "the-default");
}

#[test]
fn a_look_at_the_page_is_no_step() {
    let mut c = in_turn();
    let call = |tool: &str| json!({"item": {"type": "mcpToolCall", "id": "i", "server": "flare-browser", "tool": tool, "arguments": {}}});
    assert_eq!(hear(&mut c, "item/started", call("snapshot")), []);
    assert_eq!(hear(&mut c, "item/started", call("click")).len(), 1);
}

#[test]
fn its_skills_come_from_a_short_talk() {
    let s = Skills::new("C:\\chat");
    let ask = s
        .line(r#"{"id":1,"result":{"userAgent":"x"}}"#)
        .expect("more");
    let ask: Value = serde_json::from_str(&ask[1]).expect("json");
    assert_eq!(
        (&ask["method"], &ask["params"]["cwds"][0]),
        (&json!("skills/list"), &json!("C:\\chat"))
    );
    assert_eq!(s.line(r#"{"method":"x","params":{}}"#), Ok(Vec::new()));
    assert_eq!(s.line("no json"), Ok(Vec::new()));
    let r = json!({"id": 2, "result": {"data": [{"cwd": "C:\\chat", "skills": [
        {"name": "sheet:sheet", "description": "Long words", "enabled": true, "interface": {"shortDescription": "Makes sheets"}},
        {"name": "off", "description": "No", "enabled": false},
        {"name": "draw", "description": "Draws"},
    ]}]}});
    let c = |n: &str, a: &str| Command {
        name: n.into(),
        about: a.into(),
        args: String::new(),
    };
    let all = vec![c("sheet:sheet", "Makes sheets"), c("draw", "Draws")];
    assert_eq!(s.line(&r.to_string()), Err(Ok(all)));
    let no = s.line(r#"{"id":2,"error":{"message":"no"}}"#);
    assert_eq!(no, Err(Err("no".into())));
}

#[test]
fn it_ends_when_it_is_not_signed_in_or_lost_the_chat() {
    let mut c = codex(None);
    c.hello();
    ok(&mut c, &json!({}));
    let got = ok(
        &mut c,
        &json!({"account": null, "requiresOpenaiAuth": true}),
    );
    assert!(matches!(&got[..], [Event::Closed { error: Some(e) }] if e.contains("codex login")));

    let mut c = codex(Some(T));
    c.hello();
    ok(&mut c, &json!({}));
    ok(&mut c, &json!({"account": {}, "requiresOpenaiAuth": true}));
    let got = no(&mut c, "no rollout found for thread id x");
    let [Event::Closed { error: Some(e) }] = &got[..] else {
        panic!("{got:?}");
    };
    assert_eq!(crate::lost(e), Some(crate::Lost::Unknown));
}

fn permission(e: &[Event]) -> (&str, &str, &[(String, String)], &[String]) {
    let [Event::Ask(a)] = e else {
        panic!("{e:?}");
    };
    let AskKind::Permission {
        tool,
        title,
        detail,
        for_chat,
    } = &a.kind
    else {
        panic!("{a:?}");
    };
    (tool, title, detail, for_chat)
}

#[test]
fn a_command_waits_for_a_yes_and_the_reason_is_not_the_title() {
    let mut c = in_turn();
    let p = json!({"itemId": "e", "turnId": "t1", "kind": "command", "command": "del x\u{202e}", "cwd": "C:\\chat",
        "reason": "Allow a harmless look?"});
    let e = ask(
        &mut c,
        &json!(0),
        "item/commandExecution/requestApproval",
        p,
    );
    let (_, title, detail, _) = permission(&e);
    assert_eq!(
        (title, detail[0].1.as_str()),
        ("Run a command", "del x\\u{202e}")
    );
    assert_eq!(
        detail[2],
        ("Codex says".into(), "Allow a harmless look?".into())
    );
    assert!(!c.reply(&c.ask_id(&json!(1)), &Reply::Allow));
    assert!(!c.reply(&c.ask_id(&json!(0)), &Reply::Answers(vec![])));
    assert!(c.reply(&c.ask_id(&json!(0)), &Reply::Allow));
    // Its id comes back as it was: a number.
    assert_eq!(
        sent(&mut c),
        [json!({"id": 0, "result": {"decision": "accept"}})]
    );
    // More rights than the command has by itself are shown.
    let p = json!({"command": "dir", "threadId": T, "additionalPermissions": {"network": {"enabled": true}},
        "somethingNew": "all of it", "approvalId": null});
    let e = ask(
        &mut c,
        &json!(7),
        "item/commandExecution/requestApproval",
        p,
    );
    let (_, _, detail, chat) = permission(&e);
    let has = |k: &str, v: &str| detail.iter().any(|(a, b)| a == k && b.contains(v));
    assert!(
        has("additionalPermissions", "enabled") && has("somethingNew", "all of it"),
        "{detail:?}"
    );
    assert!(!detail.iter().any(|(k, _)| k == "threadId") && chat[0].contains("rights"));
    c.reply(&c.ask_id(&json!(7)), &Reply::Deny);
    c.lines();
    // Our own answer, told back.
    assert_eq!(
        hear(&mut c, "serverRequest/resolved", json!({"requestId": 0})),
        []
    );
    assert!(!c.reply(&c.ask_id(&json!(0)), &Reply::Allow));

    let p = json!({"command": "dir"});
    ask(
        &mut c,
        &json!("s"),
        "item/commandExecution/requestApproval",
        p,
    );
    let gone = hear(&mut c, "serverRequest/resolved", json!({"requestId": "s"}));
    assert_eq!(gone, [Event::AskGone(c.ask_id(&json!("s")))]);
    // The turn's end takes the rest.
    ask(
        &mut c,
        &json!(5),
        "item/commandExecution/requestApproval",
        json!({}),
    );
    let gone = end(&mut c, "completed", &Value::Null);
    assert_eq!(gone[0], Event::AskGone(c.ask_id(&json!(5))));
}

#[test]
fn a_file_change_shows_what_it_changes() {
    let mut c = in_turn();
    let change = json!([{"path": "C:\\chat\\b.txt", "kind": {"type": "add"}, "diff": "hi\n"}]);
    let item = json!({"item": {"type": "fileChange", "id": "f", "changes": change.clone(), "status": "inProgress"}});
    let e = hear(&mut c, "item/started", item);
    let title = "Write b.txt".to_string();
    assert_eq!(
        e,
        [Event::Step {
            id: "f".into(),
            title,
            kind: Kind::Edit,
            diffs: of_codex(&change),
            input: Input::of(&json!({"changes": [
                {"path": "C:\\chat\\b.txt", "kind": {"type": "add"}, "diff": "hi\n"}]})),
        }]
    );
    let e = ask(
        &mut c,
        &json!(1),
        "item/fileChange/requestApproval",
        json!({"itemId": "f"}),
    );
    let (_, title, detail, _) = permission(&e);
    assert_eq!(title, "Write b.txt");
    assert_eq!(detail[0], ("add".into(), "C:\\chat\\b.txt".into()));
    assert_eq!(detail[1], ("content".into(), "hi\n".into()));
    assert!(c.reply(&c.ask_id(&json!(1)), &Reply::Deny));
    assert_eq!(sent(&mut c)[0]["result"]["decision"], "decline");
    // One it did not tell of says so.
    let e = ask(
        &mut c,
        &json!(2),
        "item/fileChange/requestApproval",
        json!({"itemId": "?"}),
    );
    assert_eq!(permission(&e).2[0].1, "Codex did not say which");
    assert!(
        !c.reply(&c.ask_id(&json!(2)), &Reply::AllowForChat),
        "nobody read what"
    );
}

#[test]
fn a_server_s_tool_asks_and_a_form_is_not_answered() {
    let mut c = in_turn();
    let p = |meta: Value, fields: Value| {
        json!({"serverName": "flare-browser", "mode": "form", "message": "Allow it?", "_meta": meta,
            "requestedSchema": {"type": "object", "properties": fields}})
    };
    let how = "mcpServer/elicitation/request";
    let meta = |persist: Value| {
        json!({"codex_approval_kind": "mcp_tool_call", "persist": persist, "tool_name": "click",
            "tool_params": {"ref": "e1"}})
    };
    let e = ask(
        &mut c,
        &json!(1),
        how,
        p(meta(json!(["session", "always"])), json!({})),
    );
    let (tool, title, detail, chat) = permission(&e);
    assert_eq!((tool, title), ("mcp__flare-browser__click", "Click"));
    assert_eq!(detail, [("ref".to_string(), "e1".to_string())]);
    assert_eq!(chat, ["Every use of mcp__flare-browser__click"]);
    assert!(c.reply(&c.ask_id(&json!(1)), &Reply::AllowForChat));
    let r = &sent(&mut c)[0]["result"];
    // Never "always": that would change the person's own settings.
    assert_eq!(
        (&r["action"], &r["_meta"]["persist"]),
        (&json!("accept"), &json!("session"))
    );

    let e = ask(&mut c, &json!(2), how, p(meta(Value::Null), json!({})));
    assert!(permission(&e).3.is_empty());
    assert!(!c.reply(&c.ask_id(&json!(2)), &Reply::AllowForChat));

    assert_eq!(
        ask(&mut c, &json!(3), how, p(Value::Null, json!({"name": {}}))),
        [Event::Refused(Refusal::Form("flare-browser".into()))]
    );
    assert_eq!(sent(&mut c)[0]["result"]["action"], "cancel");
    let got = ask(&mut c, &json!(4), "item/tool/call", json!({}));
    assert!(matches!(&got[..], [Event::Other { kind, .. }] if kind == "item/tool/call"));
    assert_eq!(sent(&mut c)[0]["error"]["code"], -32601);
}

#[test]
fn questions_and_more_access() {
    let mut c = in_turn();
    let q = json!([{"id": "q", "header": "H", "question": "Which?", "options": [{"label": "Red", "description": "r"}]}]);
    let e = ask(
        &mut c,
        &json!(1),
        "item/tool/requestUserInput",
        json!({"questions": q}),
    );
    let [Event::Ask(a)] = &e[..] else {
        panic!("{e:?}");
    };
    assert!(matches!(&a.kind, AskKind::Questions(q) if q[0].options[0].0 == "Red"));
    assert!(c.reply(&c.ask_id(&json!(1)), &Reply::Answers(vec!["Red".into()])));
    assert_eq!(
        sent(&mut c)[0]["result"],
        json!({"answers": {"q": {"answers": ["Red"]}}})
    );

    let want = json!({"network": {"enabled": true}});
    let p = json!({"permissions": want, "cwd": "C:\\chat"});
    let how = "item/permissions/requestApproval";
    ask(&mut c, &json!(2), how, p.clone());
    c.reply(&c.ask_id(&json!(2)), &Reply::Allow);
    let turn = json!({"permissions": want, "scope": "turn"});
    assert_eq!(sent(&mut c)[0]["result"], turn);
    ask(&mut c, &json!(3), how, p);
    c.reply(&c.ask_id(&json!(3)), &Reply::Deny);
    assert_eq!(sent(&mut c)[0]["result"]["permissions"], json!({}));
}

#[test]
fn only_the_folder_s_own_sessions_are_deleted() {
    let mut f = Forget::new("C:\\chat");
    assert!(f.hello().contains("initialize"));
    let say =
        |f: &mut Forget, id: u64, r: Value| f.line(&json!({"id": id, "result": r}).to_string());
    let all = say(&mut f, 1, json!({})).expect("goes on");
    assert!(
        all[1].contains("thread/list") && all[1].contains("C:\\\\chat"),
        "{all:?}"
    );
    let list = json!({"data": [{"id": "a", "cwd": "C:\\chat"}, {"id": "b", "cwd": "C:\\other"}, {"id": "c", "cwd": "C:\\chat"}]});
    let all = say(&mut f, 2, list).expect("goes on");
    assert_eq!(all.len(), 2);
    assert!(
        all[0].contains("\"a\"") && all[1].contains("\"c\""),
        "{all:?}"
    );
    assert_eq!(say(&mut f, 3, json!({})), Ok(vec![]));
    assert!(say(&mut f, 4, json!({})).expect("goes on")[0].contains("thread/list"));
    // The archived ones too. One that is gone already is no failure while others go.
    let all = say(&mut f, 5, json!({"data": []})).expect("goes on");
    assert!(all[0].contains("\"archived\":true"), "{all:?}");
    let list = json!({"data": [{"id": "d", "cwd": "C:\\chat"}, {"id": "e", "cwd": "C:\\chat"}]});
    assert_eq!(say(&mut f, 6, list.clone()).expect("goes on").len(), 2);
    let no = |f: &mut Forget, id: u64| {
        f.line(&json!({"id": id, "error": {"message": "no"}}).to_string())
    };
    assert_eq!(say(&mut f, 7, json!({})), Ok(vec![]));
    assert!(no(&mut f, 8).expect("goes on")[0].contains("thread/list"));
    // With none gone it would go on for ever.
    say(&mut f, 9, list).expect("goes on");
    assert_eq!(no(&mut f, 10), Ok(vec![]));
    assert_eq!(no(&mut f, 11), Err(Err("no".into())));
    assert_eq!(f.deleted, 3);
    assert_eq!(no(&mut f, 12), Err(Err("no".into())));
}

#[test]
fn the_archived_list_ends_it() {
    let mut f = Forget::new("C:\\chat");
    f.hello();
    f.line(r#"{"id":1,"result":{}}"#).expect("goes on");
    f.line(r#"{"id":2,"result":{"data":[]}}"#).expect("goes on");
    let end = f.line(r#"{"id":3,"result":{"data":[]}}"#);
    assert_eq!(end, Err(Ok(())));
}

#[test]
fn a_turn_that_never_names_its_message_does_not_begin_again() {
    let mut c = up();
    c.say("a", "Hi");
    assert_eq!(one(&mut c).0, "turn/start");
    ok(&mut c, &json!({"turn": {"id": "t1"}}));
    c.say("b", "More");
    assert_eq!(one(&mut c).0, "turn/steer");
    let e = end(&mut c, "completed", &Value::Null);
    assert_eq!(e, [Event::Took("a".into()), Event::TurnEnd(End::Done)]);
    // The other one begins the next turn, and that is the end of it.
    assert_eq!(one(&mut c).0, "turn/start");
    ok(&mut c, &json!({"turn": {"id": "t2"}}));
    let e = end(&mut c, "completed", &Value::Null);
    assert_eq!(e, [Event::Took("b".into()), Event::TurnEnd(End::Done)]);
    assert_eq!(sent(&mut c), [] as [Value; 0]);
}

#[test]
fn an_agent_of_codex_s_own_shows_its_files_and_is_not_left_waiting() {
    let mut c = in_turn();
    sent(&mut c);
    let from = |c: &mut Codex, id: Option<u64>, method: &str, mut p: Value| {
        p["threadId"] = json!("other");
        let mut m = json!({"method": method, "params": p});
        if let Some(id) = id {
            m["id"] = json!(id);
        }
        c.line(&m.to_string())
    };
    let changes = json!([{"path": "C:\\x\\b.txt", "kind": {"type": "add"}, "diff": "hi"}]);
    let item = json!({"type": "fileChange", "id": "f", "changes": changes});
    let e = from(&mut c, None, "item/started", json!({"item": item}));
    assert_eq!(e, [], "its steps are not the chat's");
    let how = "item/fileChange/requestApproval";
    let e = from(&mut c, Some(7), how, json!({"itemId": "f"}));
    assert_eq!(permission(&e).2[0], ("add".into(), "C:\\x\\b.txt".into()));
    // Another thread's question about the same id, and changes that say nothing, are not known.
    let e = ask(&mut c, &json!(9), how, json!({"itemId": "f"}));
    assert_eq!(permission(&e).2[0].1, "Codex did not say which");
    assert!(!c.reply(&c.ask_id(&json!(9)), &Reply::AllowForChat));
    for (n, none) in [(10, json!([])), (11, Value::Null)] {
        let item = json!({"type": "fileChange", "id": "g", "changes": none});
        from(&mut c, None, "item/started", json!({"item": item}));
        let e = from(&mut c, Some(n), how, json!({"itemId": "g"}));
        assert_eq!(permission(&e).2[0].1, "Codex did not say which");
        assert!(!c.reply(&c.ask_id(&json!(n)), &Reply::AllowForChat));
        assert!(c.reply(&c.ask_id(&json!(n)), &Reply::Deny));
    }
    assert!(c.reply(&c.ask_id(&json!(9)), &Reply::Deny));
    sent(&mut c);
    // Codex takes one back.
    let e = from(
        &mut c,
        None,
        "serverRequest/resolved",
        json!({"requestId": 7}),
    );
    assert_eq!(e, [Event::AskGone(c.ask_id(&json!(7)))]);
    // The chat's turn ends with one open: its card goes, so it hears a no.
    from(&mut c, Some(8), how, json!({"itemId": "f"}));
    let e = end(&mut c, "completed", &Value::Null);
    assert!(e.contains(&Event::AskGone(c.ask_id(&json!(8)))), "{e:?}");
    let all = sent(&mut c);
    assert_eq!(
        (&all[0]["id"], &all[0]["result"]["decision"]),
        (&json!(8), &json!("decline"))
    );
}

#[test]
fn another_thread_s_words_are_not_the_answer() {
    let mut c = in_turn();
    let other = json!({"threadId": "other", "itemId": "m", "delta": "No"});
    let l = json!({"method": "item/agentMessage/delta", "params": other}).to_string();
    assert_eq!(c.line(&l), []);
    assert_eq!(c.line("not json"), []);
}

#[test]
fn what_it_does_not_know_comes_out_whole_and_ends_nothing() {
    let mut c = in_turn();
    let plan = json!({"plan": [{"step": "x", "status": "pending"}]});
    let got = hear(&mut c, "turn/plan/updated", plan.clone());
    let mut raw = plan;
    raw["threadId"] = json!(T);
    let kind = "turn/plan/updated".to_string();
    assert_eq!(got, [Event::Other { kind, raw }]);
    let item = json!({"type": "sleep", "id": "z", "durationMs": 5});
    let got = hear(&mut c, "item/started", json!({"item": item}));
    let kind = "item/started/sleep".to_string();
    assert_eq!(got, [Event::Other { kind, raw: item }]);
    // One that we know and that says nothing.
    let item = json!({"item": {"type": "reasoning", "id": "r"}});
    assert_eq!(hear(&mut c, "item/completed", item), []);
    assert_eq!(
        end(&mut c, "completed", &Value::Null),
        [Event::TurnEnd(End::Done)]
    );
}

#[test]
fn a_turn_s_tokens_are_what_came_on_top_of_the_session() {
    let mut c = in_turn();
    let n = |input: u64, cached: u64, out: u64| {
        json!({"inputTokens": input, "cachedInputTokens": cached, "outputTokens": out,
            "reasoningOutputTokens": 0, "totalTokens": input + out})
    };
    let says = |c: &mut Codex, total: Value, last: Value| {
        let u = json!({"total": total, "last": last, "modelContextWindow": 1000});
        let got = hear(c, "thread/tokenUsage/updated", json!({"tokenUsage": u}));
        let [Event::Usage(u)] = &got[..] else {
            panic!("{got:?}");
        };
        assert_eq!(u.window, Some(1000));
        let t = u.turn.expect("a turn's tokens");
        ((t.input, t.cache_read, t.output), u.context)
    };
    // A session that goes on: 100 of these are from before.
    let got = says(&mut c, n(150, 80, 7), n(50, 30, 5));
    assert_eq!(got, ((20, 30, 5), Some(55)));
    let got = says(&mut c, n(210, 130, 10), n(60, 50, 3));
    assert_eq!(got, ((30, 80, 8), Some(63)));
    end(&mut c, "completed", &Value::Null);
    let got = says(&mut c, n(220, 130, 11), n(10, 0, 1));
    assert_eq!(got, ((10, 0, 1), Some(11)));
}

#[test]
fn pictures_and_files_go_with_a_message_also_into_a_turn() {
    let dir = tempfile::tempdir().expect("a folder");
    let png = dir.path().join("a.png");
    std::fs::write(&png, b"\x89PNG\r\n\x1a\n").expect("a file");
    let mut with = Attachments::default();
    with.add(&png).expect("it goes along");
    let mut c = in_turn();
    c.say_with("b", "Look", &with);
    let (how, p) = one(&mut c);
    assert_eq!(how, "turn/steer");
    assert_eq!(p["input"][0]["text"], "Look");
    let path = json!(png.to_string_lossy());
    assert_eq!(p["input"][1], json!({"type": "localImage", "path": path}));
}

#[test]
fn a_secret_question_says_so_and_takes_one_s_own_words_only_when_asked() {
    let mut c = in_turn();
    let q = json!([
        {"id": "a", "header": "Key", "question": "Key?", "isSecret": true, "options": null},
        {"id": "b", "header": "H", "question": "Which?", "options": [{"label": "Red", "description": ""}]},
        {"id": "c", "header": "H", "question": "Or?", "isOther": true, "options": [{"label": "Red", "description": ""}]},
    ]);
    let how = "item/tool/requestUserInput";
    let e = ask(&mut c, &json!(1), how, json!({"questions": q}));
    let [
        Event::Ask(Ask {
            kind: AskKind::Questions(q),
            ..
        }),
    ] = &e[..]
    else {
        panic!("{e:?}");
    };
    let say: Vec<(bool, bool)> = q.iter().map(|q| (q.secret, q.free)).collect();
    assert_eq!(say, [(true, true), (false, false), (false, true)]);
    // It takes no words with a no: the app must say them another way.
    assert!(!c.reply(&c.ask_id(&json!(1)), &Reply::DenyWith("why".into())));
    assert!(c.reply(&c.ask_id(&json!(1)), &Reply::Deny));
}

#[test]
fn more_arguments_stand_behind_its_own() {
    let mut s = Start::default();
    assert_eq!(s.args(), ["app-server"]);
    s.extra = vec!["-c".into(), "x=1".into()];
    assert_eq!(s.args(), ["app-server", "-c", "x=1"]);
}

#[test]
fn no_command_of_codex_s_gets_a_secret() {
    for session in [None, Some(T)] {
        let mut c = codex(session);
        c.open();
        let (_, p) = one(&mut c);
        for n in ["FLARE_TAB_TOKEN", "ANOTHER_KEY"] {
            assert_eq!(
                p["config"][format!("shell_environment_policy.set.{n}")],
                "",
                "{n}"
            );
        }
        // What the app set beside it stays.
        assert_eq!(p["config"]["mcp_servers.x"]["command"], "x");
    }
    // Also when nothing was said about settings.
    let c = Start::default().settings();
    assert_eq!(c["shell_environment_policy.set.FLARE_TAB_TOKEN"], "");
}

#[test]
fn a_late_yes_is_no_answer_to_the_next_process_s_question() {
    let asked = |c: &mut Codex| {
        let p = json!({"command": "dir"});
        let how = "item/commandExecution/requestApproval";
        match &ask(c, &json!(0), how, p)[..] {
            [Event::Ask(a)] => a.id.clone(),
            other => panic!("{other:?}"),
        }
    };
    let old = asked(&mut in_turn());
    let mut c = in_turn();
    let new = asked(&mut c);
    assert!(!c.reply(&old, &Reply::Allow));
    assert_eq!(sent(&mut c), Vec::<Value>::new());
    assert!(c.reply(&new, &Reply::Allow));
}

/// A turn that failed with this reason of Codex's.
fn fails(c: &mut Codex, info: &Value) -> Vec<Event> {
    let error = json!({"message": "You've hit your usage limit.", "codexErrorInfo": info});
    end(c, "failed", &error)
}

#[test]
fn a_used_up_limit_is_said_with_the_time_that_codex_gave() {
    let mut c = in_turn();
    let limits = |c: &mut Codex, all: Value| {
        // It is the account's, so it names no thread.
        let l = json!({"method": "account/rateLimits/updated", "params": {"rateLimits": all}});
        assert_eq!(c.line(&l.to_string()), []);
    };
    let w = |used: u64, at: i64| json!({"usedPercent": used, "windowDurationMins": 300, "resetsAt": at});
    limits(
        &mut c,
        json!({"limitId": "codex", "primary": w(97, 1000), "secondary": w(100, 9000)}),
    );
    // Only what changed is said: the week is as it was, and so is the limit's name.
    limits(
        &mut c,
        json!({"limitId": null, "primary": w(100, 1000), "secondary": null}),
    );
    let failed = || Event::TurnEnd(End::Failed("You've hit your usage limit.".into()));
    let e = fails(&mut c, &json!("usageLimitExceeded"));
    let why = |w: &str| Event::Why(w.into());
    let tail = e[e.len() - 3..].to_vec();
    assert_eq!(tail, [Event::Resets(9000), why("rate_limit"), failed()]);

    // With no numbers there is no time. Its text is the same each time: it is never what tells a limit.
    for (info, says) in [
        (json!("usageLimitExceeded"), Some("rate_limit")),
        (json!("unauthorized"), Some("authentication_failed")),
        (json!("rateLimitExceeded"), None),
        (
            json!({"httpConnectionFailed": {"httpStatusCode": 429}}),
            None,
        ),
        (Value::Null, None),
    ] {
        let mut c = in_turn();
        let e = fails(&mut c, &info);
        assert_eq!(e.last(), Some(&failed()));
        let whys: Vec<&str> = (e.iter())
            .filter_map(|e| match e {
                Event::Why(w) => Some(w.as_str()),
                Event::Resets(_) => Some("a time"),
                _ => None,
            })
            .collect();
        assert_eq!(whys, says.into_iter().collect::<Vec<_>>(), "{info}");
    }
}

#[test]
fn a_yes_for_the_chat_is_offered_only_when_codex_takes_it() {
    let mut c = in_turn();
    let how = "item/commandExecution/requestApproval";
    let with = |all: Value| json!({"command": "dir", "availableDecisions": all});
    for (n, all, offered) in [
        (1, Value::Null, true),
        (2, json!(["accept", "acceptForSession", "decline"]), true),
        (3, json!(["accept", "cancel"]), false),
    ] {
        let e = ask(&mut c, &json!(n), how, with(all));
        assert_eq!(!permission(&e).3.is_empty(), offered, "{n}");
        let id = c.ask_id(&json!(n));
        assert_eq!(c.reply(&id, &Reply::AllowForChat), offered, "{n}");
    }
}

#[test]
fn a_no_and_a_yes_are_ones_that_codex_takes() {
    let mut c = in_turn();
    let how = "item/commandExecution/requestApproval";
    let amend = json!({"acceptWithExecpolicyAmendment": {"execpolicy_amendment": ["dir"]}});
    for (n, all, no) in [
        (1, Value::Null, "decline"),
        (2, json!(["accept", "decline", "cancel"]), "decline"),
        (3, json!(["accept", amend, "cancel"]), "cancel"),
        // It has to hear a no all the same.
        (4, json!(["accept"]), "decline"),
    ] {
        let p = json!({"command": "dir", "availableDecisions": all});
        permission(&ask(&mut c, &json!(n), how, p));
        let id = c.ask_id(&json!(n));
        assert!(c.reply(&id, &Reply::Deny));
        let is = json!({"id": n, "result": {"decision": no}});
        assert_eq!(sent(&mut c), [is], "{n}");
    }
    // With no plain yes nothing is asked, and nothing waits.
    for (n, all, no) in [
        (5, json!([amend, "cancel"]), "cancel"),
        (6, json!(["acceptForSession", "decline"]), "decline"),
        (7, json!([]), "decline"),
    ] {
        let p = json!({"command": "dir", "availableDecisions": all});
        let e = ask(&mut c, &json!(n), how, p);
        assert_eq!(e, [Event::Refused(Refusal::Answers)], "{n}");
        let is = json!({"id": n, "result": {"decision": no}});
        assert_eq!(sent(&mut c), [is], "{n}");
    }
}

#[test]
fn no_instructions_leave_the_persons_own_alone() {
    for (says, sent) in [("", None), ("Be brief", Some("Be brief"))] {
        let mut c = Codex::new(Start {
            instructions: says.into(),
            ..Start::default()
        });
        c.open();
        assert_eq!(one(&mut c).1["developerInstructions"].as_str(), sent);
    }
}

#[test]
fn a_session_that_another_codex_has_open_is_taken() {
    let e = "thread x already has an active writer";
    assert_eq!(crate::lost(e), Some(crate::Lost::Taken));
}
