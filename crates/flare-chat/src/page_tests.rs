//! Tests of [`super`]: what the page may ask, what it is told, and the document.

use super::*;
use crate::event::{Event, Usage};
use crate::input::Input;
use crate::step::Kind;

fn theme() -> Theme {
    Theme {
        dark: true,
        tokens: vec![
            ("accent".into(), "#fe8f34".into()),
            ("onAccent".into(), "rgb(11, 11, 15)".into()),
            ("bg".into(), "red".into()),
        ],
        font_px: 14.0,
    }
}

#[test]
fn the_document_has_its_nonce_its_look_and_no_gap_left() {
    let d = document("abc123", &theme());
    assert!(d.starts_with("<!doctype html>"));
    assert!(d.contains("script-src 'nonce-abc123'") && d.contains("<script nonce=\"abc123\">"));
    assert!(d.contains("class=\"dark\""));
    assert!(d.contains("style=\"font-size:16px;--accent:#fe8f34;--onAccent:rgb(11, 11, 15)\""));
    for gap in [
        "__NONCE__",
        "__THEME__",
        "__STYLE__",
        "__FONT__",
        "__CSS__",
        "__JS__",
    ] {
        assert!(!d.contains(gap), "{gap}");
    }
    assert_eq!(d.matches("</script>").count(), 1);
    // A colour that could end the attribute is left out.
    let mut t = theme();
    t.tokens[0].1 = "red\"><script>".into();
    assert!(!document("n", &t).contains("--accent:red"));
}

#[test]
fn the_page_reaches_no_network_and_makes_no_html_of_text() {
    let d = document("n", &theme());
    for bad in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "document.write",
        "eval(",
        "new Function",
        "DOMParser",
        "fetch(",
        "XMLHttpRequest",
        "WebSocket",
        "localStorage",
        "import(",
        "<iframe",
        "@import",
        "src=\"http",
        "url(http",
        "setHTML",
        "createContextualFragment",
        ".href =",
    ] {
        assert!(!d.contains(bad), "{bad}");
    }
    assert!(d.contains("default-src 'none'"));
    // The look is a copy, the name is not ours to show.
    assert!(!d.contains("T3 "));
}

fn got(v: &Value) -> Option<Req> {
    let mut v = v.clone();
    v["chat"] = "7".into();
    let (chat, req) = parse(&v.to_string())?;
    assert_eq!(chat, "7");
    Some(req)
}

#[test]
fn every_message_of_the_contract_is_read() {
    let s = |s: &str| s.to_string();
    let q = |r| Req::Reply(s("q"), r);
    for (m, want) in [
        (json!({"t": "ready"}), Req::Ready),
        (
            json!({"t": "say", "text": "Hi", "files": ["f"]}),
            Req::Say {
                text: s("Hi"),
                files: vec![s("f")],
            },
        ),
        (
            json!({"t": "say", "text": "", "files": ["f"]}),
            Req::Say {
                text: s(""),
                files: vec![s("f")],
            },
        ),
        (json!({"t": "stop"}), Req::Stop),
        (
            json!({"t": "reply", "id": "q", "how": "allow"}),
            q(Reply::Allow),
        ),
        (
            json!({"t": "reply", "id": "q", "how": "allow", "mode": "acceptEdits"}),
            q(Reply::AllowAs(Mode::AcceptEdits)),
        ),
        (
            json!({"t": "reply", "id": "q", "how": "chat"}),
            q(Reply::AllowForChat),
        ),
        (
            json!({"t": "reply", "id": "q", "how": "deny"}),
            q(Reply::Deny),
        ),
        (
            json!({"t": "reply", "id": "q", "how": "deny", "words": "No"}),
            q(Reply::DenyWith(s("No"))),
        ),
        (
            json!({"t": "answers", "id": "q", "answers": [["A", "B"], []]}),
            q(Reply::picks(&[vec![s("A"), s("B")], vec![]])),
        ),
        (json!({"t": "model", "id": "m"}), Req::Model(s("m"))),
        (json!({"t": "mode", "id": "auto"}), Req::Mode(s("auto"))),
        (json!({"t": "draft", "text": ""}), Req::Draft(s(""))),
        (json!({"t": "paste"}), Req::Paste),
        (json!({"t": "drop_file", "id": "f"}), Req::DropFile(s("f"))),
        (json!({"t": "pick_files"}), Req::PickFiles),
        (
            json!({"t": "link", "url": "https://a.b/c"}),
            Req::Link(s("https://a.b/c")),
        ),
        (
            json!({"t": "open", "path": "a.rs", "line": 3}),
            Req::Open {
                path: s("a.rs"),
                line: Some(3),
            },
        ),
        (
            json!({"t": "open", "path": "a.rs", "line": null}),
            Req::Open {
                path: s("a.rs"),
                line: None,
            },
        ),
        (json!({"t": "copy", "text": "x"}), Req::Copy(s("x"))),
        (json!({"t": "older"}), Req::Older),
        (json!({"t": "commands"}), Req::Commands),
        (
            json!({"t": "side", "to": "terminal"}),
            Req::Side(Side::Terminal),
        ),
        (
            json!({"t": "side", "to": "terminal", "stop": true}),
            Req::Side(Side::StopAndGo),
        ),
        (
            json!({"t": "side", "to": "terminal", "cancel": true}),
            Req::Side(Side::Stay),
        ),
        (json!({"t": "changes"}), Req::Changes),
        (
            json!({"t": "key", "code": "KeyT", "mods": ["ctrl", "shift"]}),
            Req::Key {
                code: s("KeyT"),
                mods: Mods {
                    ctrl: true,
                    shift: true,
                    ..Mods::default()
                },
            },
        ),
    ] {
        assert_eq!(got(&m), Some(want), "{m}");
    }
}

#[test]
fn anything_else_is_dropped() {
    let long = |n: usize| "x".repeat(n);
    for m in [
        json!({"t": "run", "text": "x"}),
        json!({"t": 1}),
        json!([]),
        json!({"t": "say", "text": " \n"}),
        json!({"t": "say", "text": long(TEXT_MAX + 1)}),
        json!({"t": "say", "text": "x", "files": [1]}),
        json!({"t": "say", "text": "x", "files": vec!["f"; crate::attach::MAX + 1]}),
        json!({"t": "reply", "id": "q", "how": "yes"}),
        json!({"t": "reply", "how": "allow"}),
        json!({"t": "reply", "id": "q", "how": "allow", "words": "x"}),
        json!({"t": "reply", "id": "q", "how": "chat", "mode": "auto"}),
        json!({"t": "reply", "id": "q", "how": "deny", "words": long(WORDS_MAX + 1)}),
        json!({"t": "reply", "id": "q", "how": "deny", "words": 5}),
        json!({"t": "answers", "id": "q", "answers": vec![json!([]); 21]}),
        json!({"t": "answers", "id": "q", "answers": ["A"]}),
        json!({"t": "link", "url": "javascript:alert(1)"}),
        json!({"t": "link", "url": "file:///c:/x"}),
        json!({"t": "link", "url": "https://"}),
        json!({"t": "link", "url": "https://a.b/ --flag"}),
        json!({"t": "open", "path": "a\nb"}),
        json!({"t": "open", "path": "a", "line": -1}),
        json!({"t": "side", "to": "elsewhere"}),
        json!({"t": "side", "to": "terminal", "stop": true, "cancel": true}),
        json!({"t": "key", "code": "KeyT"}),
        json!({"t": "model", "id": ""}),
    ] {
        assert_eq!(
            parse(&m.to_string()),
            None,
            "{}",
            &m.to_string()[..60.min(m.to_string().len())]
        );
    }
    assert_eq!(parse("not json"), None);
    assert_eq!(
        parse(&json!({"t": "copy", "text": long(MESSAGE_MAX)}).to_string()),
        None
    );
    // 200,000 letters of any kind fit.
    let m = json!({"t": "say", "text": "\u{4e00}".repeat(TEXT_MAX)});
    assert!(parse(&m.to_string()).is_some());
}

fn play(c: &mut Chat, all: Vec<Event>) {
    for e in all {
        c.apply(e);
    }
}

fn step(id: &str) -> Event {
    Event::Step {
        id: id.into(),
        title: "Edit a.rs".into(),
        kind: Kind::Edit,
        input: Input::of(&json!({"file_path": "a.rs", "old_string": "a", "new_string": "b"})),
        diffs: crate::step::of_claude(
            "Edit",
            &json!({"file_path": "a.rs", "old_string": "a", "new_string": "b"}),
        ),
    }
}

fn text(t: &str) -> Event {
    Event::Text(t.into())
}

#[test]
fn only_what_changed_is_sent() {
    let head = Head {
        title: "A".into(),
        ..Head::default()
    };
    let (mut c, mut s) = (Chat::default(), Sent::default());
    s.show("7");
    c.tick(0);
    c.sent("m", "Hi");
    let m = s.news(&c, &head);
    assert_eq!(m.len(), 1);
    assert_eq!(
        (&m[0]["t"], &m[0]["chat"], &m[0]["all"], &m[0]["len"]),
        (&json!("chat"), &json!("7"), &json!(true), &json!(1))
    );
    assert_eq!(
        m[0]["set"],
        json!([[0, {"k": "me", "id": "m", "text": "Hi", "files": [], "waits": true, "unsent": false}]])
    );
    assert_eq!(s.news(&c, &head), [] as [Value; 0]);

    // Taken: the same item, and it no longer waits.
    play(&mut c, vec![Event::Took("m".into())]);
    let m = s.news(&c, &head);
    assert_eq!(
        (m.len(), &m[0]["all"], &m[0]["state"]),
        (1, &json!(false), &json!("working"))
    );
    assert_eq!(m[0]["set"][0][1]["waits"], false);

    play(&mut c, vec![text("One")]);
    let m = s.news(&c, &head);
    assert_eq!(
        (&m[0]["set"][0][0], m[0]["set"].as_array().unwrap().len()),
        (&json!(1), 1)
    );
    // More text is only the text, however long the answer.
    play(&mut c, vec![text(" two"), text(" three")]);
    assert_eq!(
        s.news(&c, &head),
        [json!({"t": "append", "chat": "7", "item": 1, "part": 0, "text": " two three"})]
    );
    // The clock alone sends nothing.
    c.tick(5000);
    assert_eq!(s.news(&c, &head), [] as [Value; 0]);

    // A new part, and what comes after it, in their order. What stands before them is not sent again.
    play(&mut c, vec![step("s"), text("\n\nEnd")]);
    let m = s.news(&c, &head);
    assert_eq!(
        (m.len(), &m[0]["t"], &m[0]["part"]),
        (2, &json!("steps"), &json!(1))
    );
    let one = &m[0]["set"][0];
    assert_eq!(
        (&one[0], &one[1]["kind"], &one[1]["ok"]),
        (&json!(0), &json!("edit"), &Value::Null)
    );
    // The diff says what changes: the raw texts do not come beside it.
    assert_eq!(one[1]["input"], json!([["file_path", "a.rs"]]));
    assert_eq!(
        one[1]["diffs"],
        json!([{"path": "a.rs", "add": 1, "del": 1, "more": false,
            "lines": [["-", null, null, "a"], ["+", null, null, "b"]]}])
    );
    assert_eq!(
        m[1],
        json!({"t": "append", "chat": "7", "item": 1, "part": 2, "text": "End"})
    );
    play(&mut c, vec![text("ing")]);
    assert_eq!(s.news(&c, &head)[0]["part"], 2);

    play(&mut c, vec![Event::TurnEnd(End::Failed("Limit".into()))]);
    let m = s.news(&c, &head);
    let i = &m[0]["set"][0][1];
    assert_eq!(
        (&i["end"], &i["error"], &i["took"]),
        (&json!("failed"), &json!("Limit"), &json!(5000))
    );
    assert_eq!(
        (&m[0]["state"], &m[0]["since"]),
        (&json!("idle"), &Value::Null)
    );

    // Only the head: no item is sent again. Another chat: all of it.
    let head = Head {
        title: "B".into(),
        ..head
    };
    let m = s.news(&c, &head);
    assert_eq!((&m[0]["title"], &m[0]["set"]), (&json!("B"), &json!([])));
    s.show("8");
    assert_eq!(s.news(&c, &head)[0]["all"], true);
}

#[test]
fn what_was_said_before_comes_in_above_and_no_item_changes_its_number() {
    let (mut c, mut s) = (Chat::goes_on(), Sent::default());
    let head = Head {
        loading: true,
        ..Head::default()
    };
    s.show("7");
    let m = &s.news(&c, &head)[0];
    let from = m["from"].as_u64().unwrap();
    assert_eq!(
        (&m["len"], &m["older"], &m["loading"]),
        (&json!(from), &json!(false), &json!(true))
    );
    // The person was faster than the disk.
    c.sent("new", "Now");
    assert_eq!(s.news(&c, &head)[0]["set"][0][0], json!(from));
    let note = |n: usize| Item::Note(n.to_string());
    let mut old: Vec<Item> = (0..ITEMS + 10).map(note).collect();
    // It stands in the file too by now, with what came after it.
    old.push(Item::Mine {
        id: "new".into(),
        text: "Now".into(),
        with: Vec::new(),
        unsent: false,
    });
    old.push(note(0));
    c.before(old, true);
    c.begins = Some("The very first".into());
    let head = Head::default();
    let m = &s.news(&c, &head)[0];
    assert_eq!(
        (&m["from"], &m["older"], &m["set"], &m["title"]),
        (
            &json!(from),
            &json!(true),
            &json!([]),
            &json!("The very first")
        )
    );
    let m = s.older(&c).expect("the newest of them");
    let first = from - ITEMS as u64;
    assert_eq!(
        (&m["from"], &m["set"][0][0], &m["set"][0][1]["text"]),
        (&json!(first), &json!(first), &json!("10"))
    );
    let m = s.older(&c).expect("the others");
    // There is more on the disk.
    assert_eq!(
        (&m["from"], &m["older"]),
        (&json!(first - 10), &json!(true))
    );
    assert_eq!(s.older(&c), None);
    c.before(Vec::new(), false);
    assert_eq!(s.news(&c, &head)[0]["older"], json!(false));
}

#[test]
fn a_long_chat_comes_from_its_end() {
    let (mut c, mut s, head) = (Chat::default(), Sent::default(), Head::default());
    for n in 0..ITEMS * 2 + 50 {
        c.note(&n.to_string());
    }
    s.show("7");
    assert_eq!(s.older(&c), None, "nothing is sent yet");
    let m = &s.news(&c, &head)[0];
    assert_eq!(
        (&m["from"], &m["older"]),
        (&json!(ITEMS + 50), &json!(true))
    );
    assert_eq!(m["set"].as_array().unwrap().len(), ITEMS);
    let m = s.older(&c).unwrap();
    assert_eq!(
        (&m["from"], &m["set"][0][0], &m["all"]),
        (&json!(50), &json!(50), &json!(false))
    );
    c.note("new");
    assert_eq!(s.news(&c, &head)[0]["set"][0][0], json!(ITEMS * 2 + 50));
    let m = s.older(&c).unwrap();
    assert_eq!((&m["from"], &m["older"]), (&json!(0), &json!(false)));
    assert_eq!(m["set"].as_array().unwrap().len(), 50);
    assert_eq!(s.older(&c), None);
    assert_eq!(s.news(&c, &head), [] as [Value; 0]);
}

#[test]
fn the_head_says_what_there_is() {
    let mut c = Chat::default();
    c.mode = Some(Mode::Ask);
    c.usage = Usage {
        context: Some(62_000),
        window: Some(200_000),
        ..Usage::default()
    };
    let head = Head {
        agent: Agent::Codex,
        folder: "f".into(),
        failed: Some("No".into()),
        model: "m".into(),
        models: vec![Model {
            id: "m".into(),
            name: "M".into(),
            about: String::new(),
        }],
        modes: vec![Mode::Ask, Mode::Bypass],
        switch: Switch::Waits,
        plan: vec![("x".into(), Todo::Doing)],
        ..Head::default()
    };
    let mut s = Sent::default();
    s.show("7");
    let m = &s.news(&c, &head)[0];
    for (k, v) in [
        ("agent", json!("codex")),
        ("state", json!("failed")),
        ("error", json!("No")),
        ("mode", json!(Mode::Ask.name())),
        ("switch", json!("waits")),
        ("context", json!({"used": 62_000, "max": 200_000})),
        ("plan", json!({"steps": [{"text": "x", "state": "doing"}]})),
    ] {
        assert_eq!(m[k], v, "{k}");
    }
    assert_eq!(m["modes"][1]["name"], "Full access");
    assert!(head.offers_model("m") && !head.offers_model("n"));
    assert_eq!(
        (
            head.offers_mode(Mode::Bypass.name()),
            head.offers_mode("plan")
        ),
        (Some(Mode::Bypass), None)
    );
    c.usage = Usage::default();
    let m = &s.news(&c, &Head::default())[0];
    assert_eq!(
        (&m["context"], &m["plan"], &m["switch"]),
        (&Value::Null, &Value::Null, &json!("none"))
    );
}

fn offer(id: &str, resolves: &str, name: &str) -> ModelOffer {
    ModelOffer {
        id: id.into(),
        resolves: resolves.into(),
        name: name.into(),
        about: String::new(),
    }
}

/// What the page is told of the model: the row that is on, and the name by the field.
fn model_said(c: &Chat, head: &Head) -> (String, String) {
    let m = rest(c, head);
    let word = |k: &str| m[k].as_str().unwrap().to_string();
    (word("model"), word("model_name"))
}

#[test]
fn the_model_shows_its_good_name_and_its_row_is_marked() {
    let mut c = Chat::default();
    let mut head = Head {
        models: claude_models(),
        ..Head::default()
    };
    let is = |id: &str, name: &str| (id.to_string(), name.to_string());
    assert_eq!(model_said(&c, &head), is("", ""), "nobody said it yet");
    // Before its list came: the alias of its family.
    head.model = "claude-opus-5-6".into();
    assert_eq!(model_said(&c, &head), is("opus", "Opus 5.6"));
    c.pick_model("sonnet");
    assert_eq!(model_said(&c, &head), is("sonnet", "Sonnet"));

    head.set_models(&[
        offer("default", "claude-opus-5-6", "Default (recommended)"),
        offer("opus", "claude-opus-5-6", "Opus"),
        offer("sonnet", "claude-sonnet-5", "Sonnet"),
        offer("claude-nova-6-preview", "", "Something"),
        offer("own", "", "My gateway"),
    ]);
    let names: Vec<&str> = head.models.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Default",
            "Opus 5.6",
            "Sonnet 5",
            "Nova 6 Preview",
            "My gateway"
        ]
    );
    assert_eq!(model_said(&c, &head), is("sonnet", "Sonnet 5"));
    for (pick, name) in [
        ("opus", "Opus 5.6"),
        ("default", "Opus 5.6"),
        ("own", "My gateway"),
        ("claude-nova-6-preview", "Nova 6 Preview"),
    ] {
        c.pick_model(pick);
        assert_eq!(model_said(&c, &head), is(pick, name));
    }
    // Nothing picked: it is the person's own default. One of no row shows its name all the same.
    let c = Chat::default();
    assert_eq!(model_said(&c, &head), is("default", "Opus 5.6"));
    head.model = "claude-lyra-7".into();
    assert_eq!(model_said(&c, &head), is("claude-lyra-7", "Lyra 7"));
}

#[test]
fn a_mode_that_nobody_offered_still_has_its_name() {
    let mut c = Chat::default();
    let head = Head {
        modes: vec![Mode::Ask, Mode::Plan],
        ..Head::default()
    };
    let m = rest(&c, &head);
    assert_eq!(
        (&m["mode"], m["modes"].as_array().unwrap().len()),
        (&json!(""), 2)
    );
    for (mode, name) in [(Mode::Bypass, "Full access"), (Mode::DontAsk, "Never ask")] {
        c.mode = Some(mode.clone());
        let m = rest(&c, &head);
        assert_eq!(m["mode"], mode.name());
        assert_eq!(
            (&m["modes"][2]["id"], &m["modes"][2]["name"]),
            (&json!(mode.name()), &json!(name))
        );
        assert_eq!(
            head.offers_mode(mode.name()),
            None,
            "it is shown, not offered"
        );
    }
    c.mode = Some(Mode::Plan);
    assert_eq!(rest(&c, &head)["modes"].as_array().unwrap().len(), 2);
}

#[test]
fn a_chat_without_a_name_is_called_by_its_first_message() {
    let mut c = Chat::default();
    let mut head = Head::default();
    let title = |c: &Chat, h: &Head| rest(c, h)["title"].as_str().unwrap().to_string();
    assert_eq!(title(&c, &head), "");
    c.sent("a", "  Fix the\n\n chart ");
    c.sent("b", "Another");
    assert_eq!(title(&c, &head), "Fix the chart");
    let mut long = Chat::default();
    long.sent("a", &"word ".repeat(40_000));
    let cut = title(&long, &head);
    assert!(
        cut.chars().count() == 60 && cut.ends_with('\u{2026}'),
        "{cut}"
    );
    head.title = "Mine".into();
    assert_eq!(title(&c, &head), "Mine");
}

#[test]
fn what_was_not_sent_says_so_and_goes_back_to_the_field() {
    let (mut c, mut s, head) = (Chat::default(), Sent::default(), Head::default());
    s.show("7");
    c.sent_with("m", "Hi", vec!["a.png".into()]);
    s.news(&c, &head);
    play(
        &mut c,
        vec![Event::NotTaken("m".into()), Event::TurnEnd(End::Stopped)],
    );
    let m = s.news(&c, &head);
    let i = &m[0]["set"][0][1];
    assert_eq!((&i["waits"], &i["unsent"]), (&json!(false), &json!(true)));
    let want =
        json!({"t": "unsent", "chat": "7", "all": [{"id": "m", "text": "Hi", "files": ["a.png"]}]});
    assert_eq!(unsent("7", &c.take_unsent()), Some(want));
    assert_eq!(unsent("7", &c.take_unsent()), None);
    // It keeps its mark also when it is so old that it comes with `older`.
    for n in 0..ITEMS {
        c.note(&n.to_string());
    }
    s.show("7");
    s.news(&c, &head);
    let m = s.older(&c).expect("the first ones");
    assert_eq!(m["set"][0][1]["unsent"], true);
}

#[test]
fn a_question_stays_with_its_answer_and_no_secret_reaches_the_page() {
    let (mut c, mut s, head) = (Chat::default(), Sent::default(), Head::default());
    s.show("7");
    c.sent("m", "Hi");
    let one = |text: &str, secret| Question {
        text: text.into(),
        secret,
        ..Question::default()
    };
    let q = Ask {
        id: "q".into(),
        kind: AskKind::Questions(vec![one("Which?", false), one("Key?", true)]),
    };
    play(&mut c, vec![Event::Took("m".into()), Event::Ask(q)]);
    s.news(&c, &head);
    c.replied(
        "q",
        &Reply::Answers(vec!["Red".into(), "open sesame".into()]),
    );
    let m = s.news(&c, &head);
    assert_eq!(
        m[0]["set"],
        json!([[1, {"k": "asked", "all": [["Which?", "Red"], ["Key?", "Answered"]]}]])
    );
    assert_eq!(m[0]["asks"], json!([]));
    s.show("7");
    let all = s.news(&c, &head);
    assert!(!json!(all).to_string().contains("sesame"));
}

#[test]
fn the_model_is_the_one_that_is_on() {
    let (mut c, mut s) = (Chat::default(), Sent::default());
    let head = Head {
        model: "first".into(),
        ..Head::default()
    };
    s.show("7");
    let mut now = |c: &Chat| s.news(c, &head).first().map(|m| m["model"].clone());
    assert_eq!(now(&c), Some(json!("first")));
    c.pick_model("other");
    assert_eq!(now(&c), Some(json!("other")));
    let no = crate::Refusal::Model {
        id: "other".into(),
        why: "No".into(),
    };
    play(&mut c, vec![Event::Refused(no)]);
    assert_eq!(now(&c), Some(json!("first")));
}

#[test]
fn the_menu_says_how_far_its_list_is() {
    let mut c = Chat::default();
    let says = |c: &Chat, offers| {
        let mut s = Sent::default();
        s.show("7");
        let head = Head {
            offers,
            ..Head::default()
        };
        s.news(c, &head)[0]["offers"].clone()
    };
    for (offers, want) in [
        (Offers::None, "none"),
        (Offers::Asked, "asked"),
        (Offers::Ready, "ready"),
        (Offers::Failed, "failed"),
    ] {
        assert_eq!(says(&c, offers), want);
    }
    // A tool that runs says its own list, whoever asked.
    let one = crate::Command {
        name: "compact".into(),
        about: String::new(),
        args: String::new(),
    };
    play(&mut c, vec![Event::Commands(vec![one])]);
    assert_eq!(says(&c, Offers::Failed), "ready");
}

#[test]
fn an_answer_must_fit_the_question_that_is_open() {
    let (mut c, mut s) = (Chat::default(), Sent::default());
    let head = Head {
        plan_modes: vec![Mode::Ask, Mode::AcceptEdits],
        ..Head::default()
    };
    let ask = |id: &str, kind| {
        Event::Ask(Ask {
            id: id.into(),
            kind,
        })
    };
    let permission = |for_chat: Vec<String>| AskKind::Permission {
        tool: "Bash".into(),
        title: "Run".into(),
        detail: vec![("command".into(), "ls".into())],
        for_chat,
    };
    let question = Question {
        header: "H".into(),
        text: "T".into(),
        options: vec![("A".into(), "a".into())],
        many: false,
        free: true,
        secret: false,
    };
    c.tick(1000);
    play(
        &mut c,
        vec![
            ask("p", permission(vec!["ls".into()])),
            ask("once", permission(vec![])),
            ask("q", AskKind::Questions(vec![question])),
            ask(
                "l",
                AskKind::Plan {
                    plan: "P".into(),
                    detail: vec![],
                },
            ),
        ],
    );
    s.show("7");
    let m = s.news(&c, &head)[0].clone();
    assert_eq!(m["state"], "needs");
    assert_eq!(
        (&m["asks"][0]["words"], &m["asks"][0]["detail"]),
        (&json!(true), &json!([["command", "ls"]]))
    );
    assert_eq!(m["asks"][2]["questions"][0]["options"], json!([["A", "a"]]));
    assert_eq!(m["asks"][3]["modes"].as_array().unwrap().len(), 2);

    let pick = Reply::picks(&[vec!["A".into()]]);
    c.tick(1000 + HOLD_MS - 1);
    assert!(!head.takes(&c, "p", &Reply::Allow), "too soon");
    // The page shows another chat by now: an answer from this one still counts.
    s.show("8");
    c.tick(1000 + HOLD_MS);
    for (id, reply, ok) in [
        ("p", Reply::Allow, true),
        ("p", Reply::AllowForChat, true),
        ("p", Reply::DenyWith("x".into()), true),
        ("p", Reply::AllowAs(Mode::Auto), false),
        ("p", pick.clone(), false),
        ("once", Reply::AllowForChat, false),
        ("q", pick.clone(), true),
        ("q", Reply::picks(&[]), false),
        ("q", Reply::Allow, false),
        ("l", Reply::Allow, true),
        ("l", Reply::AllowAs(Mode::AcceptEdits), true),
        ("l", Reply::AllowAs(Mode::Bypass), false),
        ("gone", Reply::Allow, false),
    ] {
        assert_eq!(head.takes(&c, id, &reply), ok, "{id} {reply:?}");
    }
    c.answered("p");
    assert!(!head.takes(&c, "p", &Reply::Allow));

    // Codex cannot take words with a no.
    s.show("7");
    let codex = Head {
        agent: Agent::Codex,
        ..head
    };
    let m = s.news(&c, &codex)[0].clone();
    assert_eq!(m["asks"][0]["words"], false);
    assert!(!codex.takes(&c, "once", &Reply::DenyWith("x".into())));
}

#[test]
fn only_what_acts_on_the_window_needs_the_chat_in_front() {
    let is = |m: Value| parse(&m.to_string()).unwrap().1.for_window();
    for m in [
        json!({"t": "say", "chat": "7", "text": "Hi"}),
        json!({"t": "draft", "chat": "7", "text": "H"}),
        json!({"t": "stop", "chat": "7"}),
        json!({"t": "reply", "chat": "7", "id": "p", "how": "deny", "words": "No"}),
        json!({"t": "answers", "chat": "7", "id": "q", "answers": [["A"]]}),
        json!({"t": "model", "chat": "7", "id": "m"}),
        json!({"t": "mode", "chat": "7", "id": "plan"}),
        json!({"t": "drop_file", "chat": "7", "id": "f"}),
        json!({"t": "paste", "chat": "7"}),
    ] {
        assert!(!is(m.clone()), "{m}");
    }
    for m in [
        json!({"t": "key", "chat": "7", "code": "KeyT", "mods": ["ctrl"]}),
        json!({"t": "pick_files", "chat": "7"}),
        json!({"t": "side", "chat": "7", "to": "terminal"}),
        json!({"t": "changes", "chat": "7"}),
    ] {
        assert!(is(m.clone()), "{m}");
    }
}

/// What the page has after the messages `all`: as chat.js puts them together.
fn page(has: &mut Vec<Value>, all: &[Value]) {
    for m in all {
        let at = |k: &str| usize::try_from(m[k].as_u64().unwrap()).unwrap();
        if m["t"] == "chat" {
            has.resize(at("len"), Value::Null);
            for s in m["set"].as_array().unwrap() {
                has[usize::try_from(s[0].as_u64().unwrap()).unwrap()] = s[1].clone();
            }
            continue;
        }
        let (part, parts) = (at("part"), has[at("item")]["parts"].as_array_mut().unwrap());
        assert!(part <= parts.len(), "a part comes after the one before it");
        if m["t"] == "append" {
            if part == parts.len() {
                parts.push(json!({"p": "text", "text": ""}));
            }
            let t = format!(
                "{}{}",
                parts[part]["text"].as_str().unwrap(),
                m["text"].as_str().unwrap()
            );
            parts[part]["text"] = t.into();
        } else {
            if part == parts.len() {
                parts.push(json!({"p": "steps", "steps": []}));
            }
            let steps = parts[part]["steps"].as_array_mut().unwrap();
            for s in m["set"].as_array().unwrap() {
                let k = usize::try_from(s[0].as_u64().unwrap()).unwrap();
                if k == steps.len() {
                    steps.push(s[1].clone());
                } else {
                    steps[k] = s[1].clone();
                }
            }
        }
    }
}

#[test]
fn piece_by_piece_the_page_has_the_same_as_all_at_once() {
    let head = Head::default();
    let done = |id: &str| Event::StepDone {
        id: id.into(),
        ok: true,
    };
    let all = vec![
        Event::Took("m".into()),
        text("One"),
        step("1"),
        step("2"),
        done("2"),
        text("Two"),
        text(" and"),
        done("1"),
        step("3"),
        Event::Took("later".into()),
        text("Three"),
        done("3"),
        Event::TurnEnd(End::Done),
    ];
    // News after each event, and after every second and fifth: more than one thing came between.
    for every in [1, 2, 5] {
        let (mut c, mut s, mut has) = (Chat::default(), Sent::default(), Vec::new());
        s.show("7");
        c.sent("m", "Hi");
        page(&mut has, &s.news(&c, &head));
        c.sent("later", "And this");
        for (n, e) in all.iter().enumerate() {
            c.apply(e.clone());
            if n % every == 0 || n + 1 == all.len() {
                page(&mut has, &s.news(&c, &head));
                let want: Vec<Value> = c
                    .items
                    .iter()
                    .map(|i| item(i, matches!(i, Item::Mine { id, .. } if c.waits(id))))
                    .collect();
                assert_eq!(has, want, "after {n}");
            }
        }
    }
}

#[test]
fn a_step_does_not_send_the_others_again() {
    let (mut c, mut s, head) = (Chat::default(), Sent::default(), Head::default());
    s.show("7");
    c.sent("m", "Hi");
    play(&mut c, vec![Event::Took("m".into())]);
    for n in 0..300 {
        play(&mut c, vec![step(&n.to_string())]);
    }
    s.news(&c, &head);
    play(
        &mut c,
        vec![Event::StepDone {
            id: "7".into(),
            ok: false,
        }],
    );
    let m = s.news(&c, &head);
    assert_eq!(m.len(), 1);
    assert_eq!(m[0]["set"].as_array().unwrap().len(), 1);
    assert_eq!(
        (&m[0]["set"][0][0], &m[0]["set"][0][1]["ok"]),
        (&json!(7), &json!(false))
    );
}
