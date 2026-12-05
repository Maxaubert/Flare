//! Answers and sends by a plugin (session bridge phase 3, rules 1444 to 1449): `tabs.answer` presses one digit only for
//! the prompt `tabs.list` gave (its id and its digest), only "Yes" for allow once and never a standing allow;
//! `tabs.send` types one line into Claude's empty prompt box; both take `input`, `tabs` and `sessions`; every outcome
//! is a line in the plugin's actions log. The plugins are real folders, the hub and the dispatcher the real ones, the
//! background pages the fake browser's, and the screens painted into the tabs' fake terminals.

use super::*;

const ASK: &str = "\x1b]777;flare-agent;state=question\x07";
const DONE: &str = "\x1b]777;flare-agent;state=done\x07";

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
