//! The sample plugins of `sample-plugins/` run (macOS port phase 6, regression rule 1060): each one is copied as it
//! ships into the plugins folder, turned on, its background page brought up, and one round trip of its protocol driven
//! with a call its own page makes (or, for the tour, the tool its page answers). The hub, the dispatcher and the grant
//! are the real ones; the page is played by the fake browser, so nothing is shown. The same test runs on Windows and
//! on a Mac: the samples are pages only (no helper), so nothing in them differs by system.

use super::*;

/// Copies the sample `id` as it ships, every file of it, into the plugins folder.
fn copy_sample(root: &Path, id: &str) {
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../sample-plugins")
        .join(id);
    let to = root.join(id);
    std::fs::create_dir_all(&to).unwrap(); // sync-ok: test code only, never the app
    for entry in std::fs::read_dir(&from).unwrap() {
        // sync-ok: test code only, never the app
        let entry = entry.unwrap();
        assert!(entry.file_type().unwrap().is_file(), "a sample is flat");
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap(); // sync-ok: test code only, never the app
    }
}

/// Every sample, by its folder name.
fn samples() -> Vec<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sample-plugins");
    let mut out: Vec<String> = std::fs::read_dir(dir) // sync-ok: test code only, never the app
        .unwrap()
        .filter_map(|e| {
            let e = e.unwrap();
            e.file_type()
                .unwrap()
                .is_dir()
                .then(|| e.file_name().to_string_lossy().into_owned())
        })
        .collect();
    out.sort();
    out
}

#[test]
fn every_sample_plugin_loads_turns_on_and_answers_one_round_trip_of_its_protocol() {
    let ids = samples();
    assert_eq!(
        ids,
        [
            "agent-moves",
            "browser-badge",
            "game-mode",
            "look",
            "manifest-tour",
            "session-buttons",
            "sonara-bar",
            "todo",
            "what-next"
        ],
        "a new sample gets its round trip here"
    );
    let (f, _h, _) = live(Opts::default());
    let slot = with_fake(&f);
    let w = world(&f, |root| {
        for id in &ids {
            copy_sample(root, id);
        }
    });
    let snap = w.hub.snapshot();
    assert!(snap.errors.is_empty(), "{:?}", snap.errors);
    assert_eq!(snap.mods.len(), ids.len());
    let tab = f.ctl.borrow().front_id().unwrap();
    // One call each page makes, with the parameters it sends.
    let calls: [(&str, &str, Value); 8] = [
        ("agent-moves", "storage.get", json!({"key": "picks"})),
        (
            "browser-badge",
            "tabs.badge.set",
            json!({"tab": tab, "key": "browser", "icon": "globe", "tip": "A browser panel is open"}),
        ),
        ("game-mode", "chrome.tint", json!({"color": "accent"})),
        (
            "look",
            "tabs.progress.set",
            json!({"tab": tab, "key": "steps", "value": 0.5, "label": "1 of 2"}),
        ),
        (
            "session-buttons",
            "actions.set",
            json!({"key": "bar", "tab": tab, "checked": true, "title": "Hide the buttons bar"}),
        ),
        ("sonara-bar", "storage.get", json!({"key": "now"})),
        ("todo", "sidebar.set", json!({"key": "todos", "items": []})),
        (
            "what-next",
            "sidebar.set",
            json!({"key": "next", "items": []}),
        ),
    ];
    // At most six background pages run at once, so each sample is turned on, driven and turned off in turn.
    for (n, id) in ids.iter().enumerate() {
        turn(&f, id, true);
        assert!(w.hub.is_enabled(id), "{id} is on");
        assert!(running(&f).contains(id), "{id}'s background page runs");
        bg_up(&f, &slot, id);
        if let Some((_, method, params)) = calls.iter().find(|c| c.0 == id) {
            let page = std::fs::read_to_string(w.root.join(id).join("background.html")).unwrap(); // sync-ok: test code only, never the app
            assert!(
                page.contains(&format!("'{method}'")),
                "{id}'s page calls {method}"
            );
            let reply = bg_call(&f, &slot, id, n as u64 + 1, method, params.clone());
            assert!(
                reply.get("error").is_none_or(Value::is_null) && reply.get("result").is_some(),
                "{id} {method}: {reply}"
            );
            if id == "game-mode" {
                game_tool(&f, &w, &slot, &tab);
            }
        } else {
            assert_eq!(id, "manifest-tour", "every other sample has its call above");
            tour_tool(&f, &w, &slot, &tab);
        }
        turn(&f, id, false);
        assert!(!running(&f).contains(id), "{id} is off");
    }
}

/// The tour makes no call of its own: its page answers the `add_item` tool, so its round trip is a tool call.
fn tour_tool(f: &Fx, w: &World, slot: &Slot, tab: &str) {
    let rx = call_on_thread(
        &w.dispatcher,
        agent_in(tab),
        Method::ModsCall,
        json!({"name": "mod_manifest_tour_add_item", "input": {"text": "x"}}),
    );
    f.pump_until("the tool event", |_| {
        bg_posts(slot, "manifest-tour")
            .iter()
            .any(|v| v["t"] == "tool")
    });
    let ev = bg_posts(slot, "manifest-tour")
        .into_iter()
        .find(|v| v["t"] == "tool")
        .unwrap();
    assert_eq!(ev["tool"], "add_item");
    bg_message(
        f,
        slot,
        "manifest-tour",
        &json!({"t": "respond", "call_id": ev["callId"], "result": {"added": "x"}}).to_string(),
    );
    assert_eq!(
        answer_of(f, &rx).unwrap(),
        json!({"result": {"added": "x"}})
    );
}

/// Rule 1632 (audit 2026-12-15): the to-do sample holds at most the 50 items Flare shows in one section
/// (`plugin_ui::MAX_ITEMS`). Past them `add_todo` fails with a line that says the list is full, and the tab menu's "Add
/// to-do" adds nothing, so no to-do is taken that nobody would see. The page's own script runs under Node with a stub
/// `window.flare` (the fake browser runs no script). Node is on every CI runner; without it the test says so and passes
/// on a developer's machine only.
#[test]
fn the_todo_sample_refuses_a_to_do_past_the_fifty_it_shows() {
    if std::process::Command::new("node") // sync-ok: test code only, never the app
        .arg("--version")
        // sync-ok: test code only, never the app
        .output()
        .is_err()
    {
        assert!(
            std::env::var_os("CI").is_none(),
            "CI runs this test with Node"
        );
        eprintln!("node not found: the to-do page's script was not run");
        return;
    }
    let page =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sample-plugins/todo/background.html");
    let dir = tempfile::tempdir().unwrap();
    let harness = dir.path().join("run.js");
    std::fs::write(&harness, TODO_HARNESS).unwrap(); // sync-ok: test code only, never the app
    let out = std::process::Command::new("node") // sync-ok: test code only, never the app
        .arg(&harness)
        .arg(&page)
        // sync-ok: test code only, never the app
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(v["ok"], json!(crate::plugin_ui::MAX_ITEMS), "{v}");
    assert_eq!(v["stored"], json!(crate::plugin_ui::MAX_ITEMS), "{v}");
    assert!(v["last"]["result"].is_null(), "{v}");
    assert!(
        v["last"]["error"]
            .as_str()
            .unwrap_or_default()
            .contains("full"),
        "{v}"
    );
}

/// Runs the to-do page's script with a stub `window.flare`: 51 `add_todo` calls and one "Add to-do", then prints what
/// was answered and stored.
const TODO_HARNESS: &str = r#"
const fs = require('fs');
const html = fs.readFileSync(process.argv[2], 'utf8');
const js = html.match(/<script>([\s\S]*?)<\/script>/)[1];
const handlers = {};
const answers = [];
const store = {};
global.window = {
  localStorage: { getItem: k => store[k] || null, setItem: (k, v) => { store[k] = v; } },
  flare: {
    on: (n, f) => { handlers[n] = f; },
    call: () => Promise.resolve({ tabs: [] }),
    respond: (id, result, error) => answers.push({ id, result, error }),
  },
};
(0, eval)(js);
for (let i = 0; i < 51; i++) {
  handlers.tool({ tool: 'add_todo', callId: i, tab: 't1', input: { text: 'item ' + i } });
}
handlers.action({ key: 'add', tab: 't1' });
setTimeout(() => {
  const ok = answers.filter(a => a.result && a.result.id).length;
  const stored = JSON.parse(store['flare-todo-items']).length;
  console.log(JSON.stringify({ ok, stored, last: answers[50] }));
  process.exit(0);
}, 400);
"#;

/// Game mode's tool reaches its background page as `game_mode {on}` and the page's answer goes back to Claude.
fn game_tool(f: &Fx, w: &World, slot: &Slot, tab: &str) {
    let rx = call_on_thread(
        &w.dispatcher,
        agent_in(tab),
        Method::ModsCall,
        json!({"name": "mod_game_mode_game_mode", "input": {"on": true}}),
    );
    f.pump_until("the game_mode tool event", |_| {
        bg_posts(slot, "game-mode").iter().any(|v| v["t"] == "tool")
    });
    let ev = bg_posts(slot, "game-mode")
        .into_iter()
        .find(|v| v["t"] == "tool")
        .unwrap();
    assert_eq!(ev["tool"], "game_mode");
    assert_eq!(ev["input"], json!({"on": true}));
    bg_message(
        f,
        slot,
        "game-mode",
        &json!({"t": "respond", "call_id": ev["callId"], "result": {"on": true, "cpu": 25}})
            .to_string(),
    );
    assert_eq!(
        answer_of(f, &rx).unwrap(),
        json!({"result": {"on": true, "cpu": 25}})
    );
}
