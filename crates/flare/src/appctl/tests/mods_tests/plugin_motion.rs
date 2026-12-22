//! Agent icon motions picked by a plugin (owner decision 2026-10-26, PR 2): `agents.motion.set` and
//! `agents.motion.clear` need `agent-looks`, take a motion from Flare's fixed list that fits the agent, are spent from
//! the decor rate, and the newest pick wins; a plugin turned off takes its picks with it, and a working Claude tab
//! wears the pick. "Agent animations" (rule 1818) shows without a plugin and takes over from the Agent moves sample. The
//! plugins are real folders, the hub and the dispatcher the real ones, the background pages the
//! fake browser's.

use super::*;
use flare_agent::icon_motion::IconMotion;

/// A protocol 2 plugin with a background page and the given permissions.
fn looks_plugin(root: &Path, id: &str, perms: &[&str]) {
    let text = format!(
        r#"{{"id":"{id}","name":"Plugin {id}","version":"1.0.0","protocol":2,"description":"A test plugin.","author":"me","homepage":"https://example.com/{id}","permissions":{perms:?},"background":"bg.html"}}"#
    );
    let to = root.join(id);
    std::fs::create_dir_all(&to).unwrap(); // sync-ok: test code only, never the app
    std::fs::write(to.join("plugin.json"), text).unwrap(); // sync-ok: test code only, never the app
    std::fs::write(to.join("bg.html"), "<p>bg</p>").unwrap(); // sync-ok: test code only, never the app
}

fn code_of(v: &Value) -> String {
    v["error"]["code"].as_str().unwrap_or("").to_string()
}

fn wears(f: &Fx, agent: AgentKind) -> IconMotion {
    f.ctl.borrow().motions.of(agent)
}

#[test]
fn a_plugin_with_agent_looks_picks_a_motion_from_the_list_and_nothing_else() {
    let (f, _a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| {
        looks_plugin(r, "moves", &["agent-looks"]);
        looks_plugin(r, "plain", &["tabs", "decorate"]);
    });
    for id in ["moves", "plain"] {
        turn(&f, id, true);
        bg_up(&f, &slot, id);
    }
    let set = |n, params: Value| bg_call(&f, &slot, "moves", n, "agents.motion.set", params);

    let r = set(1, json!({"agent": "claude", "motion": "hop-blink"}));
    assert_eq!(
        r["result"],
        json!({"agent": "claude", "motion": "hop-blink"}),
        "{r}"
    );
    assert_eq!(wears(&f, AgentKind::Claude), IconMotion::HopBlink);
    let r = set(2, json!({"agent": "agy", "motion": "rainbow-flow"}));
    assert_eq!(r["result"]["motion"], "rainbow-flow", "{r}");

    // What is not on the list, or does not fit the agent, or is not a field, is bad_params and changes nothing.
    for (n, params, says) in [
        (
            3,
            json!({"agent": "aider", "motion": "hop"}),
            "agent is one of",
        ),
        (4, json!({"motion": "hop"}), "agent is required"),
        (
            5,
            json!({"agent": "claude", "motion": "glow"}),
            "motion for claude",
        ),
        (6, json!({"agent": "claude"}), "motion is required"),
        (
            7,
            json!({"agent": "codex", "motion": "rainbow-flow"}),
            "spin-fade",
        ),
        (
            8,
            json!({"agent": "claude", "motion": "hop", "art": "M0 0"}),
            "art is not a field",
        ),
        (9, json!({"agent": 1, "motion": "hop"}), "must be a string"),
    ] {
        let r = set(n, params);
        assert_eq!(code_of(&r), "bad_params", "{r}");
        let msg = r["error"]["message"].as_str().unwrap();
        assert!(msg.contains(says), "{msg}");
    }
    assert_eq!(wears(&f, AgentKind::Claude), IconMotion::HopBlink);
    assert_eq!(wears(&f, AgentKind::Codex), IconMotion::None);

    // Without the permission: forbidden, both methods.
    for (n, m) in [(1, "agents.motion.set"), (2, "agents.motion.clear")] {
        let r = bg_call(
            &f,
            &slot,
            "plain",
            n,
            m,
            json!({"agent": "claude", "motion": "spin"}),
        );
        assert_eq!(code_of(&r), "forbidden", "{r}");
    }

    // Clear: it had one, and the agent wears none now.
    let r = bg_call(
        &f,
        &slot,
        "moves",
        10,
        "agents.motion.clear",
        json!({"agent": "claude"}),
    );
    assert_eq!(
        r["result"],
        json!({"agent": "claude", "cleared": true, "motion": "none"}),
        "{r}"
    );
    let r = bg_call(
        &f,
        &slot,
        "moves",
        11,
        "agents.motion.clear",
        json!({"agent": "claude"}),
    );
    assert_eq!(r["result"]["cleared"], false, "{r}");
}

#[test]
fn the_newest_pick_wins_and_a_plugin_turned_off_takes_its_picks_with_it() {
    let (f, _a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| {
        looks_plugin(r, "first", &["agent-looks"]);
        looks_plugin(r, "second", &["agent-looks"]);
    });
    for id in ["first", "second"] {
        turn(&f, id, true);
        bg_up(&f, &slot, id);
    }
    let set = |id, n, agent: &str, motion: &str| {
        bg_call(
            &f,
            &slot,
            id,
            n,
            "agents.motion.set",
            json!({"agent": agent, "motion": motion}),
        )
    };
    set("first", 1, "codex", "spin-fade");
    set("second", 1, "codex", "breathe");
    assert_eq!(wears(&f, AgentKind::Codex), IconMotion::Breathe);
    set("first", 2, "codex", "spin");
    assert_eq!(
        wears(&f, AgentKind::Codex),
        IconMotion::Spin,
        "the last writer wins"
    );
    set("first", 3, "agy", "rainbow-flow");

    // Turned off: every pick of `first` goes, and the older pick of `second` shows again.
    turn(&f, "first", false);
    assert_eq!(wears(&f, AgentKind::Codex), IconMotion::Breathe);
    assert_eq!(wears(&f, AgentKind::Agy), IconMotion::None);
    turn(&f, "second", false);
    assert_eq!(wears(&f, AgentKind::Codex), IconMotion::None);
}

#[test]
fn a_working_claude_tab_wears_the_pick_and_the_rate_is_the_decors() {
    let (f, a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| looks_plugin(r, "moves", &["agent-looks"]));
    turn(&f, "moves", true);
    bg_up(&f, &slot, "moves");
    f.made_with("C:\\a")[0].feed(b"\x1b]777;flare-agent;state=working\x07");
    let row_of = |f: &Fx| {
        let rows = f.h.comp.get_tab_rows();
        (0..rows.row_count())
            .filter_map(|i| rows.row_data(i))
            .find(|r| r.id.as_str() == a)
            .unwrap()
    };
    f.pump_until("working", |f| row_of(f).mark_state == 1);
    assert_eq!(row_of(&f).motion, 0);
    let r = bg_call(
        &f,
        &slot,
        "moves",
        1,
        "agents.motion.set",
        json!({"agent": "claude", "motion": "hop-blink"}),
    );
    assert_eq!(code_of(&r), "", "{r}");
    f.h.advance(0);
    assert_eq!(row_of(&f).motion, IconMotion::HopBlink.code());
    // The plugin goes off: the icon stands still again.
    turn(&f, "moves", false);
    f.h.advance(0);
    assert_eq!(row_of(&f).motion, 0);

    // Ten changes a second for one agent, as decor on one tab; another agent has its own second.
    turn(&f, "moves", true);
    bg_up(&f, &slot, "moves");
    let mut limited = None;
    for n in 0..40u64 {
        let m = if n % 2 == 0 { "hop" } else { "spin" };
        let r = bg_call(
            &f,
            &slot,
            "moves",
            100 + n,
            "agents.motion.set",
            json!({"agent": "claude", "motion": m}),
        );
        if code_of(&r) == "rate_limited" {
            limited = Some(n);
            break;
        }
    }
    // The bucket holds ten (one spent above); the real clock refills it while the calls run.
    assert!(limited.is_some_and(|n| n >= 9), "{limited:?}");
    let r = bg_call(
        &f,
        &slot,
        "moves",
        200,
        "agents.motion.set",
        json!({"agent": "codex", "motion": "spin"}),
    );
    assert_eq!(code_of(&r), "", "{r}");
}

const MOVES_KEY: &str = "flare.window.agentMoves";
const MOVES_HOME: &str = "https://github.com/Maxaubert/Flare/tree/main/sample-plugins/agent-moves";

/// The Agent moves plugin as Flare shipped it, on in `mods.json`, with `picks` in its store, then the first scan. The
/// prefs hold `stored`.
fn with_agent_moves(home: &str, picks: Option<Value>, stored: Option<&str>) -> (Fx, String, World) {
    let (f, a, _b) = two_tabs();
    let w = agent_moves_world(&f, home, picks, stored);
    (f, a, w)
}

fn agent_moves_world(f: &Fx, home: &str, picks: Option<Value>, stored: Option<&str>) -> World {
    let _slot = with_fake(f);
    if let Some(v) = stored {
        f.ctl.borrow().prefs.set(MOVES_KEY, v);
    }
    let profile = f.dir.path().to_path_buf();
    world(f, |root| {
        looks_plugin(root, "agent-moves", &["agent-looks"]);
        let manifest = root.join("agent-moves/plugin.json");
        let text = std::fs::read_to_string(&manifest).unwrap(); // sync-ok: test code only, never the app
        let text = text.replace("https://example.com/agent-moves", home);
        std::fs::write(&manifest, text).unwrap(); // sync-ok: test code only, never the app
        if let Some(picks) = picks {
            let store = profile.join("plugins-storage");
            std::fs::create_dir_all(&store).unwrap(); // sync-ok: test code only, never the app
            let text = json!({ "picks": picks }).to_string();
            std::fs::write(store.join("agent-moves.json"), text).unwrap(); // sync-ok: test code only, never the app
        }
        // The switch as an earlier run saved it.
        let hub = Hub::new(Config {
            dir: root.to_path_buf(),
            old_mods_dir: None,
            state_file: profile.join("mods.json"),
        });
        hub.scan();
        hub.set_enabled("agent-moves", true).unwrap();
        hub.persist("agent-moves").unwrap();
    })
}

/// A settings store that notes, at each flush, whether the plugin's switch on disk still says on.
struct WatchedPrefs {
    map: flare_settings::kv::MemoryBackend,
    profile: std::path::PathBuf,
    saves: bool,
    on_at_flush: Arc<Mutex<Vec<bool>>>,
}

impl flare_settings::kv::Backend for WatchedPrefs {
    fn get(&self, key: &str) -> Option<String> {
        self.map.get(key)
    }
    fn set(&self, key: &str, value: &str) {
        self.map.set(key, value);
    }
    fn remove(&self, key: &str) {
        self.map.remove(key);
    }
    fn flush(&self) {
        let on = plugin_on_disk(&self.profile);
        self.on_at_flush.lock().unwrap().push(on);
    }
    fn saves(&self) -> bool {
        self.saves
    }
}

/// Whether the next start would find the Agent moves plugin on.
fn plugin_on_disk(profile: &Path) -> bool {
    let next = Hub::new(Config {
        dir: profile.join("plugins"),
        old_mods_dir: None,
        state_file: profile.join("mods.json"),
    });
    next.scan();
    next.is_enabled("agent-moves")
}

/// Rule 1818: the setting is on disk before the plugin's switch goes off there, so a crash between the two loses
/// nothing; and settings that cannot be saved take nothing over.
#[test]
fn the_setting_is_saved_before_the_agent_moves_plugin_goes_off() {
    for saves in [true, false] {
        let (f, _a, _b) = two_tabs();
        let on_at_flush = Arc::<Mutex<Vec<bool>>>::default();
        let profile = f.dir.path().to_path_buf();
        f.ctl.borrow_mut().prefs = flare_settings::kv::PrefStore::new(Arc::new(WatchedPrefs {
            map: flare_settings::kv::MemoryBackend::new(),
            profile: profile.clone(),
            saves,
            on_at_flush: Arc::clone(&on_at_flush),
        }));
        let w = agent_moves_world(&f, MOVES_HOME, None, None);
        if saves {
            f.pump_until("the switch is saved", |_| !plugin_on_disk(&profile));
            assert_eq!(on_at_flush.lock().unwrap().first(), Some(&true));
            assert_eq!(stored_moves(&f).as_deref(), Some("1"));
        } else {
            assert_eq!(stored_moves(&f), None);
            assert!(w.hub.is_enabled("agent-moves") && plugin_on_disk(&profile));
        }
    }
}

fn stored_moves(f: &Fx) -> Option<String> {
    f.ctl.borrow().prefs.get(MOVES_KEY)
}

/// Rule 1818: the first scan finds the plugin on: the setting goes on, the plugin off for good and before its page ever
/// runs, and a working Claude tab wears the same motion as before.
#[test]
fn the_agent_moves_plugin_becomes_the_setting() {
    let same = json!({"claude": "hop-blink"});
    for picks in [None, Some(json!({})), Some(same)] {
        let (f, a, w) = with_agent_moves(MOVES_HOME, picks, None);
        assert_eq!(stored_moves(&f).as_deref(), Some("1"));
        assert!(!w.hub.is_enabled("agent-moves"));
        assert!(running(&f).is_empty(), "its page never ran");
        assert_eq!(wears(&f, AgentKind::Claude), IconMotion::HopBlink);
        assert_eq!(wears(&f, AgentKind::Codex), IconMotion::SpinFade);
        assert_eq!(wears(&f, AgentKind::Agy), IconMotion::RainbowFlow);
        f.made_with("C:\\a")[0].feed(b"\x1b]777;flare-agent;state=working\x07");
        f.pump_until("the working tab moves", |f| {
            let rows = f.h.comp.get_tab_rows();
            (0..rows.row_count())
                .filter_map(|i| rows.row_data(i))
                .any(|r| r.id.as_str() == a && r.motion == IconMotion::HopBlink.code())
        });
        // Saved off too, so the next start does not bring it back.
        f.pump_until("the switch is saved", |_| {
            let next = Hub::new(Config {
                dir: w.root.clone(),
                old_mods_dir: None,
                state_file: w.state_file.clone(),
            });
            next.scan();
            !next.is_enabled("agent-moves")
        });
        // Turned on again by hand it stays on: the move happens once.
        turn(&f, "agent-moves", true);
        let scans = f.ctl.borrow().mods.as_ref().unwrap().scans;
        mods_msg(&f, ModsMsg::Rescan);
        f.pump_until("another scan", |f| {
            f.ctl.borrow().mods.as_ref().unwrap().scans > scans
        });
        assert!(w.hub.is_enabled("agent-moves"));
    }
}

/// Rule 1818: a choice made in Settings, a pick of another motion (the picker of 0.1) and somebody else's plugin of the
/// same id change nothing.
#[test]
fn the_agent_moves_plugin_stays_when_the_setting_could_not_take_its_place() {
    for (home, picks, stored) in [
        (MOVES_HOME, None, Some("0")),
        (MOVES_HOME, None, Some("1")),
        (MOVES_HOME, Some(json!({"claude": "spin"})), None),
        (MOVES_HOME, Some(json!({"codex": "none"})), None),
        ("https://example.com/mine", None, None),
    ] {
        let (f, _a, w) = with_agent_moves(home, picks.clone(), stored);
        assert_eq!(stored_moves(&f).as_deref(), stored, "{home} {picks:?}");
        assert!(
            w.hub.is_enabled("agent-moves"),
            "{home} {picks:?} {stored:?}"
        );
        assert_eq!(running(&f), ["agent-moves"]);
    }
}

/// Rule 1818: the switch applies at once, both ways, and a plugin's pick comes before it.
#[test]
fn agent_animations_apply_at_once_and_a_plugins_pick_comes_first() {
    let (f, _a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| looks_plugin(r, "moves", &["agent-looks"]));
    assert_eq!(
        wears(&f, AgentKind::Claude),
        IconMotion::None,
        "off by default"
    );
    let switch = |on: bool| {
        flare_settings::agent_prefs::set_agent_moves_on(&f.ctl.borrow().prefs.clone(), on);
    };
    switch(true);
    f.pump_until("on", |f| {
        wears(f, AgentKind::Claude) == IconMotion::HopBlink
    });
    turn(&f, "moves", true);
    bg_up(&f, &slot, "moves");
    let none = json!({"agent": "claude", "motion": "none"});
    let r = bg_call(&f, &slot, "moves", 1, "agents.motion.set", none);
    assert_eq!(r["result"]["motion"], "none", "{r}");
    let r = bg_call(
        &f,
        &slot,
        "moves",
        2,
        "agents.motion.clear",
        json!({"agent": "claude"}),
    );
    assert_eq!(r["result"]["motion"], "hop-blink", "{r}");
    switch(false);
    f.pump_until("off", |f| wears(f, AgentKind::Claude) == IconMotion::None);
}

/// Rule 1818: a safe start reads every plugin as off, so it moves nothing and the next start still can.
#[test]
fn a_safe_start_leaves_the_agent_moves_plugin_for_the_next_one() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("plugins");
    looks_plugin(&root, "agent-moves", &["agent-looks"]);
    let manifest = root.join("agent-moves/plugin.json");
    let text = std::fs::read_to_string(&manifest).unwrap(); // sync-ok: test code only, never the app
    let text = text.replace("https://example.com/agent-moves", MOVES_HOME);
    std::fs::write(&manifest, text).unwrap(); // sync-ok: test code only, never the app
    let hub = || {
        Hub::new(Config {
            dir: root.clone(),
            old_mods_dir: None,
            state_file: dir.path().join("mods.json"),
        })
    };
    let first = hub();
    first.scan();
    first.set_enabled("agent-moves", true).unwrap();
    first.persist("agent-moves").unwrap();
    let safe = hub();
    safe.set_safe_mode("Plugins are off for this start.");
    safe.scan();
    assert!(!crate::mods_ctl::agent_moves_plugin_on(&safe));
    let next = hub();
    next.scan();
    assert!(crate::mods_ctl::agent_moves_plugin_on(&next));
}
