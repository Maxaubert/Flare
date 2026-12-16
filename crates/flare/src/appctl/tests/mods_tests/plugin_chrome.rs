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
