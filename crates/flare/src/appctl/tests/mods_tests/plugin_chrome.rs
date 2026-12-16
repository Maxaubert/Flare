//! A plugin's tint of the top bar and its limit on the tabs' programs (2026-12-16, rules 1680 and 1682):
//! `chrome.tint` needs `chrome` and takes a colour of Flare's list by name; `limits.set` and `limits.clear` need
//! `limits`; the newest of each wins, and a plugin turned off takes its tint and its limit with it. The plugins are real
//! folders, the hub and the dispatcher the real ones, the background pages the fake browser's. No limiter runs here
//! (the tests' AppCtl has none): the picks are what is checked, and `flare-term`'s own tests hold the limiter.

use super::*;
use crate::BarTint;
use slint::Global;

fn chrome_plugin(root: &Path, id: &str, perms: &[&str]) {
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

fn tinted(f: &Fx) -> (bool, i32) {
    let b = BarTint::get(&f.h.comp);
    (b.get_on(), b.get_kind())
}

#[test]
fn chrome_tint_takes_a_colour_by_name_and_the_newest_tint_wins_until_its_plugin_goes() {
    let (f, _a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| {
        chrome_plugin(r, "first", &["chrome"]);
        chrome_plugin(r, "second", &["chrome"]);
        chrome_plugin(r, "plain", &["tabs"]);
    });
    for id in ["first", "second", "plain"] {
        turn(&f, id, true);
        bg_up(&f, &slot, id);
    }
    let tint = |id, n, p: Value| bg_call(&f, &slot, id, n, "chrome.tint", p);
    assert_eq!(tinted(&f), (false, 0));

    let r = tint("first", 1, json!({"color": "accent"}));
    assert_eq!(r["result"], json!({"color": "accent"}), "{r}");
    assert_eq!(tinted(&f), (true, 1));
    // Bad params change nothing: a hex, an unknown name, both or neither, a field of its own.
    for (n, p, says) in [
        (
            2,
            json!({"color": "#ff8800"}),
            "one of accent, warn, danger",
        ),
        (3, json!({"color": "orange"}), "one of accent, warn, danger"),
        (4, json!({"color": "accent", "off": true}), "not both"),
        (5, json!({}), "color is required"),
        (
            6,
            json!({"color": "accent", "glow": 1}),
            "glow is not a field",
        ),
    ] {
        let r = tint("first", n, p);
        assert_eq!(code_of(&r), "bad_params", "{r}");
        let msg = r["error"]["message"].as_str().unwrap();
        assert!(msg.contains(says), "{msg}");
    }
    assert_eq!(tinted(&f), (true, 1));
    // Without the permission: forbidden.
    let r = tint("plain", 1, json!({"color": "accent"}));
    assert_eq!(code_of(&r), "forbidden", "{r}");

    // The newest wins; its off gives the older one back.
    let r = tint("second", 1, json!({"color": "danger"}));
    assert_eq!(r["result"]["color"], "danger", "{r}");
    assert_eq!(tinted(&f), (true, 3));
    let r = tint("second", 2, json!({"off": true}));
    assert_eq!(
        r["result"],
        json!({"cleared": true, "color": "accent"}),
        "{r}"
    );
    assert_eq!(tinted(&f), (true, 1));
    tint("second", 3, json!({"color": "warn"}));
    assert_eq!(tinted(&f), (true, 2));

    // A plugin turned off takes its tint with it.
    turn(&f, "second", false);
    assert_eq!(tinted(&f), (true, 1));
    turn(&f, "first", false);
    assert_eq!(tinted(&f), (false, 0), "no plugin tints: the bar is plain");
}

#[test]
fn limits_need_their_permission_a_cap_in_range_and_go_with_their_plugin() {
    let (f, _a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| {
        chrome_plugin(r, "game", &["limits"]);
        chrome_plugin(r, "other", &["limits"]);
        chrome_plugin(r, "plain", &["chrome"]);
    });
    for id in ["game", "other", "plain"] {
        turn(&f, id, true);
        bg_up(&f, &slot, id);
    }
    let call = |id, n, m, p: Value| bg_call(&f, &slot, id, n, m, p);
    let now = |f: &Fx| f.ctl.borrow().limit_picks.now();

    let r = call("game", 1, "limits.set", json!({"cpu": 25}));
    if !flare_term::limits::Limiter::supported() {
        // Off Windows the limit is unavailable, and nothing is kept.
        assert_eq!(code_of(&r), "unavailable", "{r}");
        assert_eq!(now(&f), None);
        return;
    }
    assert_eq!(r["result"], json!({"cpu": 25}), "{r}");
    assert_eq!(now(&f), Some(25));
    for (n, p) in [
        (2, json!({"cpu": 4})),
        (3, json!({"cpu": 101})),
        (4, json!({"cpu": "25"})),
        (5, json!({})),
        (6, json!({"cpu": 25, "who": "x"})),
    ] {
        let r = call("game", n, "limits.set", p);
        assert_eq!(code_of(&r), "bad_params", "{r}");
    }
    assert_eq!(now(&f), Some(25));
    for (n, m) in [(1, "limits.set"), (2, "limits.clear")] {
        let r = call("plain", n, m, json!({"cpu": 25}));
        assert_eq!(code_of(&r), "forbidden", "{r}");
    }
    // The newest wins; a clear gives the older one back.
    call("other", 1, "limits.set", json!({"cpu": 50}));
    assert_eq!(now(&f), Some(50));
    let r = call("other", 2, "limits.clear", json!({}));
    assert_eq!(r["result"], json!({"cleared": true, "cpu": 25}), "{r}");
    call("other", 3, "limits.set", json!({"cpu": 10}));
    // Turned off, each takes its own with it.
    turn(&f, "other", false);
    assert_eq!(now(&f), Some(25));
    turn(&f, "game", false);
    assert_eq!(
        now(&f),
        None,
        "no plugin holds a limit: nothing is held back"
    );
}

/// Rules 1680 and 1682: the person holds `limits` (or `chrome`) back on the plugin's details sheet while it holds a
/// limit and a tint: both go at once (its token is renewed and its pages restart), and a set without the permission is
/// forbidden after.
#[test]
fn holding_a_permission_back_in_settings_lifts_the_limit_and_the_tint() {
    let (f, _a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| chrome_plugin(r, "game", &["chrome", "limits"]));
    turn(&f, "game", true);
    bg_up(&f, &slot, "game");
    let held = flare_term::limits::Limiter::supported();
    bg_call(
        &f,
        &slot,
        "game",
        1,
        "chrome.tint",
        json!({"color": "accent"}),
    );
    if held {
        bg_call(&f, &slot, "game", 2, "limits.set", json!({"cpu": 25}));
        assert_eq!(f.ctl.borrow().limit_picks.now(), Some(25));
    }
    assert_eq!(tinted(&f), (true, 1));
    for key in ["limits", "chrome"] {
        if key == "chrome" {
            // Its page started again without `limits`: it tints once more, then `chrome` is held back too.
            bg_call(
                &f,
                &slot,
                "game",
                3,
                "chrome.tint",
                json!({"color": "warn"}),
            );
            assert_eq!(tinted(&f), (true, 2));
        }
        mods_msg(
            &f,
            ModsMsg::SetChoice {
                id: "game".into(),
                key: key.into(),
                value: "off".into(),
            },
        );
        f.pump();
        assert_eq!(
            f.ctl.borrow().limit_picks.now(),
            None,
            "{key} off: no limit"
        );
        assert_eq!(tinted(&f), (false, 0), "{key} off: the bar is plain");
        bg_up(&f, &slot, "game");
        let (m, p) = if key == "limits" {
            ("limits.set", json!({"cpu": 25}))
        } else {
            ("chrome.tint", json!({"color": "accent"}))
        };
        let r = bg_call(&f, &slot, "game", 10, m, p);
        assert_eq!(code_of(&r), "forbidden", "{key} held back: {r}");
    }
}

#[test]
fn the_agent_never_tints_the_bar_or_limits_the_tabs() {
    let (f, a, _b) = two_tabs();
    let _slot = with_fake(&f);
    let w = world(&f, |_| {});
    for m in [Method::ChromeTint, Method::LimitsSet, Method::LimitsClear] {
        let rx = call_on_thread(
            &w.dispatcher,
            agent_in(&a),
            m,
            json!({"color": "accent", "cpu": 25}),
        );
        let r = answer_of(&f, &rx).unwrap_err();
        assert_eq!(r.code, code::FORBIDDEN, "{}", m.name());
    }
    assert_eq!(tinted(&f), (false, 0));
}

#[test]
fn taking_a_tint_or_a_limit_away_is_never_refused_for_rate() {
    let (f, _a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| chrome_plugin(r, "game", &["chrome", "limits"]));
    turn(&f, "game", true);
    bg_up(&f, &slot, "game");
    let call = |n, m, p: Value| bg_call(&f, &slot, "game", n, m, p);
    // Spend the tint's second, then take the tint away: it goes.
    let mut limited = false;
    for n in 0..40u64 {
        let c = if n % 2 == 0 { "accent" } else { "warn" };
        if code_of(&call(n, "chrome.tint", json!({"color": c}))) == "rate_limited" {
            limited = true;
            break;
        }
    }
    assert!(limited, "the tint's rate holds");
    let r = call(100, "chrome.tint", json!({"off": true}));
    assert_eq!(r["result"]["cleared"], true, "{r}");
    assert_eq!(tinted(&f), (false, 0));
    if !flare_term::limits::Limiter::supported() {
        return;
    }
    let mut limited = false;
    for n in 0..20u64 {
        let cpu = if n % 2 == 0 { 25 } else { 50 };
        if code_of(&call(200 + n, "limits.set", json!({"cpu": cpu}))) == "rate_limited" {
            limited = true;
            break;
        }
    }
    assert!(limited, "the limit's rate holds");
    for n in 0..5u64 {
        let r = call(300 + n, "limits.clear", json!({}));
        assert_eq!(code_of(&r), "", "a clear is never refused: {r}");
    }
    assert_eq!(f.ctl.borrow().limit_picks.now(), None);
}

#[test]
fn a_background_page_that_crashes_takes_its_tint_and_its_limit_with_it() {
    let (f, _a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| chrome_plugin(r, "game", &["chrome", "limits"]));
    turn(&f, "game", true);
    bg_up(&f, &slot, "game");
    bg_call(
        &f,
        &slot,
        "game",
        1,
        "chrome.tint",
        json!({"color": "accent"}),
    );
    let held = flare_term::limits::Limiter::supported();
    if held {
        bg_call(&f, &slot, "game", 2, "limits.set", json!({"cpu": 25}));
        assert_eq!(f.ctl.borrow().limit_picks.now(), Some(25));
    }
    assert_eq!(tinted(&f), (true, 1));
    bg_say(
        &slot,
        "game",
        WebEvent::Gone {
            tab: "game".into(),
            why: "crashed".into(),
        },
    );
    f.pump();
    assert_eq!(tinted(&f), (false, 0), "the crashed page's tint went");
    assert_eq!(f.ctl.borrow().limit_picks.now(), None, "and its limit");
}

/// Rule 1682 end to end on Windows: the window's real limiter, with a dummy tree of the test's own as the tabs' shells,
/// holds the dummy's program back when the plugin sets a limit, and puts it back when the plugin is turned off.
#[cfg(windows)]
#[test]
fn the_real_limiter_holds_a_tabs_program_and_lets_go_when_the_plugin_goes() {
    use flare_term::limits::{Limiter, Proc, descendants, table};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const IDLE: u32 = 0x40;
    /// The test's own dummy tree, ended by pid when the test ends, passed or not.
    struct Dummy(std::process::Child, Option<u32>);
    impl Drop for Dummy {
        fn drop(&mut self) {
            if let Some(p) = self.1.and_then(Proc::open) {
                // SAFETY: a live handle to the test's own dummy.
                unsafe { windows_sys::Win32::System::Threading::TerminateProcess(p.raw(), 1) };
            }
            let _ = self.0.kill();
            let _ = self.0.wait(); // sync-ok: test code only
        }
    }
    // sync-ok: test code only, a dummy tree of the test's own
    let child = Command::new("cmd.exe")
        .args(["/d", "/c", "ping -n 60 127.0.0.1 >nul"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn()
        .expect("cmd starts");
    let root = child.id();
    let mut dummy = Dummy(child, None);
    let started = Instant::now();
    let kid = loop {
        if let Some(&k) = descendants(&table(), &[root], &|_| 0).first() {
            break k;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "ping started");
        std::thread::sleep(Duration::from_millis(20)); // sync-ok: test code only
    };
    dummy.1 = Some(kid);
    let ping = Proc::open(kid).expect("open ping");
    // Its own class: normal here, below normal on a CI runner (it takes the test runner's).
    let own = ping.class();
    assert_ne!(own, IDLE);

    let (f, _a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| chrome_plugin(r, "game", &["limits"]));
    f.ctl.borrow_mut().limiter = Some(Limiter::new(Box::new(move || vec![root])));
    turn(&f, "game", true);
    bg_up(&f, &slot, "game");
    let r = bg_call(&f, &slot, "game", 1, "limits.set", json!({"cpu": 25}));
    assert_eq!(r["result"], json!({"cpu": 25}), "{r}");
    let applied = |f: &Fx| f.ctl.borrow().limiter.as_ref().unwrap().applied();
    let wait = |what: &str, ok: &dyn Fn() -> bool| {
        let t = Instant::now();
        while !ok() {
            assert!(t.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(20)); // sync-ok: test code only
        }
    };
    wait("the cap is on", &|| applied(&f) == Some(25));
    wait("the program is held", &|| ping.class() == IDLE);

    turn(&f, "game", false);
    wait("the cap is lifted", &|| applied(&f).is_none());
    wait("the program is back", &|| ping.class() == own);

    drop(dummy);
}
