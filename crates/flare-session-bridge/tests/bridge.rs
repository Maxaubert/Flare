//! The bridge end to end without Flare: the plugin's manifest is one Flare accepts, the MCP server reaches the helper
//! over the owner-only pipe, and with no helper (the plugin off) every tool says the bridge is off.

use std::path::Path;

/// Rule 1452: the plugin Flare loads is the one documented: `tabs`, `sessions`, `input` and `process`, its helper
/// started with `--helper`, and nothing else (no page, no network).
#[test]
fn the_plugin_manifest_is_valid_and_asks_for_exactly_its_four_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("session-bridge");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("plugin/plugin.json"),
        folder.join("plugin.json"),
    )
    .unwrap();
    std::fs::write(folder.join("flare-session-bridge.exe"), b"MZ").unwrap();
    let d = flare_mods::discover::discover(dir.path());
    assert!(d.errors.is_empty(), "{:?}", d.errors);
    let m = &d.mods[0].manifest;
    assert_eq!(m.id, "session-bridge");
    let mut perms: Vec<&str> = m.permissions.iter().map(|p| p.name()).collect();
    perms.sort_unstable();
    assert_eq!(perms, ["input", "process", "sessions", "tabs"]);
    let helper = m.helper.as_ref().expect("a helper");
    assert_eq!(helper.args, ["--helper"]);
    assert!(!m.description.contains('\u{2014}'));
}

#[cfg(windows)]
#[test]
fn the_mcp_side_reaches_the_helper_over_the_pipe_and_says_off_without_it() {
    use flare_ctl::pipe::{LocalListener, local_pipe_name};
    use serde_json::json;

    let tag = format!("session-bridge-test-{}", std::process::id());
    let name = local_pipe_name(&tag).unwrap();
    // No helper yet: off.
    let off = flare_session_bridge::link::ask_on(&name, "list_sessions", &json!({}));
    assert_eq!(off, Err(flare_session_bridge::OFF.to_string()));
    let listener = LocalListener::bind(&name).unwrap();
    // A second helper cannot take the same pipe.
    assert!(LocalListener::bind(&name).is_err());
    std::thread::spawn(move || {
        let _ = flare_session_bridge::link::serve_on(listener, None, |tool, args| {
            if tool == "list_sessions" {
                Ok(json!({"sessions": [], "args": args}))
            } else {
                Err("refused".into())
            }
        });
    });
    let got = flare_session_bridge::link::ask_on(&name, "list_sessions", &json!({})).unwrap();
    assert_eq!(got, json!({"sessions": [], "args": {}}));
    let refused = flare_session_bridge::link::ask_on(
        &name,
        "send_message",
        &json!({"tab": "t", "text": "x"}),
    );
    assert_eq!(refused, Err("refused".to_string()));
}

/// Rule 1451: a program running under Flare (an agent in a tab, or what it starts) is refused by the helper, so the
/// pipe gives it none of the powers rule S3 keeps from the agent. Here the test process stands for Flare.
#[cfg(windows)]
#[test]
fn a_client_running_under_flare_is_refused() {
    use flare_ctl::pipe::{LocalListener, local_pipe_name};
    use serde_json::json;
    use std::collections::HashMap;

    let tag = format!("session-bridge-under-{}", std::process::id());
    let name = local_pipe_name(&tag).unwrap();
    let listener = LocalListener::bind(&name).unwrap();
    let me = std::process::id();
    std::thread::spawn(move || {
        let _ = flare_session_bridge::link::serve_on(listener, Some(me), |_, _| {
            Ok(json!({"served": true}))
        });
    });
    let got = flare_session_bridge::link::ask_on(&name, "list_sessions", &json!({}));
    let why = got.expect_err("refused");
    assert!(why.contains("inside Flare"), "{why}");

    // The walk: 30 under 20 under 10; 40 apart; a loop ends.
    let parents: HashMap<u32, u32> = [(30, 20), (20, 10), (10, 0), (40, 5), (7, 8), (8, 7)].into();
    let under = |pid| flare_session_bridge::link::descends_from(&parents, pid, 10);
    assert!(under(30) && under(20) && under(10));
    assert!(!under(40) && !under(7) && !under(99));
}
