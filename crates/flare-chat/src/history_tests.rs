//! Made-up lines in the form that Claude Code 2.1.358 writes.
use super::*;
use crate::chat::{Part, State};
use crate::step::Kind;
use serde_json::json;

/// A session's file, line by line.
#[derive(Default)]
struct Session {
    all: String,
    n: u64,
}

impl Session {
    fn raw(&mut self, line: &str) -> &mut Self {
        self.all.push_str(line);
        self.all.push('\n');
        self
    }

    /// A second goes by with each.
    fn add(&mut self, mut m: Value) -> &mut Self {
        self.n += 1;
        let (min, s) = (self.n / 60, self.n % 60);
        m["timestamp"] = format!("2026-12-29T10:{:02}:{s:02}.000Z", min % 60).into();
        if m["uuid"].is_null() {
            m["uuid"] = format!("u{}", self.n).into();
        }
        m["isSidechain"] = m["isSidechain"].as_bool().unwrap_or_default().into();
        self.raw(&m.to_string())
    }

    fn mine(&mut self, id: &str, text: &str) -> &mut Self {
        // A message of the chat itself has no origin.
        self.add(json!({"type": "user", "uuid": id, "promptSource": "sdk", "message": {"role": "user", "content": text}}))
    }

    fn agent(&mut self, block: Value) -> &mut Self {
        self.add(json!({"type": "assistant", "message": {"id": "m", "content": [block]}}))
    }

    fn text(&mut self, t: &str) -> &mut Self {
        self.agent(json!({"type": "text", "text": t}))
    }

    fn step(&mut self, id: &str, tool: &str, input: Value) -> &mut Self {
        self.agent(json!({"type": "tool_use", "id": id, "name": tool, "input": input}))
    }

    fn result(&mut self, id: &str, error: bool, more: Value) -> &mut Self {
        self.add(json!({"type": "user", "toolUseResult": more, "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "is_error": error, "content": "SECRET OUTPUT"}]}}))
    }

    fn stopped(&mut self) -> &mut Self {
        self.add(json!({"type": "user", "message": {"content": [
            {"type": "text", "text": "[Request interrupted by user]"}]}}))
    }

    fn file(&self) -> tempfile::NamedTempFile {
        let f = tempfile::NamedTempFile::new().expect("a file");
        std::fs::write(f.path(), &self.all).expect("its text");
        f
    }

    fn past(&self) -> Past {
        newest(self.file().path()).expect("a past")
    }

    fn items(&self) -> Vec<Item> {
        self.past().items
    }
}

fn me(id: &str, text: &str) -> Item {
    Item::Mine {
        id: id.into(),
        text: text.into(),
        with: Vec::new(),
        unsent: false,
    }
}

fn answer(text: &str, end: End, took: Option<u64>) -> Item {
    let parts = (!text.is_empty()).then(|| Part::Text(text.into()));
    Item::Answer {
        parts: parts.into_iter().collect(),
        end: Some(end),
        took,
    }
}

#[test]
fn a_turn_looks_as_it_did_live() {
    let mut s = Session::default();
    s.mine("a", "Fix it");
    s.agent(json!({"type": "thinking", "thinking": "HIDDEN"}));
    s.text("I look.");
    // Two steps at once: their results come behind both.
    s.step("1", "Read", json!({"file_path": "C:\\x\\notes.txt"}));
    s.step(
        "2",
        "Edit",
        json!({"file_path": "C:\\x\\a.rs", "old_string": "a", "new_string": "b"}),
    );
    s.result("1", false, Value::Null)
        .result("2", true, "Error".into());
    s.text("Done.");
    let items = s.items();
    assert_eq!(items[0], me("a", "Fix it"));

    // The same as a live talk gives it.
    let mut live = Chat::default();
    let mut talk = Claude::default();
    live.tick(0);
    live.sent("a", "Fix it");
    let block = |b: Value| json!({"type": "assistant", "message": {"id": "m", "content": [b]}});
    let lines = [
        json!({"type": "user", "uuid": "a", "isReplay": true, "message": {"content": "Fix it"}}),
        block(json!({"type": "text", "text": "I look."})),
        block(
            json!({"type": "tool_use", "id": "1", "name": "Read", "input": {"file_path": "C:\\x\\notes.txt"}}),
        ),
        block(
            json!({"type": "tool_use", "id": "2", "name": "Edit", "input": {"file_path": "C:\\x\\a.rs", "old_string": "a", "new_string": "b"}}),
        ),
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "1"}]}}),
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "2", "is_error": true}]}}),
        block(json!({"type": "text", "text": "Done."})),
        json!({"type": "result", "subtype": "success", "result": "Done."}),
    ];
    live.tick(7000);
    for l in lines {
        for e in talk.line(&l.to_string()) {
            live.apply(e);
        }
    }
    assert_eq!(items, live.items);
    let Item::Answer { parts, took, .. } = &items[1] else {
        panic!("an answer");
    };
    assert_eq!(*took, Some(7000));
    let Part::Steps(steps) = &parts[1] else {
        panic!("steps");
    };
    assert_eq!((steps[0].kind, steps[0].ok), (Kind::Read, Some(true)));
    assert_eq!((steps[1].diffs.len(), steps[1].ok), (1, Some(false)));
    let all = format!("{items:?}");
    assert!(!all.contains("SECRET") && !all.contains("HIDDEN"));
}

#[test]
fn a_message_said_in_a_turn_and_a_stop_stand_where_they_were() {
    let mut s = Session::default();
    s.mine("a", "One").text("First");
    s.step("1", "Bash", json!({"command": "ls"}));
    s.add(json!({"type": "attachment", "attachment": {"type": "queued_command", "commandMode": "prompt",
        "origin": {"kind": "human"}, "source_uuid": "b", "prompt": "Two"}}));
    // These are not the person's.
    s.add(json!({"type": "attachment", "attachment": {"type": "queued_command", "commandMode": "task-notification",
        "source_uuid": "n", "prompt": "NOT MINE"}}));
    s.add(json!({"type": "user", "isMeta": true, "origin": {"kind": "peer"}, "message": {"content": "NOT MINE"}}));
    s.result("1", false, Value::Null).text("Second").stopped();
    s.add(
        json!({"type": "assistant", "isApiErrorMessage": false, "message": {"model": "<synthetic>",
        "content": [{"type": "text", "text": "No response requested."}]}}),
    );
    let items = s.items();
    assert_eq!(items.len(), 4, "{items:?}");
    assert_eq!((&items[0], &items[2]), (&me("a", "One"), &me("b", "Two")));
    assert!(matches!(
        &items[1],
        Item::Answer {
            end: Some(End::Done),
            took: None,
            ..
        }
    ));
    assert_eq!(items[3], answer("Second", End::Stopped, Some(8000)));
}

#[test]
fn questions_come_with_their_answers_and_a_plan_and_an_error_as_live() {
    let q = json!({"questions": [
        {"question": "Which?", "header": "", "multiSelect": false, "options": [{"label": "Red", "description": ""}]},
        {"question": "How many?", "header": "", "multiSelect": true, "options": []}]});
    let mut s = Session::default();
    s.mine("a", "Ask me")
        .step("q1", "AskUserQuestion", q.clone());
    s.result(
        "q1",
        false,
        json!({"questions": q["questions"], "answers": {"How many?": "One, Two", "Which?": "Red"}}),
    );
    s.text("Good.");
    // One that the person said no to, and one that a stop took away.
    s.mine("b", "Again")
        .step("q2", "AskUserQuestion", q.clone())
        .result("q2", true, "No".into());
    s.text("Then not.");
    s.mine("c", "Again")
        .step("q3", "AskUserQuestion", q)
        .result("q3", true, "No".into());
    s.stopped();
    s.mine("d", "Plan")
        .step("p", "ExitPlanMode", json!({"plan": "First this."}));
    s.result("p", false, json!({"plan": "First this."}))
        .text("I begin.");
    s.mine("e", "More");
    s.add(
        json!({"type": "assistant", "error": "rate_limit", "isApiErrorMessage": true, "message": {
        "model": "<synthetic>", "content": [{"type": "text", "text": "You reached your limit"}]}}),
    );
    let items = s.items();
    let asked = |a: &str, b: &str| {
        Item::Asked(vec![
            ("Which?".into(), a.into()),
            ("How many?".into(), b.into()),
        ])
    };
    assert_eq!(items[1], asked("Red", "One, Two"));
    assert_eq!(items[2], answer("Good.", End::Done, Some(3000)));
    assert_eq!(items[4], asked("", ""));
    assert_eq!(items[7], answer("", End::Stopped, Some(3000)));
    let Item::Answer { parts, .. } = &items[9] else {
        panic!("an answer");
    };
    assert!(
        matches!(&parts[0], Part::Steps(s) if s[0].title == "Show you the plan" && s[0].ok == Some(true))
    );
    let why = "You reached your limit";
    assert_eq!(items[11], answer(why, End::Failed(why.into()), Some(1000)));
    assert_eq!(items.len(), 12);
}

#[test]
fn commands_and_what_wakes_claude_and_files_are_read() {
    let mut s = Session::default();
    s.mine("a", "<command-name>/clear</command-name>\n<command-message>clear</command-message>\n<command-args></command-args>");
    s.mine("b", "<command-message>review</command-message>\n<command-name>/review</command-name>\n<command-args>main</command-args>");
    s.text("Looks good.");
    // Work in the background ended, and Claude went on by itself.
    s.add(json!({"type": "user", "origin": {"kind": "task-notification"}, "message": {"content": "<task-notification>NOT MINE"}}));
    s.text("It is ready.");
    s.add(
        json!({"type": "system", "subtype": "local_command", "commandRun": {"command": "context", "args": ""},
        "content": "<local-command-stdout>\u{1b}[1m42%\u{1b}[22m used</local-command-stdout>"}),
    );
    s.add(json!({"type": "user", "isCompactSummary": true, "message": {"content": "NOT MINE"}}));
    s.mine(
        "c",
        "Look\n\n<attached_files>\nC:\\x\\a.txt\n/tmp/b.md\n</attached_files>",
    );
    s.text("Yes.");
    s.add(
        json!({"type": "user", "uuid": "d", "origin": {"kind": "human"}, "message": {"content": [
        {"type": "image", "source": {"data": "AAAA"}}, {"type": "text", "text": "This"}]}}),
    );
    s.text("I see.");
    let past = s.past();
    let mine: Vec<(&str, usize)> = (past.items.iter())
        .filter_map(|i| match i {
            Item::Mine { text, with, .. } => Some((text.as_str(), with.len())),
            _ => None,
        })
        .collect();
    let all = [
        ("/clear", 0),
        ("/review main", 0),
        ("/context", 0),
        ("Look", 2),
        ("This", 1),
    ];
    assert_eq!(mine, all);
    assert!(matches!(&past.items[7], Item::Mine { with, .. } if with[..] == ["a.txt", "b.md"]));
    let text = format!("{:?}", past.items);
    assert!(!text.contains("NOT MINE") && text.contains("42% used"));
    assert_eq!(past.first.as_deref(), Some("/review main"));
}

#[test]
fn a_turn_with_no_end_is_said_and_nothing_goes_on() {
    let mut s = Session::default();
    s.mine("a", "One").step("1", "Bash", json!({}));
    s.mine("b", "Two").step("2", "Bash", json!({}));
    let past = s.past();
    for n in [1, 3] {
        let Item::Answer { parts, end, .. } = &past.items[n] else {
            panic!("an answer");
        };
        assert_eq!(*end, Some(End::Failed(CUT_OFF.into())));
        assert!(matches!(&parts[0], Part::Steps(s) if s[0].ok == Some(false)));
    }
    // A chat with that in it rests.
    let mut c = Chat::goes_on();
    c.before(past.items, false);
    assert_eq!(c.state(), State::Idle);
}

#[test]
fn a_message_that_was_taken_back_before_an_answer_is_not_there() {
    let mut s = Session::default();
    let mut said = |id: &str, after: &str, text: &str| {
        let message = json!({"role": "user", "content": text});
        s.add(json!({"type": "user", "uuid": id, "parentUuid": after, "message": message}));
    };
    said("a", "root", "Helo");
    said("b", "root", "Hello");
    // Another place in the talk: the process died before it said anything.
    said("c", "b", "Again");
    let items = s.items();
    let end = End::Failed(CUT_OFF.into());
    let took = |n: usize| matches!(&items[n], Item::Answer { end: Some(e), .. } if *e == end);
    assert_eq!(items.len(), 4);
    assert_eq!(
        (&items[0], &items[2]),
        (&me("b", "Hello"), &me("c", "Again"))
    );
    assert!(took(1) && took(3));
}

#[test]
fn a_message_that_was_taken_back_right_before_a_part_is_not_there_either() {
    let mut s = Session::default();
    let mut said = |id: &str, after: &str, text: &str| {
        let message = json!({"role": "user", "content": text});
        s.add(json!({"type": "user", "uuid": id, "parentUuid": after, "message": message}));
    };
    said("a", "root", "Helo");
    said("b", "root", "Hello");
    for n in 1..ITEMS / 2 {
        s.mine(&format!("m{n}"), "Say");
    }
    let f = s.file();
    let new = newest(f.path()).expect("a past");
    assert_eq!(new.items[0], me("b", "Hello"));
    let old = older(&new.before.expect("more")).expect("an older part");
    assert_eq!((old.items, old.before), (Vec::new(), None));
}

#[test]
fn a_line_that_is_not_known_is_passed_over_and_the_file_stays_as_it_is() {
    let mut s = Session::default();
    s.raw("not json").raw("").raw(r#"{"type":"user","uuid":1"#);
    s.raw(r#"{"uuid":"x"}"#).raw(r#"["uuid"]"#).raw(r#""uuid""#);
    s.add(json!({"type": "nova", "message": {"content": 4}}));
    s.add(json!({"type": "user"}))
        .add(json!({"type": "assistant", "message": 3}));
    s.add(json!({"type": "assistant", "isSidechain": true, "message": {"content": [{"type": "text", "text": "Not here"}]}}));
    s.mine("a", "Hi").text("Hello");
    s.raw(&format!(
        r#"{{"type":"big","text":"{}"}}"#,
        "x".repeat(LINE_MAX + 5)
    ));
    s.mine("b", "And").text("Yes");
    // The last line is not whole.
    s.all.push_str(r#"{"type":"assistant","uuid":"z","mess"#);
    let f = s.file();
    let past = newest(f.path()).expect("a past");
    let want = [
        me("a", "Hi"),
        answer("Hello", End::Done, Some(1000)),
        me("b", "And"),
        answer("Yes", End::Done, Some(1000)),
    ];
    assert_eq!(past.items, want);
    assert_eq!(past.before, None);
    assert_eq!(std::fs::read(f.path()).unwrap(), s.all.as_bytes());

    // Nothing in it is known: no items, and none before.
    let f = tempfile::NamedTempFile::new().expect("a file");
    std::fs::write(f.path(), [0xff, 0, 10, 1, 2, 10, 7]).expect("bytes");
    assert_eq!(newest(f.path()).expect("a past"), Past::default());
    assert!(newest(&f.path().join("no")).is_err());
}

#[test]
fn a_long_session_comes_in_parts_that_begin_at_a_message() {
    let mut s = Session::default();
    let all = ITEMS + 30;
    for n in 0..all {
        s.mine(&format!("m{n}"), &format!("Say {n}"))
            .text(&format!("It is {n}"));
    }
    let f = s.file();
    let mut past = newest(f.path()).expect("a past");
    assert_eq!(past.first.as_deref(), Some("Say 0"));
    let mut c = Chat::goes_on();
    let end = c.first();
    let mut parts = 0;
    loop {
        assert!(past.items.len() <= ITEMS && matches!(past.items[0], Item::Mine { .. }));
        parts += 1;
        c.before(past.items, past.before.is_some());
        let Some(before) = past.before else { break };
        past = older(&before).expect("an older part");
    }
    assert_eq!((parts, c.items.len(), c.more), (3, all * 2, false));
    assert_eq!(c.first(), end - all * 2);
    for (n, i) in c.items.iter().step_by(2).enumerate() {
        assert_eq!(*i, me(&format!("m{n}"), &format!("Say {n}")));
    }

    // Written anew meanwhile, and shorter: the place means nothing any more.
    let before = newest(f.path()).unwrap().before.unwrap();
    std::fs::write(f.path(), "{}\n").unwrap();
    assert!(older(&before).is_err());
}

#[test]
fn one_turn_that_is_longer_than_a_part_is_cut_and_goes_on() {
    let mut s = Session::default();
    s.mine("a", "Write");
    let big = "x".repeat(4_000_000);
    for n in 0..10 {
        s.step(
            &n.to_string(),
            "Write",
            json!({"file_path": "a", "content": big}),
        );
        s.result(&n.to_string(), false, Value::Null);
    }
    s.text("Done.");
    let f = s.file();
    let new = newest(f.path()).expect("a past");
    let old = older(new.before.as_ref().expect("more")).expect("an older part");
    assert_eq!(old.before, None);
    let steps = |i: &Item| match i {
        Item::Answer { parts, end, took } => {
            assert_eq!((end, took), (&Some(End::Done), &None));
            crate::chat::steps(parts)
                .filter(|s| s.ok == Some(true))
                .count()
        }
        _ => panic!("an answer"),
    };
    assert_eq!((new.items.len(), old.items.len()), (1, 2));
    assert_eq!(old.items[0], me("a", "Write"));
    assert_eq!(steps(&new.items[0]) + steps(&old.items[1]), 10);
}

#[test]
fn the_file_is_found_in_the_first_folder_that_has_it() {
    let id = "0b6f0f0e-1111-4222-8333-444455556666";
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let dirs = [a.path().to_path_buf(), b.path().to_path_buf()];
    let folder = if cfg!(windows) { "C:\\w" } else { "/w" };
    assert_eq!(find(&dirs, folder, id), None);
    let put = |f: PathBuf| {
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "").unwrap();
        f
    };
    // The folder has another name by now.
    let moved = put(a.path().join("projects/other").join(format!("{id}.jsonl")));
    assert_eq!(find(&dirs, folder, id), Some(moved));
    let own = put(flare_convo::transcript_path_in(&dirs[1], folder, id).unwrap());
    assert_eq!(find(&dirs, folder, id), Some(own));
    assert_eq!(find(&dirs, folder, "../x"), None);
}
