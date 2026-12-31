//! Answers and sends by a plugin (session bridge phase 3, rules 1444 to 1449): `tabs.answer` presses one digit only for
//! the prompt `tabs.list` gave (its id and its digest), only "Yes" for allow once and never a standing allow;
//! `tabs.send` types one line into Claude's empty prompt box; both take `input`, `tabs` and `sessions`; every outcome
//! is a line in the plugin's actions log. The plugins are real folders, the hub and the dispatcher the real ones, the
//! background pages the fake browser's, and the screens painted into the tabs' fake terminals.

use super::*;

const ASK: &str = "\x1b]777;flare-agent;state=question\x07";
const DONE: &str = "\x1b]777;flare-agent;state=done\x07";
const WORKING: &str = "\x1b]777;flare-agent;state=working\x07";

fn bare_plugin(root: &Path, id: &str, perms: &[&str]) {
    let text = format!(
        r#"{{"id":"{id}","name":"Plugin {id}","version":"1.0.0","protocol":2,"description":"A test plugin.","author":"me","homepage":"https://example.com/{id}","permissions":{perms:?},"background":"bg.html"}}"#
    );
    let to = root.join(id);
    std::fs::create_dir_all(&to).unwrap(); // sync-ok: test code only, never the app
    std::fs::write(to.join("plugin.json"), text).unwrap(); // sync-ok: test code only, never the app
    std::fs::write(to.join("bg.html"), "<p>bg</p>").unwrap(); // sync-ok: test code only, never the app
}

fn paint(rows: &[String]) -> String {
    format!("\x1b[2J\x1b[3J\x1b[H{}", rows.join("\r\n"))
}

fn prompt(command: &str) -> Vec<String> {
    let dashes = "─".repeat(40);
    [
        "● Running it.",
        "",
        &dashes,
        " Bash command",
        "",
        &format!("   {command}"),
        "",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. Yes, and don't ask again for this command in this folder",
        "   3. No, and tell Claude what to do differently (esc)",
        "",
        " Esc to cancel · Tab to amend",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect()
}

fn prompt_box(draft: &str) -> Vec<String> {
    let dashes = "─".repeat(40);
    [
        "● Done.".to_string(),
        String::new(),
        dashes.clone(),
        format!("❯ {draft}"),
        dashes,
    ]
    .to_vec()
}

fn written(f: &Fx, cwd: &str) -> Vec<u8> {
    f.drain_writes();
    f.made_with(cwd)[0].written()
}

fn code_of_reply(v: &Value) -> String {
    v["error"]["code"].as_str().unwrap_or("").to_string()
}

/// The tab's question as the bridge plugin lists it, once it carries a digest.
fn listed_question(f: &Fx, slot: &Slot, n: &mut u64, tab: &str) -> Value {
    let mut q = Value::Null;
    f.pump_until("the listed question", |f| {
        look(f);
        *n += 1;
        let v = bg_call(f, slot, "bridge", *n, "tabs.list", json!({}));
        q = v["result"]["tabs"]
            .as_array()
            .and_then(|a| a.iter().find(|t| t["id"] == tab))
            .map(|t| t["question"].clone())
            .unwrap_or(Value::Null);
        q["digest"].is_string() && q["tool"].is_string()
    });
    q
}

/// The test clock moves past the question watch's settle, and the hub looks at the screens.
fn look(f: &Fx) {
    f.clock.set(f.clock.get() + 300);
    f.ctl.borrow_mut().hub_mut().tick();
    f.pump();
}

/// A call after a short wait, so the per-tab rate (2 a second) never refuses it.
fn spaced_call(f: &Fx, slot: &Slot, id: &str, n: u64, method: &str, params: Value) -> Value {
    std::thread::sleep(Duration::from_millis(550)); // sync-ok: test code only, the rate's bucket refills
    bg_call(f, slot, id, n, method, params)
}

/// Tab `a` shows a Bash permission prompt for `command`, with the hooks' report of it.
fn ask_permission(f: &Fx, w: &World, a: &str, command: &str) {
    let _ = w;
    report(
        f,
        a,
        json!({"kind": "permission", "tool": "Bash", "detail": command}),
    );
    f.say("C:\\a", ASK);
    f.say("C:\\a", &paint(&prompt(command)));
}

/// The agent's hooks report what it is about to ask (`convo.question`), as the dispatcher hands it to the window.
fn report(f: &Fx, tab: &str, params: Value) {
    let q = crate::pending_question::HookQuestion::from_params(&params).expect("a report");
    f.ctl.borrow_mut().hub_mut().on_hook_question(tab, q);
}

fn read_log(file: std::path::PathBuf) -> Vec<Value> {
    std::fs::read_to_string(file) // sync-ok: test code only
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// The bridge plugin's actions log: the answers and sends carried out.
fn log_lines(f: &Fx) -> Vec<Value> {
    read_log(crate::plugin_answer::log_file(
        &f.dir.path().join("plugins-logs"),
        "bridge",
    ))
}

/// A plugin's refused log.
fn refused_lines(f: &Fx, plugin: &str) -> Vec<Value> {
    read_log(crate::plugin_answer::refused_file(
        &f.dir.path().join("plugins-logs"),
        plugin,
    ))
}

/// Rules 1444 to 1446 and 1449.
#[test]
fn an_answer_presses_only_the_plain_yes_of_the_prompt_that_was_listed() {
    let (f, a, _b) = two_tabs();
    let slot = with_fake(&f);
    let w = world(&f, |r| {
        bare_plugin(r, "bridge", &["input", "tabs", "sessions"]);
        bare_plugin(r, "reader", &["tabs", "sessions"]);
    });
    f.ctl
        .borrow_mut()
        .set_plugin_helpers(f.dir.path().join("plugins-logs"), "p".into());
    for id in ["bridge", "reader"] {
        turn(&f, id, true);
        bg_up(&f, &slot, id);
    }
    f.say("C:\\a", TITLE_IDLE);
    f.pump_until("the agent", |f| f.agent_here(&a));
    ask_permission(&f, &w, &a, "echo one");
    let mut n = 100;
    let q = listed_question(&f, &slot, &mut n, &a);
    assert_eq!(q["kind"], "permission");
    assert_eq!(q["answers"], json!(["allow_once", "deny"]));
    let (id, digest) = (q["id"].clone(), q["digest"].clone());
    let base = written(&f, "C:\\a");
    let call = |n: u64, who: &str, p: Value| spaced_call(&f, &slot, who, n, "tabs.answer", p);
    // A plugin without `input`: forbidden.
    let v = call(
        1,
        "reader",
        json!({"tab": a, "id": id, "digest": digest, "kind": "permission", "answer": "allow_once", "tool": "Bash"}),
    );
    assert_eq!(code_of_reply(&v), "forbidden");
    // A standing allow is no answer at all.
    let v = call(
        2,
        "bridge",
        json!({"tab": a, "id": id, "digest": digest, "kind": "permission", "answer": "always", "tool": "Bash"}),
    );
    assert_eq!(code_of_reply(&v), "bad_params");
    // Another digest, another id, another tool, another kind: nothing pressed, each for its own reason.
    for (k, (p, want_code)) in [
        (
            json!({"tab": a, "id": id, "digest": "d0000000000000000", "kind": "permission", "answer": "allow_once", "tool": "Bash"}),
            "not_found",
        ),
        (
            json!({"tab": a, "id": "q0", "digest": digest, "kind": "permission", "answer": "allow_once", "tool": "Bash"}),
            "not_found",
        ),
        (
            json!({"tab": a, "id": id, "digest": digest, "kind": "permission", "answer": "allow_once", "tool": "Edit"}),
            "not_found",
        ),
        (
            json!({"tab": a, "id": id, "digest": digest, "kind": "choice", "index": 1}),
            "bad_params",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let v = call(3 + k as u64, "bridge", p.clone());
        assert_eq!(code_of_reply(&v), want_code, "{p}: {v}");
    }
    assert_eq!(written(&f, "C:\\a"), base, "nothing was pressed");
    // The listed question carries the box's own rows, the text the digest covers.
    let screen: Vec<&str> = q["screen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect();
    assert_eq!(screen.first(), Some(&"Bash command"), "{screen:?}");
    assert!(screen.contains(&"echo one"), "{screen:?}");
    // The right one: "1", the plain Yes, as a key.
    let right = json!({"tab": a, "id": id, "digest": digest, "kind": "permission", "answer": "allow_once", "tool": "Bash"});
    let v = call(10, "bridge", right.clone());
    assert_eq!(v["result"]["key"], 1, "{v}");
    assert_eq!(v["result"]["label"], "Yes");
    let mut want = base.clone();
    want.push(b'1');
    assert_eq!(written(&f, "C:\\a"), want);
    // The same call again while the screen still shows that prompt: answered already, no second digit.
    let v = call(20, "bridge", right.clone());
    assert_eq!(code_of_reply(&v), "not_found", "{v}");
    assert_eq!(written(&f, "C:\\a"), want, "exactly one key for one answer");
    // The next prompt with the same line and tool and no hook between: the old digest no longer fits.
    f.say("C:\\a", &paint(&prompt("rm -rf build")));
    f.pump_until("the new screen read", |f| {
        let h = f.ctl.borrow().handle_of(&a).unwrap();
        flare_agent::live_prompt::live_prompt(&h.question_rows())
            .is_some_and(|p| p.digest != digest.as_str().unwrap())
    });
    look(&f);
    let v = call(
        11,
        "bridge",
        json!({"tab": a, "id": id, "digest": digest, "kind": "permission", "answer": "allow_once", "tool": "Bash"}),
    );
    assert_eq!(code_of_reply(&v), "not_found", "{v}");
    assert_eq!(written(&f, "C:\\a"), want, "the second prompt got nothing");
    // Deny on the new one, as listed now: the "No" row, 3.
    let q = listed_question(&f, &slot, &mut n, &a);
    let v = call(
        12,
        "bridge",
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "permission", "answer": "deny", "tool": "Bash"}),
    );
    assert_eq!(v["result"]["key"], 3, "{v}");
    // The actions log holds the two answers carried out, with the key, the label, the digest and the box's rows.
    let log = log_lines(&f);
    assert_eq!(log.len(), 2, "{log:?}");
    assert!(log.iter().all(|l| l["plugin"] == "bridge"
        && l["action"] == "answer"
        && l["done"] == true
        && l["digest"].is_string()
        && l["screen"].is_array()));
    assert_eq!(
        (log[0]["key"].clone(), log[0]["label"].clone()),
        (json!(1), json!("Yes"))
    );
    assert_eq!(log[1]["key"], 3);
    // Every refusal is in the refused log: the window's and the call thread's (a standing allow). The reader's call
    // is refused by the channel before the method runs, so it has no line.
    f.pump_until("the call thread's refusals logged", |f| {
        refused_lines(f, "bridge").iter().any(|l| {
            l["why"]
                .as_str()
                .is_some_and(|w| w.contains("standing allow"))
        })
    });
    let refused = refused_lines(&f, "bridge");
    assert!(refused.len() >= 6, "{refused:?}");
    assert!(refused.iter().all(|l| l["done"] == false));
    // Switched off between the call and the window: nothing pressed.
    let generation = w.hub.generation("bridge");
    turn(&f, "bridge", false);
    let e = f
        .ctl
        .borrow_mut()
        .ctl_tab_answer(
            "bridge".into(),
            a.clone(),
            q["id"].as_str().unwrap().into(),
            q["digest"].as_str().unwrap().into(),
            crate::plugin_answer::AnswerReq::from_params(
                &json!({"kind": "permission", "answer": "deny", "tool": "Bash"}),
            )
            .unwrap(),
            generation,
        )
        .unwrap_err();
    assert_eq!(e.code, code::UNAUTHORIZED);
    // The agent never answers (rule S3).
    let e = w
        .dispatcher
        .call(&agent_in(&a), Method::TabsAnswer, json!({}))
        .unwrap_err();
    assert_eq!(e.code, code::FORBIDDEN);
}

/// Rule 1802: a message to a Claude that works is typed and entered too (Claude queues it), also with the queue's hint in
/// the box; a draft, or a question that came before the Enter, still stops it.
#[test]
fn a_message_to_a_working_claude_is_queued() {
    let (f, a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| {
        bare_plugin(r, "bridge", &["input", "tabs", "sessions"])
    });
    f.ctl
        .borrow_mut()
        .set_plugin_helpers(f.dir.path().join("plugins-logs"), "p".into());
    turn(&f, "bridge", true);
    bg_up(&f, &slot, "bridge");
    f.say("C:\\a", TITLE_IDLE);
    f.pump_until("the agent", |f| f.agent_here(&a));
    f.say("C:\\a", WORKING);
    f.say("C:\\a", &paint(&prompt_box("")));
    f.pump_until("working", |f| {
        f.ctl.borrow().hub().indicator().working_ids().contains(&a)
    });
    let h = f.ctl.borrow().handle_of(&a).unwrap();
    feed(&h, "\x1b[?2004h");
    let send = |n: u64, text: &str| {
        spaced_call(
            &f,
            &slot,
            "bridge",
            n,
            "tabs.send",
            json!({"tab": a, "text": text}),
        )
    };
    let queued = json!({"typed": true, "enter": true, "queued": true});
    for (n, shown, text) in [
        (1, "", "Hi from outside"),
        (2, "Press up to edit queued messages", "And one more"),
    ] {
        f.say("C:\\a", &paint(&prompt_box(shown)));
        f.pump();
        let v = send(n, text);
        assert_eq!(v["result"], queued, "{v}");
        f.say("C:\\a", &paint(&prompt_box(text)));
        let end = format!("{text}\x1b[201~\r");
        f.pump_until("the Enter", |f| {
            written(f, "C:\\a").ends_with(end.as_bytes())
        });
    }
    // What a prompt would take as a key is not typed while a prompt can come up.
    f.say("C:\\a", &paint(&prompt_box("")));
    f.pump();
    let before = written(&f, "C:\\a");
    for (n, key) in [(5, "1"), (6, " 2 "), (7, "y"), (8, "12"), (9, "?!")] {
        assert_eq!(code_of_reply(&send(n, key)), "busy", "{key:?}");
    }
    assert_eq!(written(&f, "C:\\a"), before);
    // A draft is never joined.
    f.say("C:\\a", &paint(&prompt_box("half a thought")));
    f.pump();
    let before = written(&f, "C:\\a");
    assert_eq!(code_of_reply(&send(3, "hello")), "busy");
    assert_eq!(written(&f, "C:\\a"), before);
    // The turn asks for permission before the Enter: it is not pressed.
    f.say("C:\\a", &paint(&prompt_box("")));
    f.pump();
    let v = send(4, "Push it");
    assert_eq!(v["result"], queued, "{v}");
    report(&f, &a, json!({"kind": "permission", "tool": "Bash"}));
    f.say("C:\\a", ASK);
    f.say("C:\\a", &paint(&prompt("echo hi")));
    f.pump_until("the skipped Enter logged", |f| {
        refused_lines(f, "bridge")
            .iter()
            .any(|l| l["action"] == "send-enter")
    });
    assert!(written(&f, "C:\\a").ends_with(b"\x1b[201~"), "no Enter");
}

/// Claude's prompt box with a suggestion: its first letter under the drawn caret, the rest dim; then the footer.
fn suggestion_box(suggestion: &str, footer: &[&str]) -> Vec<String> {
    let mut rows = prompt_box("");
    let (first, rest) = suggestion.split_at(1);
    rows[3] = format!("❯ \x1b[7m{first}\x1b[27m\x1b[2m{rest}\x1b[0m");
    rows.extend(footer.iter().map(|r| (*r).to_string()));
    rows
}

/// Rules 2040 and 2042: Claude's grey suggestion is no draft, so the message is typed and entered; the running workflow
/// is in the list.
#[test]
fn a_grey_suggestion_takes_a_message() {
    let (f, a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| {
        bare_plugin(r, "bridge", &["input", "tabs", "sessions"])
    });
    f.ctl
        .borrow_mut()
        .set_plugin_helpers(f.dir.path().join("plugins-logs"), "p".into());
    turn(&f, "bridge", true);
    bg_up(&f, &slot, "bridge");
    f.say("C:\\a", TITLE_IDLE);
    f.pump_until("the agent", |f| f.agent_here(&a));
    f.say("C:\\a", DONE);
    f.say(
        "C:\\a",
        &paint(&suggestion_box(
            "try the other one",
            &["  ○ source-sweep  ▬▬▬▭  7/8 · 11m03s · ↓ 687.3k tokens"],
        )),
    );
    f.pump();
    let h = f.ctl.borrow().handle_of(&a).unwrap();
    feed(&h, "\x1b[?2004h");
    let v = spaced_call(&f, &slot, "bridge", 1, "tabs.list", json!({}));
    let tabs = v["result"]["tabs"].as_array().unwrap();
    let of = |id: &str| tabs.iter().find(|t| t["id"] == id).unwrap();
    assert_eq!(
        of(&a)["workflows"],
        json!([{"name": "source-sweep", "done": 7, "total": 8, "time": "11m03s"}])
    );
    assert!(of(&_b).get("workflows").is_none());
    let v = spaced_call(
        &f,
        &slot,
        "bridge",
        2,
        "tabs.send",
        json!({"tab": a, "text": "Run the tests"}),
    );
    assert_eq!(v["result"]["typed"], true, "{v}");
    f.say("C:\\a", &paint(&prompt_box("Run the tests")));
    f.pump_until("the Enter", |f| {
        written(f, "C:\\a").ends_with(b"\x1b[201~\r")
    });
}

/// Rule 2041: a Claude on a linked machine takes a message under the same checks, its screen can be read, and a machine
/// that does not answer gets nothing.
#[test]
fn a_message_goes_to_a_remote_claude() {
    let f = fx_with(Opts {
        saved: vec![("/srv/p", None)],
        saved_remote: vec![0],
        ..Opts::default()
    });
    f.start_restore_and_wait();
    let slot = with_fake(&f);
    let _w = world(&f, |r| {
        bare_plugin(r, "bridge", &["input", "tabs", "sessions"])
    });
    f.ctl
        .borrow_mut()
        .set_plugin_helpers(f.dir.path().join("plugins-logs"), "p".into());
    turn(&f, "bridge", true);
    bg_up(&f, &slot, "bridge");
    let a = f.ids()[0].clone();
    f.pump_until("the remote session", |f| {
        f.ctl
            .borrow()
            .handle_of(&a)
            .is_some_and(|h| h.shell_id().is_some())
    });
    let live = f.ctl.borrow().model().remote_live(&a).unwrap().clone();
    let says = |state: &str| {
        live.set_status(flare_term::remote_pty::HostStatus {
            state: state.into(),
            agent: Some("claude".into()),
            ..Default::default()
        });
        f.ctl.borrow_mut().host_wake();
        f.pump();
    };
    // No Claude there yet: a shell's screen is nobody's to read.
    let h = f.ctl.borrow().handle_of(&a).unwrap();
    feed(&h, "$ secret\r\n");
    let v = bg_call(&f, &slot, "bridge", 20, "session.read", json!({"tab": a}));
    assert!(v["result"].get("screen").is_none(), "{v}");
    says("idle");
    let send = |n: u64, text: &str| {
        spaced_call(
            &f,
            &slot,
            "bridge",
            n,
            "tabs.send",
            json!({"tab": a, "text": text}),
        )
    };
    // A draft there, and a machine that does not answer: nothing typed.
    feed(&h, &paint(&prompt_box("half a thought")));
    assert_eq!(code_of_reply(&send(1, "hello")), "busy");
    feed(&h, &paint(&prompt_box("")));
    live.set_silent(true);
    assert_eq!(code_of_reply(&send(2, "hello")), "unavailable");
    live.set_silent(false);
    assert!(log_lines(&f).is_empty(), "nothing was typed");
    // The empty box: typed, and entered once the box shows the words.
    let v = send(3, "Run the tests");
    assert_eq!(v["result"], json!({"typed": true, "enter": true}), "{v}");
    feed(&h, &paint(&prompt_box("Run the tests")));
    f.pump_until("the Enter", |f| {
        log_lines(f)
            .iter()
            .any(|l| l["action"] == "send-enter" && l["done"] == true)
    });
    // What the tab shows is what a read gives.
    let v = bg_call(&f, &slot, "bridge", 4, "session.read", json!({"tab": a}));
    let rows = v["result"]["screen"].as_array().expect("the screen");
    assert!(rows.iter().any(|r| r == "❯ Run the tests"), "{v}");
    assert!(!rows.iter().any(|r| r == "$ secret"), "{v}");
    // The machine goes silent before the Enter: it is not pressed.
    feed(&h, &paint(&prompt_box("")));
    let v = send(6, "Push it");
    assert_eq!(v["result"]["typed"], true, "{v}");
    feed(&h, &paint(&prompt_box("Push it")));
    live.set_silent(true);
    f.pump_until("the skipped Enter logged", |f| {
        refused_lines(f, "bridge")
            .iter()
            .any(|l| l["action"] == "send-enter")
    });
    live.set_silent(false);
    // The host's word is behind: a prompt on the screen, or a text that could be its key, still stops it.
    feed(&h, &paint(&prompt_box("")));
    assert_eq!(code_of_reply(&send(7, "1")), "busy");
    feed(&h, &paint(&prompt("echo hi")));
    assert_eq!(code_of_reply(&send(8, "hello")), "busy");
    feed(&h, &paint(&prompt_box("")));
    // It asks: no message.
    says("question");
    assert_eq!(code_of_reply(&send(5, "hello")), "busy");
}

/// Rules 1448 and 1449: a message goes only into Claude's empty prompt box of a tab that waits, as one plain line, and
/// its Enter only once the box holds it; a plugin switched off sends nothing.
#[test]
fn a_message_goes_only_to_a_waiting_claude_with_an_empty_box() {
    let (f, a, b) = two_tabs();
    let slot = with_fake(&f);
    let w = world(&f, |r| {
        bare_plugin(r, "bridge", &["input", "tabs", "sessions"])
    });
    f.ctl
        .borrow_mut()
        .set_plugin_helpers(f.dir.path().join("plugins-logs"), "p".into());
    turn(&f, "bridge", true);
    bg_up(&f, &slot, "bridge");
    f.say("C:\\a", TITLE_IDLE);
    f.pump_until("the agent", |f| f.agent_here(&a));
    f.say("C:\\a", DONE);
    f.say("C:\\a", &paint(&prompt_box("")));
    f.pump();
    let h = f.ctl.borrow().handle_of(&a).unwrap();
    feed(&h, "\x1b[?2004h");
    let send = |n: u64, tab: &str, text: &str| {
        spaced_call(
            &f,
            &slot,
            "bridge",
            n,
            "tabs.send",
            json!({"tab": tab, "text": text}),
        )
    };
    // Refused on the worker: commands, control characters, two lines.
    for (k, bad) in ["/permissions", "!rm -rf build", "two\nlines", "esc\u{1b}"]
        .into_iter()
        .enumerate()
    {
        let v = send(1 + k as u64, &a, bad);
        assert_eq!(code_of_reply(&v), "bad_params", "{bad:?}");
    }
    // Tab b has no Claude: refused.
    let v = send(9, &b, "hello");
    assert_eq!(code_of_reply(&v), "bad_params");
    // A draft in the box: busy, nothing typed.
    f.say("C:\\a", &paint(&prompt_box("half a thought")));
    f.pump();
    let before = written(&f, "C:\\a");
    let v = send(10, &a, "Run the tests");
    assert_eq!(code_of_reply(&v), "busy", "{v}");
    assert_eq!(written(&f, "C:\\a"), before);
    // The empty box: typed as a paste; the Enter follows once the box shows the words.
    f.say("C:\\a", &paint(&prompt_box("")));
    f.pump();
    let v = send(11, &a, "Run the tests");
    assert_eq!(v["result"], json!({"typed": true, "enter": true}), "{v}");
    f.say("C:\\a", &paint(&prompt_box("Run the tests")));
    f.pump_until("the Enter", |f| {
        written(f, "C:\\a").ends_with(b"\x1b[201~\r")
    });
    // The box shows other words when the Enter is due: no Enter, and the skip is logged.
    f.say("C:\\a", &paint(&prompt_box("")));
    f.pump();
    let v = send(14, &a, "Push it");
    assert_eq!(v["result"], json!({"typed": true, "enter": true}), "{v}");
    f.say(
        "C:\\a",
        &paint(&prompt_box("Push it and delete the branch")),
    );
    f.pump_until("the skipped Enter logged", |f| {
        refused_lines(f, "bridge")
            .iter()
            .any(|l| l["action"] == "send-enter")
    });
    assert!(
        written(&f, "C:\\a").ends_with(b"\x1b[201~"),
        "the paste has no Enter after it"
    );
    f.say("C:\\a", &paint(&prompt_box("")));
    f.pump();
    // A tab that asks takes no message.
    report(&f, &a, json!({"kind": "permission", "tool": "Bash"}));
    f.say("C:\\a", ASK);
    f.say("C:\\a", &paint(&prompt("echo hi")));
    f.pump_until("the question", |f| {
        f.ctl.borrow().hub().indicator().question_ids().contains(&a)
    });
    let v = send(12, &a, "hello");
    assert_eq!(code_of_reply(&v), "busy");
    // Claude has left: an old empty box still on screen above the shell takes nothing.
    f.agent_exits(&a);
    f.say("C:\\a", "\x1b]0;\x07");
    f.say("C:\\a", &paint(&prompt_box("")));
    f.pump_until("a free", |f| !f.agent_here(&a));
    let before = written(&f, "C:\\a");
    let v = send(13, &a, "hello");
    assert_eq!(code_of_reply(&v), "bad_params", "{v}");
    assert_eq!(written(&f, "C:\\a"), before);
    // Off: the window refuses what was checked while it was on.
    let generation = w.hub.generation("bridge");
    turn(&f, "bridge", false);
    let e = f
        .ctl
        .borrow_mut()
        .ctl_tab_send("bridge".into(), a.clone(), "hello".into(), generation)
        .unwrap_err();
    assert_eq!(e.code, code::UNAUTHORIZED);
    let log = log_lines(&f);
    assert!(
        log.iter()
            .any(|l| l["action"] == "send" && l["done"] == true && l["what"] == "Run the tests")
    );
    assert!(
        log.iter()
            .any(|l| l["action"] == "send-enter" && l["done"] == true),
        "a pressed Enter is logged"
    );
    let refused = refused_lines(&f, "bridge");
    assert!(
        refused
            .iter()
            .any(|l| l["action"] == "send" && l["done"] == false)
    );
    assert!(
        refused
            .iter()
            .any(|l| l["action"] == "send" && l["what"] == "/permissions"),
        "a refusal on the call's thread is logged too: {refused:?}"
    );
}

/// Rule 1800: while Flare types its own command into a tab (a Remote Control tick, a Compact), a plugin's message and
/// its typing are refused, and an Enter that was already on its way is not pressed. A Remote Control panel left up
/// takes no message either.
#[test]
fn a_plugin_never_types_beside_flares_own_command() {
    use crate::claude_sessions::{Pick, RcPick};
    let (f, a, _b) = two_tabs();
    f.ctl.borrow_mut().on_grid_dims(140, 40);
    let slot = with_fake(&f);
    let _w = world(&f, |r| {
        bare_plugin(r, "bridge", &["input", "tabs", "sessions"])
    });
    f.ctl
        .borrow_mut()
        .set_plugin_helpers(f.dir.path().join("plugins-logs"), "p".into());
    turn(&f, "bridge", true);
    bg_up(&f, &slot, "bridge");
    f.say("C:\\a", TITLE_IDLE);
    f.pump_until("the agent", |f| f.agent_here(&a));
    f.say(
        "C:\\a",
        "\x1b]777;flare-agent;state=done;session=5a1d0c2e-1111-4222-8333-94445555a666;rc=0\x07",
    );
    f.say("C:\\a", &paint(&prompt_box("")));
    f.pump_until("Remote Control reads off", |f| {
        f.ctl.borrow().hub().rc_hook(&a).is_some()
            && f.ctl.borrow().claude_facts(&a).prompt_box.as_deref() == Some("")
    });
    let call = |n: u64, method: &str, p: Value| spaced_call(&f, &slot, "bridge", n, method, p);
    // Typing with an Enter, and a tick picked before the Enter is due.
    let v = call(
        1,
        "tabs.input",
        json!({"tab": a, "text": "hi", "enter": true}),
    );
    assert_eq!(v["result"]["typed"], true, "{v}");
    f.ctl
        .borrow_mut()
        .rc_menu_picked(&RcPick::This(a.clone()).path());
    let text = |f: &Fx| String::from_utf8_lossy(&written(f, "C:\\a")).into_owned();
    let after_tick = text(&f);
    assert!(after_tick.ends_with("hi/remote-control"), "{after_tick:?}");
    for _ in 0..80 {
        std::thread::sleep(Duration::from_millis(10)); // sync-ok: test code only, the Enter's worker waits 300 ms
        f.pump();
    }
    assert_eq!(text(&f), after_tick, "the plugin's Enter is not pressed");
    // The tick has typed and waits for its echo: the box still reads empty, and nothing joins the command.
    let send = json!({"tab": a, "text": "Run the tests"});
    let v = call(2, "tabs.send", send.clone());
    assert_eq!(code_of_reply(&v), "busy", "{v}");
    let v = call(3, "tabs.input", json!({"tab": a, "text": "more"}));
    assert_eq!(code_of_reply(&v), "busy", "{v}");
    assert_eq!(text(&f), after_tick);
    // The tick gives up; a Compact's word does the same.
    f.clock.set(f.clock.get() + 60_000);
    f.ctl.borrow_mut().tick();
    f.pump();
    assert!(!f.ctl.borrow().rc_running(&a));
    f.ctl.borrow_mut().session_pick(&a, Pick::CompactTab);
    let after_compact = text(&f);
    assert!(after_compact.ends_with("/compact"), "{after_compact:?}");
    let v = call(4, "tabs.send", send.clone());
    assert_eq!(code_of_reply(&v), "busy", "{v}");
    let v = call(5, "tabs.input", json!({"tab": a, "text": "more"}));
    assert_eq!(code_of_reply(&v), "busy", "{v}");
    f.clock.set(f.clock.get() + 60_000);
    f.ctl.borrow_mut().tick();
    f.pump();
    // A Remote Control panel is up under two rules of a reply, which read as an empty box.
    let mut rows = prompt_box("");
    rows.extend([
        "▔".repeat(40),
        "  Remote Control".to_string(),
        String::new(),
        "  ❯ Back".to_string(),
    ]);
    f.say("C:\\a", &paint(&rows));
    f.pump_until("the panel", |f| {
        let h = f.ctl.borrow().handle_of(&a).unwrap();
        h.screen_rows().iter().any(|r| r == "  ❯ Back")
    });
    let v = call(6, "tabs.send", send.clone());
    assert_eq!(code_of_reply(&v), "busy", "{v}");
    assert_eq!(text(&f), after_compact);
    // Closed: a message goes in again.
    f.say("C:\\a", &paint(&prompt_box("")));
    f.pump();
    let v = call(7, "tabs.send", send);
    assert_eq!(v["result"]["typed"], true, "{v}");
}

fn widget_screen(name: &str) -> Vec<String> {
    let all: Value = serde_json::from_str(include_str!(
        "../../../../../flare-agent/tests/fixtures/question_widget_screens.json"
    ))
    .expect("fixture parses");
    all[name]
        .as_array()
        .expect("array")
        .iter()
        .map(|v| v.as_str().expect("row").to_string())
        .collect()
}

/// Rule 1447: an AskUserQuestion is answered with one of the options its hooks reported, by number or words, and
/// never with Claude Code's own rows.
#[test]
fn a_choice_is_answered_with_a_reported_option_only() {
    let (f, a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| {
        bare_plugin(r, "bridge", &["input", "tabs", "sessions"])
    });
    f.ctl
        .borrow_mut()
        .set_plugin_helpers(f.dir.path().join("plugins-logs"), "p".into());
    turn(&f, "bridge", true);
    bg_up(&f, &slot, "bridge");
    f.say("C:\\a", TITLE_IDLE);
    f.pump_until("the agent", |f| f.agent_here(&a));
    report(
        &f,
        &a,
        json!({"kind": "choice", "questions": [
            {"text": "Pick a colour?", "options": [{"label": "Red"}, {"label": "Blue"}]}]}),
    );
    f.say("C:\\a", ASK);
    f.say("C:\\a", &paint(&widget_screen("run2-01-question-1")));
    let mut n = 100;
    let q = listed_question(&f, &slot, &mut n, &a);
    assert_eq!(q["kind"], "choice");
    assert!(q.get("answers").is_none());
    // Something typed into the tab just now: its screen may be behind, so nothing is pressed.
    let h = f.ctl.borrow().handle_of(&a).unwrap();
    assert!(h.plugin_input(flare_term::handle::PluginInput::Paste("x")));
    let typed = written(&f, "C:\\a");
    let v = bg_call(
        &f,
        &slot,
        "bridge",
        n + 1,
        "tabs.answer",
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "index": 1}),
    );
    assert_eq!(code_of_reply(&v), "busy", "{v}");
    assert_eq!(written(&f, "C:\\a"), typed);
    std::thread::sleep(Duration::from_millis(crate::plugin_answer::ANSWER_QUIET_MS)); // sync-ok: test code only
    let base = written(&f, "C:\\a");
    let v = spaced_call(
        &f,
        &slot,
        "bridge",
        1,
        "tabs.answer",
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "index": 3}),
    );
    assert_eq!(
        code_of_reply(&v),
        "bad_params",
        "Type something. is not an option"
    );
    assert_eq!(written(&f, "C:\\a"), base);
    let v = spaced_call(
        &f,
        &slot,
        "bridge",
        2,
        "tabs.answer",
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "label": "blue"}),
    );
    assert_eq!(v["result"]["key"], 2, "{v}");
    let mut want = base;
    want.push(b'2');
    assert_eq!(written(&f, "C:\\a"), want);
}

const FEATURES: [&str; 4] = [
    "Single choice",
    "Multi select",
    "Free text",
    "Review screen",
];
const Q_COLOR: &str = "Pick a color?";
const Q_FEATURES: &str = "Which bridge features should I test? (pick any)";
const Q_NAME: &str = "What should the test session be called?";

/// A stand-in for Claude Code's AskUserQuestion form (Color, Features with several answers, Name with a typed
/// answer, then the review), driven by the keys Flare writes into the tab, as `form_widget` expects the real one to
/// behave (the derived screens of `form_screens.json`).
#[derive(Default)]
struct FormSim {
    page: usize,
    cursor: usize,
    ticks: [bool; 5],
    typed: String,
    color: Option<String>,
    name: Option<String>,
    done: bool,
    /// Space ticks the row below the cursor: a widget that does not do what Flare expects.
    wrong_space: bool,
    /// Down moves the cursor two rows.
    wrong_down: bool,
    /// The Type something row takes no typing: a key goes to the page (a digit picks an option).
    no_text_entry: bool,
    /// How much of the tab's written bytes the stand-in has read.
    seen: usize,
}

impl FormSim {
    fn row(&self, n: usize, words: &str) -> String {
        let mark = if self.cursor == n { "❯" } else { " " };
        format!("{mark} {n}. {words}")
    }

    fn rows(&self) -> Vec<String> {
        let dashes = "─".repeat(60);
        if self.done {
            return vec![
                "● Thanks.".into(),
                String::new(),
                dashes.clone(),
                "❯ ".into(),
                dashes,
            ];
        }
        let b = |on: bool| if on { "☒" } else { "☐" };
        let mut r = vec![
            "❯ Test the bridge with a small form.".to_string(),
            dashes.clone(),
            format!(
                "←  {} Color  {} Features  {} Name  ✔ Submit  →",
                b(self.color.is_some()),
                b(self.ticks.iter().any(|t| *t)),
                b(self.name.is_some())
            ),
            String::new(),
        ];
        let hint = "Enter to select · Tab/Arrow keys to navigate · Esc to cancel".to_string();
        match self.page {
            0 => {
                r.extend([Q_COLOR.into(), String::new()]);
                r.push(self.row(1, "Red"));
                r.push(self.row(2, "Blue"));
                r.push(self.row(3, "Type something."));
                r.extend([
                    dashes.clone(),
                    self.row(4, "Chat about this"),
                    String::new(),
                    hint,
                ]);
            }
            1 => {
                r.extend([Q_FEATURES.into(), String::new()]);
                for (i, f) in FEATURES.iter().enumerate() {
                    let t = if self.ticks[i] { "[✔]" } else { "[ ]" };
                    r.push(self.row(i + 1, &format!("{t} {f}")));
                }
                let t = if self.ticks[4] { "[✔]" } else { "[ ]" };
                r.push(self.row(5, &format!("{t} Type something")));
                r.push(
                    if self.cursor == 6 {
                        "  ❯ Next"
                    } else {
                        "     Next"
                    }
                    .into(),
                );
                r.extend([
                    dashes.clone(),
                    "  6. Chat about this".into(),
                    String::new(),
                    hint,
                ]);
            }
            2 => {
                r.extend([Q_NAME.into(), String::new()]);
                r.push(self.row(1, "Bridge test"));
                r.push(self.row(2, "Form test"));
                let t = if self.typed.is_empty() {
                    "Type something."
                } else {
                    self.typed.as_str()
                };
                r.push(self.row(3, t));
                r.extend([
                    dashes.clone(),
                    self.row(4, "Chat about this"),
                    String::new(),
                    hint,
                ]);
            }
            _ => {
                r.extend(["Review your answers".into(), String::new()]);
                r.extend([
                    format!(" ● {Q_COLOR}"),
                    format!("   → {}", self.color.clone().unwrap_or_default()),
                ]);
                let picked: Vec<&str> = FEATURES
                    .iter()
                    .zip(self.ticks)
                    .filter(|(_, t)| *t)
                    .map(|(f, _)| *f)
                    .collect();
                r.extend([
                    format!(" ● {Q_FEATURES}"),
                    format!("   → {}", picked.join(", ")),
                ]);
                r.extend([
                    format!(" ● {Q_NAME}"),
                    format!("   → {}", self.name.clone().unwrap_or_default()),
                ]);
                r.extend([
                    String::new(),
                    "Ready to submit your answers?".into(),
                    String::new(),
                ]);
                r.push(self.row(1, "Submit answers"));
                r.push(self.row(2, "Cancel"));
            }
        }
        r
    }

    /// The last row the cursor may reach on this page (Next on Features; Chat about this is never reached).
    fn last(&self) -> usize {
        match self.page {
            1 => 6,
            3 => 2,
            _ => 3,
        }
    }

    fn on_text_row(&self) -> bool {
        self.page == 2 && self.cursor == 3
    }

    /// Applies the bytes written since the last look; true when the screen changed.
    fn take(&mut self, all: &[u8]) -> bool {
        let new = all[self.seen.min(all.len())..].to_vec();
        self.seen = all.len();
        let mut i = 0;
        let mut changed = false;
        while i < new.len() {
            if new[i] == 0x1b && i + 2 < new.len() {
                match new[i + 2] {
                    b'A' => self.cursor = self.cursor.saturating_sub(1).max(1),
                    b'B' => {
                        let step = if self.wrong_down { 2 } else { 1 };
                        self.cursor = (self.cursor + step).min(self.last());
                    }
                    b'C' => {
                        self.page += 1;
                        self.cursor = 1;
                    }
                    _ => {}
                }
                i += 3;
                changed = true;
                continue;
            }
            let b = new[i];
            i += 1;
            changed = true;
            if self.on_text_row() && !self.no_text_entry && b != b'\r' {
                self.typed.push(b as char);
                continue;
            }
            match b {
                b' ' if self.page == 1 && (1..=5).contains(&self.cursor) => {
                    let at = if self.wrong_space {
                        self.cursor
                    } else {
                        self.cursor - 1
                    };
                    self.ticks[at.min(4)] = !self.ticks[at.min(4)];
                }
                b'1'..=b'2' if self.page == 0 => {
                    self.color = Some(["Red", "Blue"][usize::from(b - b'1')].into());
                    self.page = 1;
                    self.cursor = 1;
                }
                b'1'..=b'2' if self.page == 2 => {
                    self.name = Some(["Bridge test", "Form test"][usize::from(b - b'1')].into());
                    self.page = 3;
                    self.cursor = 1;
                }
                b'\r' if self.on_text_row() && !self.typed.is_empty() => {
                    self.name = Some(self.typed.clone());
                    self.page = 3;
                    self.cursor = 1;
                }
                b'\r' if self.page == 3 => self.done = true,
                _ => {}
            }
        }
        changed
    }
}

/// The form's hooks report.
fn form_report() -> Value {
    json!({"kind": "choice", "questions": [
        {"text": Q_COLOR, "options": [{"label": "Red"}, {"label": "Blue"}]},
        {"text": Q_FEATURES, "multi": true, "options": FEATURES.iter().map(|f| json!({"label": f})).collect::<Vec<_>>()},
        {"text": Q_NAME, "options": [{"label": "Bridge test"}, {"label": "Form test"}]},
    ]})
}

/// A tab with Claude asking the form, the bridge plugin on; the stand-in's first page painted.
fn form_tab() -> (Fx, Slot, String, std::cell::RefCell<FormSim>) {
    let (f, a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| {
        bare_plugin(r, "bridge", &["input", "tabs", "sessions"])
    });
    f.ctl
        .borrow_mut()
        .set_plugin_helpers(f.dir.path().join("plugins-logs"), "p".into());
    turn(&f, "bridge", true);
    bg_up(&f, &slot, "bridge");
    f.say("C:\\a", TITLE_IDLE);
    f.pump_until("the agent", |f| f.agent_here(&a));
    report(&f, &a, form_report());
    f.say("C:\\a", ASK);
    let sim = std::cell::RefCell::new(FormSim {
        cursor: 1,
        ..FormSim::default()
    });
    sim.borrow_mut().seen = written(&f, "C:\\a").len();
    f.say("C:\\a", &paint(&sim.borrow().rows()));
    (f, slot, a, sim)
}

/// A `tabs.answer` call while the stand-in answers the keys Flare writes: its reply. Waits out the quiet time after
/// the last key first.
fn form_call(
    f: &Fx,
    slot: &Slot,
    sim: &std::cell::RefCell<FormSim>,
    n: u64,
    params: Value,
) -> Value {
    std::thread::sleep(Duration::from_millis(
        crate::plugin_answer::ANSWER_QUIET_MS + 50,
    )); // sync-ok: test code only
    bg_message(
        f,
        slot,
        "bridge",
        &json!({"t": "call", "id": n, "method": "tabs.answer", "params": params}).to_string(),
    );
    let mut got = None;
    f.pump_until("the form answer's reply", |f| {
        let all = written(f, "C:\\a");
        if sim.borrow_mut().take(&all) {
            f.say("C:\\a", &paint(&sim.borrow().rows()));
        }
        got = bg_posts(slot, "bridge")
            .into_iter()
            .find(|v| v["t"] == "reply" && v["id"] == n);
        got.is_some()
    });
    got.unwrap()
}

/// The question listed now, once it shows `text` (or the review).
fn listed_page(
    f: &Fx,
    slot: &Slot,
    n: &mut u64,
    tab: &str,
    kind: &str,
    text: Option<&str>,
) -> Value {
    listed_where(f, slot, n, tab, |q| {
        q["kind"] == kind && text.is_none_or(|t| q["text"] == t)
    })
}

/// The question listed now, once it has a digest and passes `ok`.
fn listed_where(f: &Fx, slot: &Slot, n: &mut u64, tab: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let mut q = Value::Null;
    f.pump_until("the listed page", |f| {
        look(f);
        *n += 1;
        let v = bg_call(f, slot, "bridge", *n, "tabs.list", json!({}));
        q = v["result"]["tabs"]
            .as_array()
            .and_then(|a| a.iter().find(|t| t["id"] == tab))
            .map(|t| t["question"].clone())
            .unwrap_or(Value::Null);
        q["digest"].is_string() && ok(&q)
    });
    q
}

/// Rules 1500 to 1505: a whole form is answered page by page: one option, several ticks, a typed answer, the review's
/// Submit; each page reported with where it stands in the form, each key checked on screen.
#[test]
fn a_form_is_answered_page_by_page() {
    let (f, slot, a, sim) = form_tab();
    let mut n = 1000;
    let q = listed_page(&f, &slot, &mut n, &a, "choice", Some(Q_COLOR));
    assert_eq!(
        (q["index"].clone(), q["total"].clone()),
        (json!(1), json!(3)),
        "{q}"
    );
    assert_eq!(q["typed_answer"], true);
    let form = q["form"].clone();
    assert!(form.as_str().is_some_and(|k| k.starts_with('f')));
    let labels: Vec<&str> = q["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["Color", "Features", "Name"]);
    let v = form_call(
        &f,
        &slot,
        &sim,
        1,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "label": "Blue"}),
    );
    assert_eq!(v["result"]["key"], 2, "{v}");
    // Features: several answers.
    let q = listed_page(&f, &slot, &mut n, &a, "choice", Some(Q_FEATURES));
    assert_eq!(
        (q["index"].clone(), q["multi"].clone()),
        (json!(2), json!(true)),
        "{q}"
    );
    assert_eq!(q["ticked"], json!([]));
    assert_eq!(q["form"], form, "one form, one key");
    let before = written(&f, "C:\\a").len();
    let v = form_call(
        &f,
        &slot,
        &sim,
        2,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "labels": ["Free text", "single choice"]}),
    );
    assert_eq!(v["result"]["answered"], true, "{v}");
    assert_eq!(v["result"]["picked"], json!(["Single choice", "Free text"]));
    assert_eq!(v["result"]["now"]["text"], Q_NAME);
    assert_eq!(
        &written(&f, "C:\\a")[before..],
        b" \x1b[B\x1b[B \x1b[C",
        "Space, Down, Down, Space, Right"
    );
    assert_eq!(sim.borrow().ticks, [true, false, true, false, false]);
    // Name: a typed answer.
    let q = listed_page(&f, &slot, &mut n, &a, "choice", Some(Q_NAME));
    assert_eq!(
        (q["index"].clone(), q["typed_answer"].clone()),
        (json!(3), json!(true))
    );
    let before = written(&f, "C:\\a").len();
    let v = form_call(
        &f,
        &slot,
        &sim,
        3,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "text": "Dot run one"}),
    );
    assert_eq!(v["result"]["answered"], true, "{v}");
    assert_eq!(
        &written(&f, "C:\\a")[before..],
        b"\x1b[B\x1b[BDot run one\r"
    );
    // The review: the answers listed, the same form; Submit.
    let q = listed_page(&f, &slot, &mut n, &a, "review", None);
    assert_eq!(q["form"], form);
    assert_eq!(q["complete"], true);
    assert_eq!(q["actions"], json!(["submit", "cancel"]));
    assert_eq!(q["review_answers"][1]["answer"], "Single choice, Free text");
    assert_eq!(q["review_answers"][2]["answer"], "Dot run one");
    let v = form_call(
        &f,
        &slot,
        &sim,
        4,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "review", "action": "submit", "form": form}),
    );
    assert_eq!(v["result"]["answered"], true, "{v}");
    assert!(sim.borrow().done);
    // Every form answer is logged whole before its first key, and its end.
    let log = log_lines(&f);
    let started: Vec<&Value> = log
        .iter()
        .filter(|l| l["action"] == "answer" && l["keys"].is_array())
        .collect();
    assert_eq!(started.len(), 3, "{log:?}");
    assert_eq!(
        started[0]["keys"],
        json!(["Space", "Down", "Down", "Space", "Right"])
    );
    assert_eq!(
        log.iter().filter(|l| l["action"] == "answer-done").count(),
        3
    );
}

/// Rules 1501 to 1503 and 1505: refused before any key: a tick on screen not asked for, an option not on screen, a
/// typed answer on a question with several answers, the review of another form, a digit while the cursor is on the
/// Type something row. A widget that does something else than expected stops the plan after that key.
#[test]
fn a_form_answer_is_refused_or_stopped_on_any_mismatch() {
    let (f, slot, a, sim) = form_tab();
    let mut n = 2000;
    // A digit while the cursor stands on the Type something row: it would be typed, so nothing.
    sim.borrow_mut().cursor = 3;
    f.say("C:\\a", &paint(&sim.borrow().rows()));
    let q = listed_page(&f, &slot, &mut n, &a, "choice", Some(Q_COLOR));
    let base = written(&f, "C:\\a");
    let v = form_call(
        &f,
        &slot,
        &sim,
        1,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "index": 1}),
    );
    assert_eq!(code_of_reply(&v), "busy", "{v}");
    assert_eq!(written(&f, "C:\\a"), base);
    // Several answers on a page that takes one: refused.
    let v = form_call(
        &f,
        &slot,
        &sim,
        2,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "labels": ["Red"]}),
    );
    assert_eq!(code_of_reply(&v), "bad_params", "{v}");
    sim.borrow_mut().cursor = 1;
    f.say("C:\\a", &paint(&sim.borrow().rows()));
    let q = listed_page(&f, &slot, &mut n, &a, "choice", Some(Q_COLOR));
    let v = form_call(
        &f,
        &slot,
        &sim,
        3,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "index": 1}),
    );
    assert_eq!(v["result"]["key"], 1, "{v}");
    // Features, with Multi select ticked by someone else.
    sim.borrow_mut().ticks[1] = true;
    f.say("C:\\a", &paint(&sim.borrow().rows()));
    let q = listed_where(&f, &slot, &mut n, &a, |q| {
        q["ticked"] == json!(["Multi select"])
    });
    let base = written(&f, "C:\\a");
    let call = |k: u64, p: Value| {
        let mut full = json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice"});
        for (key, val) in p.as_object().unwrap() {
            full[key] = val.clone();
        }
        form_call(&f, &slot, &sim, k, full)
    };
    for (k, (p, want)) in [
        (json!({"labels": ["Free text"]}), "never unticks"),
        (
            json!({"labels": ["Everything"]}),
            "not one of the question's options",
        ),
        (
            json!({"labels": ["Type something"]}),
            "not one of the question's options",
        ),
        (
            json!({"text": "Something else"}),
            "only for a question that takes one answer",
        ),
        (json!({"index": 1}), "several answers"),
    ]
    .into_iter()
    .enumerate()
    {
        let v = call(10 + k as u64, p.clone());
        assert_eq!(code_of_reply(&v), "bad_params", "{p}: {v}");
        assert!(
            v["error"]["message"].as_str().unwrap().contains(want),
            "{p}: {v}"
        );
    }
    assert_eq!(written(&f, "C:\\a"), base, "nothing was pressed");
    // A widget whose Space ticks another row: the plan stops after that key, nothing more is pressed.
    {
        let mut s = sim.borrow_mut();
        s.ticks[1] = false;
        s.wrong_space = true;
    }
    f.say("C:\\a", &paint(&sim.borrow().rows()));
    let q2 = listed_where(&f, &slot, &mut n, &a, |q| {
        q["text"] == Q_FEATURES && q["ticked"] == json!([])
    });
    let before = written(&f, "C:\\a").len();
    let v = form_call(
        &f,
        &slot,
        &sim,
        20,
        json!({"tab": a, "id": q2["id"], "digest": q2["digest"], "kind": "choice", "labels": ["Single choice", "Review screen"]}),
    );
    assert_eq!(code_of_reply(&v), "not_found", "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("stopped after 1 of"),
        "{v}"
    );
    assert_eq!(&written(&f, "C:\\a")[before..], b" ", "only the first key");
    assert!(
        refused_lines(&f, "bridge")
            .iter()
            .any(|l| l["action"] == "answer-stopped"),
        "the stop is logged"
    );
    assert!(
        log_lines(&f)
            .iter()
            .any(|l| l["action"] == "answer-stopped" && l["pressed"] == 1 && l["done"] == false),
        "and in the actions log, with the keys it pressed"
    );
    // The same listed page again: answered once already.
    let v = form_call(
        &f,
        &slot,
        &sim,
        21,
        json!({"tab": a, "id": q2["id"], "digest": q2["digest"], "kind": "choice", "labels": ["Single choice"]}),
    );
    assert_eq!(code_of_reply(&v), "not_found", "{v}");
    // The review of another form: refused. The review with a question its hooks did not report: refused.
    {
        let mut s = sim.borrow_mut();
        *s = FormSim {
            page: 3,
            cursor: 1,
            ticks: [true, false, false, false, false],
            color: Some("Red".into()),
            name: Some("Run".into()),
            seen: s.seen,
            ..FormSim::default()
        };
    }
    f.say("C:\\a", &paint(&sim.borrow().rows()));
    let r = listed_page(&f, &slot, &mut n, &a, "review", None);
    let base = written(&f, "C:\\a");
    let v = form_call(
        &f,
        &slot,
        &sim,
        30,
        json!({"tab": a, "id": r["id"], "digest": r["digest"], "kind": "review", "action": "submit", "form": "f0000000000000000"}),
    );
    assert_eq!(code_of_reply(&v), "not_found", "{v}");
    report(
        &f,
        &a,
        json!({"kind": "choice", "questions": [{"text": "Something else?", "options": [{"label": "A"}, {"label": "B"}]}]}),
    );
    let v = form_call(
        &f,
        &slot,
        &sim,
        31,
        json!({"tab": a, "id": r["id"], "digest": r["digest"], "kind": "review", "action": "submit", "form": r["form"]}),
    );
    assert!(
        matches!(code_of_reply(&v).as_str(), "not_found"),
        "a mixed report gives no questions, so the review is not ours: {v}"
    );
    assert_eq!(
        written(&f, "C:\\a"),
        base,
        "nothing was pressed on the review"
    );
    // While a form answer runs in the tab, no other answer or input of a plugin goes in.
    let rows = f.ctl.borrow().handle_of(&a).unwrap().question_rows();
    let screen = flare_agent::form_widget::read_form(&rows).expect("the review");
    let plan = flare_agent::form_widget::plan_review(
        &screen,
        flare_agent::form_widget::ReviewAction::Cancel,
    )
    .unwrap();
    let generation = bridge_generation(&f);
    {
        let mut c = f.ctl.borrow_mut();
        let m = c.mods.as_mut().unwrap();
        m.form_runs.insert(
            a.clone(),
            crate::plugin_answer::FormRun {
                run: 99,
                plugin: "bridge".into(),
                generation,
                what: "test".into(),
                digest: "d".into(),
                plan,
                next: 0,
                waits: 0,
                last_key: std::time::Instant::now(),
                deadline: std::time::Instant::now() + Duration::from_secs(30),
                far: None,
            },
        );
    }
    let e = f
        .ctl
        .borrow_mut()
        .ctl_tab_input("bridge".into(), a.clone(), "x".into(), false, generation)
        .unwrap_err();
    assert_eq!(e.code, code::BUSY);
    // The Enter a plugin's earlier `tabs.input` asked for is not pressed either.
    f.ctl.borrow_mut().plugin_enter("bridge", &a, generation);
    assert_eq!(written(&f, "C:\\a"), base, "no scheduled Enter");
    let v = form_call(
        &f,
        &slot,
        &sim,
        40,
        json!({"tab": a, "id": r["id"], "digest": r["digest"], "kind": "review", "action": "cancel", "form": r["form"]}),
    );
    assert_eq!(code_of_reply(&v), "busy", "{v}");
    assert_eq!(written(&f, "C:\\a"), base);
}

/// The bridge plugin's generation now.
fn bridge_generation(f: &Fx) -> u64 {
    f.ctl
        .borrow()
        .mods
        .as_ref()
        .map_or(0, |m| m.hub().generation("bridge"))
}

/// Rule 1502: a typed answer whose cursor does not land where the plan expects (Down moves two rows) stops after that
/// key: no word of the text is typed into any row.
#[test]
fn a_typed_answer_stops_when_the_cursor_misses_its_row() {
    let (f, slot, a, sim) = form_tab();
    {
        let mut s = sim.borrow_mut();
        s.page = 2;
        s.cursor = 1;
        s.color = Some("Blue".into());
        s.ticks[0] = true;
        s.wrong_down = true;
    }
    f.say("C:\\a", &paint(&sim.borrow().rows()));
    let mut n = 3000;
    let q = listed_page(&f, &slot, &mut n, &a, "choice", Some(Q_NAME));
    assert_eq!(q["typed_answer"], true);
    let before = written(&f, "C:\\a").len();
    let v = form_call(
        &f,
        &slot,
        &sim,
        1,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "text": "Dot run one"}),
    );
    assert_eq!(code_of_reply(&v), "not_found", "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("stopped after 1 of 5"),
        "{v}"
    );
    assert_eq!(
        &written(&f, "C:\\a")[before..],
        b"\x1b[B",
        "only the first Down"
    );
    assert!(sim.borrow().typed.is_empty(), "nothing was typed");
    assert_eq!(sim.borrow().name, None);
}

/// A permission box as Claude Code draws it, under whatever was printed above.
fn permission_box_rows() -> Vec<String> {
    [
        "╭──────────────────────────────────────────╮",
        "│ Bash command                             │",
        "│   rm -rf build                           │",
        "│ Do you want to proceed?                  │",
        "│ ❯ 1. Yes                                 │",
        "│   2. Yes, and don't ask again            │",
        "│   3. No                                  │",
        "╰──────────────────────────────────────────╯",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect()
}

/// A run of the form answer `plan`, put in the tab as if its first key was pressed `ago` before now.
fn insert_run(
    f: &Fx,
    tab: &str,
    plan: flare_agent::form_widget::FormPlan,
    ago: Duration,
    left: Duration,
) {
    let generation = bridge_generation(f);
    let mut c = f.ctl.borrow_mut();
    let m = c.mods.as_mut().unwrap();
    let now = std::time::Instant::now();
    m.form_runs.insert(
        tab.to_string(),
        crate::plugin_answer::FormRun {
            run: 77,
            plugin: "bridge".into(),
            generation,
            what: "test run".into(),
            digest: "d".into(),
            plan,
            next: 0,
            waits: 0,
            last_key: now - ago,
            deadline: now + left,
            far: None,
        },
    );
}

/// Rules 1447 and 1507: rows that look like a form page with a live permission box under them get no key of any form
/// answer (a digit, a typed answer, ticks): the question is not the lowest thing on screen, so nothing is written.
#[test]
fn a_form_frame_over_a_permission_box_gets_no_key() {
    let (f, slot, a, sim) = form_tab();
    let mut n = 4000;
    let color = listed_page(&f, &slot, &mut n, &a, "choice", Some(Q_COLOR));
    let mut rows = sim.borrow().rows();
    rows.extend(permission_box_rows());
    f.say("C:\\a", &paint(&rows));
    look(&f);
    let base = written(&f, "C:\\a");
    for (k, p) in [
        json!({"index": 2}),
        json!({"label": "Blue"}),
        json!({"text": "Dot run one"}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut full =
            json!({"tab": a, "id": color["id"], "digest": color["digest"], "kind": "choice"});
        for (key, val) in p.as_object().unwrap() {
            full[key] = val.clone();
        }
        let v = form_call(&f, &slot, &sim, 1 + k as u64, full);
        assert!(v["error"].is_object(), "{p}: {v}");
    }
    assert_eq!(written(&f, "C:\\a"), base, "no key on the colour page");
    // The Features page (several answers) with the box under it.
    {
        let mut s = sim.borrow_mut();
        s.page = 1;
        s.cursor = 1;
        s.color = Some("Blue".into());
    }
    f.say("C:\\a", &paint(&sim.borrow().rows()));
    let feats = listed_page(&f, &slot, &mut n, &a, "choice", Some(Q_FEATURES));
    let mut rows = sim.borrow().rows();
    rows.extend(permission_box_rows());
    f.say("C:\\a", &paint(&rows));
    look(&f);
    let base = written(&f, "C:\\a");
    let v = form_call(
        &f,
        &slot,
        &sim,
        10,
        json!({"tab": a, "id": feats["id"], "digest": feats["digest"], "kind": "choice", "labels": ["Free text"]}),
    );
    assert!(v["error"].is_object(), "{v}");
    assert_eq!(written(&f, "C:\\a"), base, "no key on the features page");
    // The rows read as no question and no form: the live prompt is the permission box, if any.
    let rows = f.ctl.borrow().handle_of(&a).unwrap().question_rows();
    assert_eq!(flare_agent::form_widget::read_form(&rows), None);
    assert!(
        flare_agent::live_prompt::live_prompt(&rows)
            .is_none_or(|p| p.kind != flare_agent::live_prompt::PromptKind::Choice)
    );
}

/// Rule 1509: a typed answer whose row takes no typing stops after its first character (never a digit), and a text
/// that starts with a digit or a space is refused before any key.
#[test]
fn a_typed_answer_stops_when_the_row_takes_no_text() {
    let (f, slot, a, sim) = form_tab();
    {
        let mut s = sim.borrow_mut();
        s.page = 2;
        s.cursor = 1;
        s.color = Some("Blue".into());
        s.ticks[0] = true;
        s.no_text_entry = true;
    }
    f.say("C:\\a", &paint(&sim.borrow().rows()));
    let mut n = 5000;
    let q = listed_page(&f, &slot, &mut n, &a, "choice", Some(Q_NAME));
    let base = written(&f, "C:\\a");
    for (k, text) in ["1 run", " Dot"].into_iter().enumerate() {
        let v = form_call(
            &f,
            &slot,
            &sim,
            1 + k as u64,
            json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "text": text}),
        );
        assert_eq!(code_of_reply(&v), "bad_params", "{text:?}: {v}");
    }
    assert_eq!(written(&f, "C:\\a"), base, "nothing was pressed");
    let v = form_call(
        &f,
        &slot,
        &sim,
        3,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "text": "Dot 2"}),
    );
    assert_eq!(code_of_reply(&v), "not_found", "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("stopped after 3 of 5"),
        "{v}"
    );
    assert_eq!(
        &written(&f, "C:\\a")[base.len()..],
        b"\x1b[B\x1b[BD",
        "only the first character"
    );
    assert_eq!(sim.borrow().name, None, "no option was picked");
    assert!(
        log_lines(&f)
            .iter()
            .any(|l| l["action"] == "answer-stopped" && l["pressed"] == 3),
        "the stop is logged with the keys pressed"
    );
}

/// Rules 1505 and 1511: a run stops, logged with the keys it pressed, when someone else typed into the tab after its
/// last key, when its time is up, and when the screen never shows its key's result; a run nobody steps any more is
/// swept out and logged at the next answer, send or input.
#[test]
fn a_form_run_stops_on_typing_time_and_waits() {
    let (f, slot, a, sim) = form_tab();
    {
        let mut s = sim.borrow_mut();
        s.page = 3;
        s.cursor = 1;
        s.color = Some("Red".into());
        s.ticks[0] = true;
        s.name = Some("Run".into());
    }
    f.say("C:\\a", &paint(&sim.borrow().rows()));
    let mut n = 6000;
    listed_page(&f, &slot, &mut n, &a, "review", None);
    let review = || {
        let rows = f.ctl.borrow().handle_of(&a).unwrap().question_rows();
        let s = flare_agent::form_widget::read_form(&rows).expect("the review");
        flare_agent::form_widget::plan_review(&s, flare_agent::form_widget::ReviewAction::Cancel)
            .unwrap()
    };
    let step = |why: &str| {
        let e = f
            .ctl
            .borrow_mut()
            .ctl_tab_answer_step("bridge".into(), a.clone(), 77)
            .unwrap_err();
        assert!(e.message.contains(why), "{}", e.message);
        assert!(e.message.contains("stopped after 1 of 2"), "{}", e.message);
    };
    // Someone else typed after the run's last key.
    insert_run(
        &f,
        &a,
        review(),
        Duration::from_secs(5),
        Duration::from_secs(30),
    );
    assert!(
        f.ctl
            .borrow()
            .handle_of(&a)
            .unwrap()
            .plugin_input(flare_term::handle::PluginInput::Paste("x"))
    );
    step("someone else typed");
    // Its time is up.
    insert_run(&f, &a, review(), Duration::ZERO, Duration::ZERO);
    std::thread::sleep(Duration::from_millis(5)); // sync-ok: test code only
    step("took too long");
    // The screen never shows the Down's result: it waits, then stops.
    insert_run(&f, &a, review(), Duration::ZERO, Duration::from_secs(30));
    for _ in 0..crate::plugin_answer::FORM_WAITS {
        let v = f
            .ctl
            .borrow_mut()
            .ctl_tab_answer_step("bridge".into(), a.clone(), 77)
            .unwrap();
        assert_eq!(v["running"], 77);
    }
    step("did not show the result of key 1");
    let stopped = log_lines(&f)
        .iter()
        .filter(|l| l["action"] == "answer-stopped" && l["pressed"] == 1)
        .count();
    assert_eq!(stopped, 3, "each stop is in the actions log");
    // A run past its time that nobody steps: the next input sweeps it out, logged.
    insert_run(&f, &a, review(), Duration::ZERO, Duration::ZERO);
    std::thread::sleep(Duration::from_millis(5)); // sync-ok: test code only
    let generation = bridge_generation(&f);
    let _ =
        f.ctl
            .borrow_mut()
            .ctl_tab_input("bridge".into(), a.clone(), "y".into(), false, generation);
    assert!(f.ctl.borrow().mods.as_ref().unwrap().form_runs.is_empty());
    assert_eq!(
        log_lines(&f)
            .iter()
            .filter(|l| l["action"] == "answer-stopped")
            .count(),
        4,
        "the swept run is logged"
    );
    // A plugin turned off takes its run with it, logged.
    insert_run(&f, &a, review(), Duration::ZERO, Duration::from_secs(30));
    f.ctl.borrow_mut().sessions_plugin_off("bridge");
    assert!(f.ctl.borrow().mods.as_ref().unwrap().form_runs.is_empty());
    assert_eq!(
        log_lines(&f)
            .iter()
            .filter(|l| l["action"] == "answer-stopped")
            .count(),
        5
    );
}

/// Rule 1510: the last key's result is read positively. A form page that does not read (its options out of order) is
/// no proof the form is over, though it has two rules like a prompt box: the run waits, then stops with "result
/// unknown". Claude's prompt box up is done.
#[test]
fn the_last_key_is_done_only_when_the_form_is_known_gone() {
    let (f, slot, a, sim) = form_tab();
    {
        let mut s = sim.borrow_mut();
        s.page = 3;
        s.cursor = 1;
        s.color = Some("Red".into());
        s.ticks[0] = true;
        s.name = Some("Run".into());
    }
    f.say("C:\\a", &paint(&sim.borrow().rows()));
    let mut n = 7000;
    listed_page(&f, &slot, &mut n, &a, "review", None);
    let submit = || {
        let rows = f.ctl.borrow().handle_of(&a).unwrap().question_rows();
        let s = flare_agent::form_widget::read_form(&rows).expect("the review");
        flare_agent::form_widget::plan_review(&s, flare_agent::form_widget::ReviewAction::Submit)
            .unwrap()
    };
    let plan = submit();
    assert_eq!(plan.keys(), ["Enter"]);
    // After the Enter: a question page that does not read whole.
    let mut broken = FormSim {
        cursor: 1,
        ..FormSim::default()
    }
    .rows();
    for r in &mut broken {
        *r = r.replace("2. Blue", "5. Blue");
    }
    f.say("C:\\a", &paint(&broken));
    f.pump_until("the broken page read", |f| {
        look(f);
        let rows = f.ctl.borrow().handle_of(&a).unwrap().question_rows();
        rows.iter().any(|r| r.contains("5. Blue"))
    });
    let rows = f.ctl.borrow().handle_of(&a).unwrap().question_rows();
    assert_eq!(flare_agent::form_widget::read_form(&rows), None);
    assert!(
        flare_agent::question::prompt_text(&rows).is_some(),
        "two rules, as a prompt box has"
    );
    assert!(!flare_agent::question::prompt_box_up(&rows));
    insert_run(&f, &a, plan, Duration::ZERO, Duration::from_secs(30));
    for _ in 0..crate::plugin_answer::FORM_WAITS {
        let v = f
            .ctl
            .borrow_mut()
            .ctl_tab_answer_step("bridge".into(), a.clone(), 77)
            .unwrap();
        assert_eq!(v["running"], 77);
    }
    let e = f
        .ctl
        .borrow_mut()
        .ctl_tab_answer_step("bridge".into(), a.clone(), 77)
        .unwrap_err();
    assert!(
        e.message.contains("result of the last key is unknown"),
        "{}",
        e.message
    );
    assert!(e.message.contains("stopped after 1 of 1"), "{}", e.message);
    // Claude's prompt box up: done.
    let mut back = FormSim {
        cursor: 1,
        page: 3,
        ticks: [true, false, false, false, false],
        color: Some("Red".into()),
        name: Some("Run".into()),
        ..FormSim::default()
    };
    f.say("C:\\a", &paint(&back.rows()));
    f.pump_until("the review again", |f| {
        look(f);
        let rows = f.ctl.borrow().handle_of(&a).unwrap().question_rows();
        flare_agent::form_widget::read_form(&rows).is_some()
    });
    let plan = submit();
    back.done = true;
    f.say("C:\\a", &paint(&back.rows()));
    f.pump_until("the prompt box", |f| {
        look(f);
        let rows = f.ctl.borrow().handle_of(&a).unwrap().question_rows();
        flare_agent::question::prompt_box_up(&rows)
    });
    insert_run(&f, &a, plan, Duration::ZERO, Duration::from_secs(30));
    let v = f
        .ctl
        .borrow_mut()
        .ctl_tab_answer_step("bridge".into(), a.clone(), 77)
        .unwrap();
    assert_eq!(v["answered"], true, "{v}");
}

mod ask_layout;

/// A Claude on a linked machine that asks the form, its screen drawn by the stand-in, the bridge plugin on.
struct FarForm {
    f: Fx,
    slot: Slot,
    tab: String,
    sim: std::cell::RefCell<FormSim>,
    live: flare_term::remote_pty::RemoteLive,
    n: std::cell::Cell<u64>,
    /// The keys the link was given, as their bytes, and whether the host refuses them.
    sent: std::cell::RefCell<Vec<u8>>,
    refuses: std::cell::Cell<bool>,
    unsure: std::cell::Cell<bool>,
    /// Each page after a key arrives in two pieces, the rest 200 ms later.
    pieces: std::cell::Cell<bool>,
}

impl FarForm {
    fn new() -> Self {
        let f = fx_with(Opts {
            saved: vec![("/srv/p", None)],
            saved_remote: vec![0],
            ..Opts::default()
        });
        f.start_restore_and_wait();
        let slot = with_fake(&f);
        let _w = world(&f, |r| {
            bare_plugin(r, "bridge", &["input", "tabs", "sessions"])
        });
        f.ctl
            .borrow_mut()
            .set_plugin_helpers(f.dir.path().join("plugins-logs"), "p".into());
        turn(&f, "bridge", true);
        bg_up(&f, &slot, "bridge");
        let tab = f.ids()[0].clone();
        f.pump_until("the remote session", |f| {
            f.ctl
                .borrow()
                .handle_of(&tab)
                .is_some_and(|h| h.shell_id().is_some())
        });
        let live = f.ctl.borrow().model().remote_live(&tab).unwrap().clone();
        live.set_link(flare_term::remote_pty::LinkState::Live);
        let far = Self {
            f,
            slot,
            tab,
            sim: std::cell::RefCell::new(FormSim {
                cursor: 1,
                ..FormSim::default()
            }),
            live,
            n: std::cell::Cell::new(1000),
            sent: std::cell::RefCell::default(),
            refuses: std::cell::Cell::new(false),
            unsure: std::cell::Cell::new(false),
            pieces: std::cell::Cell::new(false),
        };
        far.show(&far.sim.borrow().rows());
        far
    }

    fn show(&self, rows: &[String]) {
        let h = self.f.ctl.borrow().handle_of(&self.tab).unwrap();
        feed(&h, &paint(rows));
    }

    /// The host's `remote.status` of the tab, read as the link reads it.
    fn host_says(&self, asks: Value) {
        let mut t = json!({"tab": "h1", "state": "question", "kind": "claude", "question_text": asks["text"]});
        if asks.is_object() {
            t["asks"] = asks;
        }
        let st = crate::remote_status::status_of(&json!({"tabs": [t]}), "h1").unwrap();
        self.live.set_status(st);
        self.f.ctl.borrow_mut().host_wake();
        self.f.pump();
    }

    /// The host's own reading of the page `screen` shows, as question number `seq`.
    fn host_asks(&self, seq: u64, screen: crate::pending_question::Screen) -> Value {
        let hook = crate::pending_question::HookQuestion::from_params(&form_report());
        let q = crate::pending_question::pending_json("h1", 5, seq, screen, hook.as_ref());
        self.host_says(q.clone());
        q
    }

    /// The tab's question as the bridge plugin lists it now.
    fn listed(&self) -> Value {
        std::thread::sleep(Duration::from_millis(120)); // sync-ok: test code only
        self.f.pump();
        self.n.set(self.n.get() + 1);
        let v = bg_call(
            &self.f,
            &self.slot,
            "bridge",
            self.n.get(),
            "tabs.list",
            json!({}),
        );
        v["result"]["tabs"]
            .as_array()
            .and_then(|a| a.iter().find(|t| t["id"] == self.tab.as_str()))
            .map(|t| t["question"].clone())
            .unwrap_or(Value::Null)
    }

    /// A `tabs.answer` for the listed question `q` while the stand-in takes the keys; `each` runs after each of them.
    fn answer(&self, q: &Value, more: Value, each: impl Fn(&Self)) -> Value {
        std::thread::sleep(Duration::from_millis(
            crate::plugin_answer::REMOTE_QUIET_MS + 50,
        )); // sync-ok: test code only
        let mut p =
            json!({"tab": self.tab, "id": q["id"], "digest": q["digest"], "kind": q["kind"]});
        for (k, v) in more.as_object().unwrap() {
            p[k] = v.clone();
        }
        self.n.set(self.n.get() + 1);
        let n = self.n.get();
        bg_message(
            &self.f,
            &self.slot,
            "bridge",
            &json!({"t": "call", "id": n, "method": "tabs.answer", "params": p}).to_string(),
        );
        let mut got = None;
        let mut rest = None;
        self.f.pump_until("the answer's reply", |_| {
            self.host_types(q);
            let all = self.keys();
            if self.sim.borrow_mut().take(&all) {
                let rows = self.sim.borrow().rows();
                if self.pieces.get() {
                    self.show(&rows[..rows.len() / 2]);
                    rest = Some(std::time::Instant::now() + Duration::from_millis(200));
                } else {
                    self.show(&rows);
                }
                each(self);
            }
            if rest.is_some_and(|at| std::time::Instant::now() >= at) {
                rest = None;
                self.show(&self.sim.borrow().rows());
            }
            got = bg_posts(&self.slot, "bridge")
                .into_iter()
                .find(|v| v["t"] == "reply" && v["id"] == n);
            got.is_some()
        });
        got.unwrap()
    }

    /// The link and its host take the keys asked so far, each one naming the question `q`.
    fn host_types(&self, q: &Value) {
        use flare_term::handle::RemoteIntent;
        use flare_term::remote_pty::{Errand, KeyFail};
        for e in self.live.take_errands() {
            let Errand::Answer {
                id,
                kind,
                key,
                done,
                ..
            } = e
            else {
                panic!("only answer keys go to the link");
            };
            assert_eq!(
                (json!(id), json!(kind)),
                (q["id"].clone(), q["kind"].clone())
            );
            if self.refuses.get() {
                done(Err(KeyFail {
                    why: "no longer shows that question".into(),
                    unsure: self.unsure.get(),
                }));
                continue;
            }
            let bytes: Vec<u8> = match key {
                RemoteIntent::Text(t) => t.into_bytes(),
                RemoteIntent::Key(k) => flare_term::key_encode::encode_key(&k, false).unwrap(),
                _ => panic!("a paste or a mouse event is no answer key"),
            };
            self.sent.borrow_mut().extend(bytes);
            done(Ok(()));
        }
    }

    fn keys(&self) -> Vec<u8> {
        assert!(
            written(&self.f, "/srv/p").is_empty(),
            "nothing by the typing path, which keeps keys"
        );
        self.sent.borrow().clone()
    }
}

/// Rule 2111: a whole form on a linked machine is answered page by page from here: the host reports each question with
/// its options, the digest and every key's result are read off this window's copy of the screen.
#[test]
fn a_form_on_a_linked_machine_is_answered_page_by_page() {
    use crate::pending_question::Screen;
    let far = FarForm::new();
    far.host_asks(1, Screen::Choice(Q_COLOR));
    let q = far.listed();
    assert!(q["digest"].is_string(), "{q}");
    assert_eq!(q["options"], json!([{"label": "Red"}, {"label": "Blue"}]));
    let v = far.answer(&q, json!({"label": "Blue"}), |_| ());
    assert_eq!(v["result"]["key"], 2, "{v}");
    let all = far.keys();
    assert_eq!(all, b"2");
    // The host's word is a poll behind the screen: the old question has no digest, and answering it presses nothing.
    let behind = far.listed();
    assert!(behind["digest"].is_null(), "{behind}");
    let v = far.answer(&q, json!({"label": "Red"}), |_| ());
    assert_eq!(code_of_reply(&v), "not_found", "{v}");
    assert_eq!(far.keys(), all);

    // A page that comes over the link in pieces is not a page the form left.
    far.pieces.set(true);
    far.host_asks(2, Screen::Choice(Q_FEATURES));
    let q = far.listed();
    let v = far.answer(
        &q,
        json!({"labels": ["Free text", "single choice"]}),
        |_| (),
    );
    assert_eq!(v["result"]["answered"], true, "{v}");
    assert_eq!(&far.keys()[all.len()..], b" \x1b[B\x1b[B \x1b[C");

    far.host_asks(3, Screen::Choice(Q_NAME));
    let q = far.listed();
    let v = far.answer(&q, json!({"text": "Dot run one"}), |_| ());
    assert_eq!(v["result"]["answered"], true, "{v}");

    far.host_asks(3, Screen::Review);
    let q = far.listed();
    assert_eq!(q["complete"], true, "{q}");
    let v = far.answer(&q, json!({"action": "submit", "form": q["form"]}), |_| ());
    assert_eq!(v["result"]["answered"], true, "{v}");
    assert!(far.sim.borrow().done);
}

/// Rule 2111: nothing is pressed for a host that does not report its question, for a permission prompt, on a link that
/// is down or silent, or twice for one prompt; a machine that falls silent in the middle of a form stops it there.
#[test]
fn an_answer_to_a_linked_machine_is_refused_when_it_cannot_be_checked() {
    use crate::pending_question::Screen;
    use flare_term::remote_pty::LinkState;
    let far = FarForm::new();
    let start = far.keys();
    // An older Flare there: its words only.
    far.host_says(json!(null));
    let ask = far.host_asks(1, Screen::Choice(Q_COLOR));
    let q = far.listed();
    assert!(q["digest"].is_string(), "{q}");
    let old = json!({"tabs": [{"tab": "h1", "state": "question", "kind": "claude", "question_text": Q_COLOR}]});
    far.live
        .set_status(crate::remote_status::status_of(&old, "h1").unwrap());
    far.f.ctl.borrow_mut().host_wake();
    far.f.pump();
    assert!(far.listed()["digest"].is_null());
    let v = far.answer(&q, json!({"label": "Red"}), |_| ());
    assert_eq!(code_of_reply(&v), "unavailable", "{v}");
    // A permission prompt there, on the screen and in the host's word.
    let bash = crate::pending_question::HookQuestion::from_params(
        &json!({"kind": "permission", "tool": "Bash", "detail": "echo hi"}),
    );
    far.show(&prompt("echo hi"));
    far.host_says(crate::pending_question::pending_json(
        "h1",
        5,
        9,
        Screen::Permission("Do you want to proceed?"),
        bash.as_ref(),
    ));
    let p = far.listed();
    assert_eq!(p["kind"], "permission", "{p}");
    assert!(p["digest"].is_null() && p["answers"].is_null(), "{p}");
    let mut named = p.clone();
    named["digest"] = q["digest"].clone();
    let v = far.answer(
        &named,
        json!({"answer": "allow_once", "tool": "Bash"}),
        |_| (),
    );
    assert_eq!(code_of_reply(&v), "unavailable", "{v}");
    // The link is down, then the machine silent.
    let rows = far.sim.borrow().rows();
    far.show(&rows);
    far.host_says(ask.clone());
    far.live.set_link(LinkState::Down);
    let v = far.answer(&q, json!({"label": "Red"}), |_| ());
    assert_eq!(code_of_reply(&v), "unavailable", "{v}");
    far.live.set_link(LinkState::Live);
    far.live.set_silent(true);
    let v = far.answer(&q, json!({"label": "Red"}), |_| ());
    assert_eq!(code_of_reply(&v), "unavailable", "{v}");
    far.live.set_silent(false);
    assert_eq!(far.keys(), start, "nothing was pressed so far");
    // Answered once; the same prompt again is refused.
    far.host_says(ask.clone());
    let q = far.listed();
    let v = far.answer(&q, json!({"label": "Red"}), |_| ());
    assert_eq!(v["result"]["key"], 1, "{v}");
    far.show(&rows);
    far.host_says(ask);
    let v = far.answer(&q, json!({"label": "Red"}), |far| far.show(&rows));
    assert_eq!(code_of_reply(&v), "not_found", "{v}");
    let pressed = far.keys();
    assert_eq!(pressed.len(), start.len() + 1);
    // The host's tab moved on while the key was on its way: it types nothing, and that is the answer.
    far.sim.borrow_mut().page = 2;
    far.sim.borrow_mut().cursor = 1;
    let rows = far.sim.borrow().rows();
    far.show(&rows);
    far.host_asks(3, Screen::Choice(Q_NAME));
    let q = far.listed();
    far.refuses.set(true);
    let v = far.answer(&q, json!({"label": "Form test"}), |_| ());
    assert_eq!(code_of_reply(&v), "not_found", "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("stopped after 0 of 1 keys: no longer shows"),
        "{v}"
    );
    // Nothing was typed, so the question can still be answered; with the key's fate unknown it cannot.
    far.unsure.set(true);
    let v = far.answer(&q, json!({"label": "Form test"}), |_| ());
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("stopped after 0"),
        "{v}"
    );
    far.refuses.set(false);
    let v = far.answer(&q, json!({"label": "Form test"}), |_| ());
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("answered already"),
        "{v}"
    );
    assert_eq!(far.keys(), pressed);
    // The machine falls silent after the first key of a form answer.
    {
        let mut s = far.sim.borrow_mut();
        s.page = 1;
        s.cursor = 1;
        s.seen = pressed.len();
    }
    let rows = far.sim.borrow().rows();
    far.show(&rows);
    far.host_asks(2, Screen::Choice(Q_FEATURES));
    let q = far.listed();
    let v = far.answer(&q, json!({"labels": ["Free text"]}), |far| {
        far.live.set_silent(true);
    });
    assert_eq!(code_of_reply(&v), "not_found", "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("does not answer now"),
        "{v}"
    );
    assert_eq!(far.keys().len(), pressed.len() + 3, "one arrow key only");
}

/// A chat tab: a plugin's typing, message and answer never reach the shell behind it. Refused with a plain reason while no
/// chat is there to take them; a chat that is there gets a message and an answer, each logged first.
#[test]
fn a_plugin_never_types_behind_a_chat() {
    use crate::agent_send::{CHAT_CANNOT, ChatPort, ChatSend};
    #[derive(Default)]
    struct Port(RefCell<Vec<&'static str>>);
    impl ChatPort for Port {
        fn send(&self, _: &str, what: ChatSend<'_>) -> Result<(), &'static str> {
            self.0.borrow_mut().push(match what {
                ChatSend::Draft(_) => "draft",
                ChatSend::Message(_) => "message",
                ChatSend::Answer { digest, .. } => {
                    assert_eq!(digest, "0123456789abcdef", "what the plugin read");
                    "answer"
                }
                _ => "other",
            });
            Ok(())
        }
    }
    let (f, a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| {
        bare_plugin(r, "bridge", &["input", "tabs", "sessions"])
    });
    f.ctl
        .borrow_mut()
        .set_plugin_helpers(f.dir.path().join("plugins-logs"), "p".into());
    turn(&f, "bridge", true);
    bg_up(&f, &slot, "bridge");
    let chat = flare_tabs::restore::ChatTab {
        agent: AgentKind::Claude,
        session: None,
    };
    assert!(f.ctl.borrow_mut().set_tab_chat(&a, Some(chat)));
    let answer = json!({"tab": a, "id": "q1", "digest": "0123456789abcdef", "kind": "permission",
        "answer": "allow_once", "tool": "Bash"});
    let calls = [
        ("tabs.input", json!({"tab": a, "text": "hi"})),
        ("tabs.input", json!({"tab": a, "text": "hi", "enter": true})),
        ("tabs.send", json!({"tab": a, "text": "Run the tests"})),
        ("tabs.answer", answer),
    ];
    let mut n = 0;
    for (method, p) in &calls {
        n += 1;
        let v = spaced_call(&f, &slot, "bridge", n, method, p.clone());
        assert_eq!(code_of_reply(&v), "unavailable", "{method}: {v}");
        assert_eq!(v["error"]["message"], CHAT_CANNOT, "{method}: {v}");
    }
    assert!(log_lines(&f).is_empty());
    assert_eq!(
        refused_lines(&f, "bridge").len(),
        2,
        "the send and the answer"
    );
    let port = Rc::new(Port::default());
    f.ctl.borrow_mut().chat_port = Some(port.clone());
    for (method, p) in &calls {
        n += 1;
        let v = spaced_call(&f, &slot, "bridge", n, method, p.clone());
        assert!(v["result"].is_object(), "{method}: {v}");
        if *method == "tabs.input" {
            assert_eq!(v["result"]["enter"], false, "it is not sent: {v}");
        }
    }
    assert_eq!(*port.0.borrow(), ["draft", "draft", "message", "answer"]);
    assert_eq!(log_lines(&f).len(), 2);
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(10)); // sync-ok: test code only, an Enter would wait 300 ms
        f.pump();
    }
    assert_eq!(written(&f, "C:\\a"), b"", "no Enter either");
}
