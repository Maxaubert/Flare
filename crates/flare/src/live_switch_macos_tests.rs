//! The keychain slots against scratch items only (rules 1931 to 1933): a service "Flare test <random>" made and
//! deleted by each test, never Claude Code's own item. The keychain's dialogs are switched off for the test, so a
//! call that would ask fails instead.

#[cfg(test)]
use super::*;
use crate::live_switch::{
    CREDS, Done, Fail, Live, LiveSlot, STATE, Watch, Watched, make_live, parked_dir,
};
use std::fs;
use std::path::PathBuf;

const A: &[u8] = br#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-FAKE-A","refreshToken":"sk-ant-ort01-FAKE-A"}}"#;
const B: &[u8] = br#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-FAKE-B","refreshToken":"sk-ant-ort01-FAKE-B"}}"#;
const A2: &[u8] = br#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-FAKE-A2","refreshToken":"sk-ant-ort01-FAKE-A2"}}"#;

/// Scratch items, deleted when dropped.
struct Scratch {
    items: Items,
    made: std::sync::Mutex<Vec<Item>>,
    _quiet: security_framework::os::macos::keychain::KeychainUserInteractionLock,
}

impl Scratch {
    fn new() -> Scratch {
        let mut r = [0u8; 6];
        getrandom::getrandom(&mut r).unwrap();
        let hex: String = r.iter().map(|b| format!("{b:02x}")).collect();
        Scratch {
            items: Items {
                service: format!("Flare test {hex}"),
                account: "flare-test".into(),
            },
            made: std::sync::Mutex::new(Vec::new()),
            _quiet: security_framework::os::macos::keychain::SecKeychain::disable_user_interaction(
            )
            .unwrap(),
        }
    }

    /// An item of this scratch set that a test made: deleted at the end.
    fn track(&self, i: Item) -> Item {
        self.made.lock().unwrap().push(i.clone());
        i
    }

    /// The live item, made with `bytes` (as Claude Code's sign-in would).
    fn live_with(&self, bytes: &[u8]) -> Item {
        let maker = Item {
            create: true,
            ..self.items.live()
        };
        maker.write(bytes).unwrap();
        self.track(self.items.live())
    }

    /// Takes the live item away (as signing out of Claude Code would).
    fn drop_live(&self) {
        Item {
            create: true,
            ..self.items.live()
        }
        .remove()
        .unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for i in self.made.lock().unwrap().iter() {
            // A maker: the live item is never deleted through its own handle.
            let _ = Item {
                create: true,
                ..i.clone()
            }
            .remove();
        }
    }
}

#[test]
fn a_parked_folders_item_is_named_as_claude_code_names_it() {
    let s = parked_service(
        SERVICE,
        std::path::Path::new("/Users/x/.flare/accounts/claude/3fa9c2d1"),
    );
    let (base, hex) = s.rsplit_once('-').unwrap();
    assert_eq!(base, "Claude Code-credentials");
    assert_eq!(hex.len(), 8);
    assert!(
        hex.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
    assert_eq!(Items::real().unwrap().service, SERVICE);
    assert!(!Items::real().unwrap().account.is_empty());
}

#[test]
#[should_panic(expected = "real keychain item")]
fn a_test_can_never_touch_the_real_item() {
    let _ = Items::real().unwrap().live().read();
}

/// Rule 1932: an item is read and written byte for byte; the live one is only ever changed, never made or deleted.
#[test]
fn an_item_round_trips_and_the_live_one_is_never_made() {
    let s = Scratch::new();
    let live = s.track(s.items.live());
    assert_eq!(live.read().unwrap(), None);
    assert!(live.write(A).is_err(), "never made");
    assert_eq!(live.read().unwrap(), None);
    assert_eq!(live.stamp(), None);
    let live = s.live_with(A);
    assert_eq!(live.read().unwrap().as_deref(), Some(A));
    live.write(B).unwrap();
    assert_eq!(live.read().unwrap().as_deref(), Some(B));
    let st = live.stamp().expect("a stamp from the attributes");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert!((now - st).abs() < 120, "the stamp is the modification time");
    let parked = s.track(s.items.parked(std::path::Path::new("/tmp/flare-test")));
    parked.write(A2).unwrap();
    assert_eq!(
        parked.read().unwrap().as_deref(),
        Some(A2),
        "a parked item is made"
    );
    live.remove().unwrap();
    assert_eq!(
        live.read().unwrap().as_deref(),
        Some(B),
        "the live item is never deleted"
    );
    s.drop_live();
    assert_eq!(live.read().unwrap(), None);
    live.remove().unwrap();
}

fn ident(email: &str) -> serde_json::Value {
    serde_json::json!({"emailAddress": email, "accountUuid": format!("uuid-{email}")})
}

struct World {
    _t: tempfile::TempDir,
    live: Live,
    profile: PathBuf,
}

/// A temp home whose live login (a scratch item) is A, and a temp profile where B is parked (its scratch item).
fn world(s: &Scratch) -> World {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let profile = t.path().join("profile");
    let mut live = Live::of_home(&home);
    live.slot = LiveSlot::Keychain(s.items.clone());
    fs::create_dir_all(&home).unwrap();
    fs::write(
        &live.state,
        serde_json::to_vec(
            &serde_json::json!({"oauthAccount": ident("a@example.com"), "numStartups": 7}),
        )
        .unwrap(),
    )
    .unwrap();
    s.live_with(A);
    let b = parked_dir(&profile, "3fa9c2d1");
    fs::create_dir_all(&b).unwrap();
    s.track(s.items.parked(&b)).write(B).unwrap();
    fs::write(
        b.join(STATE),
        serde_json::to_vec(&serde_json::json!({"oauthAccount": ident("b@example.com")})).unwrap(),
    )
    .unwrap();
    s.track(s.items.parked(&parked_dir(&profile, "default")));
    World {
        _t: t,
        live,
        profile,
    }
}

fn email(w: &World) -> serde_json::Value {
    serde_json::from_slice::<serde_json::Value>(&fs::read(&w.live.state).unwrap()).unwrap()
        ["oauthAccount"]
        .clone()
}

/// Rules 1931 and 1932: a switch parks the live item's login under its owner, writes the incoming one into the live
/// item and reads it back; and back again. No login file is written.
#[test]
fn a_switch_moves_the_logins_through_the_keychain() {
    let s = Scratch::new();
    let w = world(&s);
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    assert_eq!(make_live(&w.live, Some(&def), &b), Ok(Done::Switched));
    assert_eq!(s.items.live().read().unwrap().as_deref(), Some(B));
    assert_eq!(s.items.parked(&def).read().unwrap().as_deref(), Some(A));
    assert_eq!(email(&w), ident("b@example.com"));
    assert!(!w.live.creds.exists() && !def.join(CREDS).exists() && !b.join(CREDS).exists());
    assert_eq!(make_live(&w.live, Some(&b), &def), Ok(Done::Switched));
    assert_eq!(s.items.live().read().unwrap().as_deref(), Some(A));
    assert_eq!(s.items.parked(&b).read().unwrap().as_deref(), Some(B));
    assert_eq!(email(&w), ident("a@example.com"));
}

/// Rule 1931: a failed identity write puts the live item's login back.
#[test]
fn a_failed_switch_puts_the_live_items_login_back() {
    let s = Scratch::new();
    let w = world(&s);
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    fs::write(&w.live.state, b"[1,2,3]").unwrap();
    assert_eq!(make_live(&w.live, Some(&def), &b), Err(Fail::Write));
    assert_eq!(s.items.live().read().unwrap().as_deref(), Some(A));
}

/// Rule 1932: with no live item there is no switch, and none is made.
#[test]
fn with_no_live_item_a_switch_fails_and_makes_none() {
    let s = Scratch::new();
    let w = world(&s);
    s.drop_live();
    let b = parked_dir(&w.profile, "3fa9c2d1");
    assert_eq!(make_live(&w.live, None, &b), Err(Fail::NoLiveLogin));
    assert_eq!(s.items.live().read().unwrap(), None);
    assert_eq!(email(&w), ident("a@example.com"));
}

/// Rules 1665 and 1933: a refresh of another account's token written into the live item is parked under that account
/// and the live account's login is put back.
#[test]
fn a_wrong_accounts_refresh_in_the_live_item_is_parked_and_put_right() {
    let s = Scratch::new();
    let w = world(&s);
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    make_live(&w.live, Some(&def), &b).unwrap();
    let mut watch = Watch::default();
    watch.seen(&w.live);
    let owner = |bytes: &[u8]| {
        let t = String::from_utf8_lossy(bytes);
        if t.contains("FAKE-A") {
            Some("a@example.com".to_string())
        } else {
            t.contains("FAKE-B").then(|| "b@example.com".to_string())
        }
    };
    let parked_of = |e: &str| (e == "a@example.com").then(|| ("default".to_string(), def.clone()));
    s.items.live().write(A2).unwrap();
    assert_eq!(
        watch.look(&w.live, &b, "b@example.com", &owner, &parked_of),
        Watched::Restored("default".into())
    );
    assert_eq!(s.items.live().read().unwrap().as_deref(), Some(B));
    assert_eq!(s.items.parked(&def).read().unwrap().as_deref(), Some(A2));
}
