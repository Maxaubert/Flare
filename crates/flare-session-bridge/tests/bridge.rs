//! The bridge end to end without Flare: the plugin's manifest is one Flare accepts, the MCP server reaches the helper
//! over the owner-only pipe, and with no helper (the plugin off) every tool says the bridge is off.

use std::path::Path;

/// Rule 1452: the plugin Flare loads is the one documented: `tabs`, `sessions`, `input` and `process`, its helper
/// started with `--helper`, and nothing else (no page, no network). Rule 1953: the Mac's manifest
/// (`plugin.macos.json`, which `pack.sh` ships as `plugin.json`) is the same plugin with `helpers.macos` in place of
/// the Windows helper, so neither zip names a program it does not hold.
#[test]
fn the_plugin_manifest_is_valid_and_asks_for_exactly_its_four_permissions() {
    for (manifest, program) in [
        ("plugin/plugin.json", "flare-session-bridge.exe"),
        ("plugin/plugin.macos.json", "flare-session-bridge"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("session-bridge");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(manifest),
            folder.join("plugin.json"),
        )
        .unwrap();
        std::fs::write(folder.join(program), b"MZ").unwrap();
        let d = flare_mods::discover::discover(dir.path());
        assert!(d.errors.is_empty(), "{manifest}: {:?}", d.errors);
        let m = &d.mods[0].manifest;
        assert_eq!(m.id, "session-bridge");
        let mut perms: Vec<&str> = m.permissions.iter().map(|p| p.name()).collect();
        perms.sort_unstable();
        assert_eq!(perms, ["input", "process", "sessions", "tabs"]);
        let helper = if program.ends_with(".exe") {
            assert!(m.helper_macos.is_none(), "{manifest}");
            m.helper.as_ref()
        } else {
            assert!(m.helper.is_none(), "{manifest}");
            m.helper_macos.as_ref()
        };
        let helper = helper.expect("a helper");
        assert_eq!(helper.command, program);
        assert_eq!(helper.args, ["--helper"]);
        assert!(!m.description.contains('\u{2014}'));
    }
    // The two say the same apart from the helper.
    let read = |f: &str| -> serde_json::Value {
        let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
        let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let o = v.as_object_mut().unwrap();
        o.remove("helper");
        o.remove("helpers");
        v
    };
    assert_eq!(read("plugin/plugin.json"), read("plugin/plugin.macos.json"));
}

#[cfg(any(windows, target_os = "macos"))]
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
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_client_running_under_flare_is_refused() {
    use flare_ctl::pipe::{LocalListener, local_pipe_name};
    use serde_json::json;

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
}

/// Rule 1451: the check fails closed. Flare is 10, started at 100. A child of Flare, an orphan made after Flare, a
/// child whose parent's pid was reused, a client that has ended or cannot be read, and a loop are refused; a program
/// older than Flare, one under Windows' shell, and one under a process this user cannot read (a system service) are
/// served.
#[test]
fn the_client_check_fails_closed() {
    use flare_session_bridge::link::{ProcFacts, UNDER_FLARE, client_refusal};
    use std::collections::HashMap;

    let parents: HashMap<u32, u32> = [
        (10, 1),
        (20, 10),
        (30, 20),
        (40, 5),
        (41, 5),
        (42, 20),
        (43, 10),
        (44, 45),
        (45, 6),
        (46, 47),
        (47, 4),
        (48, 2),
        (7, 8),
        (8, 7),
    ]
    .into();
    let born = |pid: u32| -> Option<u64> {
        match pid {
            10 => Some(100),
            20 => Some(200),
            30 => Some(300),
            40 => Some(400),
            41 => Some(50),
            42 => Some(150),
            43 => Some(50),
            44 => Some(600),
            45 => Some(500),
            46 => Some(700),
            7 | 8 => Some(700),
            _ => None,
        }
    };
    let is_shell = |pid: u32| pid == 45;
    let f = ProcFacts {
        parents: &parents,
        born: &born,
        is_shell: &is_shell,
    };
    let verdict = |pid| client_refusal(&f, pid, 10);
    assert_eq!(verdict(30).as_deref(), Some(UNDER_FLARE));
    assert_eq!(verdict(20).as_deref(), Some(UNDER_FLARE));
    assert_eq!(verdict(10).as_deref(), Some(UNDER_FLARE));
    for refused in [40, 42, 99, 48, 7] {
        assert!(verdict(refused).is_some(), "{refused} is refused");
    }
    for served in [41, 43, 44, 46] {
        assert_eq!(verdict(served), None, "{served} is served");
    }
}

/// Rule 1451, on real processes: a program this test starts is under it (refused), the test itself is not under a
/// program started after it (served), and an orphan made after it (its starter, `cmd /c start`, has ended) is refused.
#[cfg(windows)]
#[test]
fn real_children_and_orphans_are_refused() {
    use flare_session_bridge::link::{UNDER_FLARE, live_parents, live_refusal};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let quiet = |c: &mut Command| {
        c.creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    };
    let me = std::process::id();
    let mut child = {
        let mut c = Command::new("ping");
        c.args(["-n", "30", "127.0.0.1"]);
        quiet(&mut c);
        c.spawn().unwrap()
    };
    assert_eq!(live_refusal(child.id(), me).as_deref(), Some(UNDER_FLARE));
    assert_eq!(
        live_refusal(me, child.id()),
        None,
        "the test is not under a younger program"
    );
    let _ = child.kill();
    let _ = child.wait();

    // Windows gives pids out again, so a program that was here before may name the starter's pid as its own (ended)
    // parent. Such a one is no orphan of ours: it is older than this test, and it must never be ended below.
    let before = live_parents().unwrap();
    let mut starter = {
        let mut c = Command::new("cmd.exe");
        c.raw_arg(r#"/d /c start "" /b ping -n 30 127.0.0.1"#);
        quiet(&mut c);
        c.spawn().unwrap()
    };
    let starter_pid = starter.id();
    let _ = starter.wait();
    // Its handle too: the pid stays taken while one is open.
    drop(starter);
    let deadline = Instant::now() + Duration::from_secs(10);
    let orphan = loop {
        let found = live_parents()
            .unwrap()
            .into_iter()
            .find(|(pid, parent)| *parent == starter_pid && !before.contains_key(pid))
            .map(|(pid, _)| pid);
        if let Some(pid) = found {
            break pid;
        }
        assert!(Instant::now() < deadline, "the orphan never showed");
        std::thread::sleep(Duration::from_millis(50));
    };
    // An ended process can stand in the list for a moment more. The orphan is then still under this test, which is a
    // refusal too, so only the words are waited for: an answer that serves it ends the wait and fails.
    let why = loop {
        let why = live_refusal(orphan, me);
        if why.as_deref() != Some(UNDER_FLARE) || Instant::now() >= deadline {
            break why;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = Command::new("taskkill")
        .args(["/F", "/PID", &orphan.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let why = why.expect("an orphan made after Flare is refused");
    assert!(why.contains("starter has ended"), "{why}");
}

/// Rule 1952, on real processes on a Mac: a program this test starts is under it (refused), the test itself is not
/// under a program started after it (served), and an orphan made after it (its starter, `sh`, has ended, so launchd
/// adopted it) is refused. Without launchd counted as an ended starter the orphan's walk would reach launchd, which
/// this user cannot read, and be served.
#[cfg(target_os = "macos")]
#[test]
fn real_children_and_orphans_are_refused_on_a_mac() {
    use flare_session_bridge::link::{UNDER_FLARE, live_refusal};
    use std::io::Read;
    use std::process::{Command, Stdio};

    let me = std::process::id();
    let mut child = Command::new("/bin/sleep")
        .arg("30")
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    assert_eq!(live_refusal(child.id(), me).as_deref(), Some(UNDER_FLARE));
    assert_eq!(
        live_refusal(me, child.id()),
        None,
        "the test is not under a younger program"
    );
    let _ = child.kill();
    let _ = child.wait();

    // `sh` starts sleep in the background, says its pid and ends: launchd adopts the sleep.
    let mut starter = Command::new("/bin/sh")
        .args(["-c", "/bin/sleep 30 </dev/null >/dev/null 2>&1 & echo $!"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = String::new();
    starter
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    let _ = starter.wait();
    let orphan: u32 = out.trim().parse().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while flare_proc::stat(orphan).map(|s| s.ppid) != Some(1) {
        assert!(
            std::time::Instant::now() < deadline,
            "launchd never adopted the orphan"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let why = live_refusal(orphan, me);
    // SAFETY: the pid is the sleep this test started; plain values in.
    unsafe { libc::kill(orphan as i32, libc::SIGKILL) };
    let why = why.expect("an orphan made after Flare is refused");
    assert!(why.contains("starter has ended"), "{why}");
}
