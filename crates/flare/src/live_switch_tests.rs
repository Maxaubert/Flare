//! The live switch's tests (rules 1660 and 1665), on a temp home and a temp profile: never the real `~/.claude`.

#[cfg(test)]
use super::*;
use std::fs;

const A: &[u8] = br#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-FAKE-A","refreshToken":"sk-ant-ort01-FAKE-A"}}"#;
const B: &[u8] = br#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-FAKE-B","refreshToken":"sk-ant-ort01-FAKE-B"}}"#;
const A2: &[u8] = br#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-FAKE-A2","refreshToken":"sk-ant-ort01-FAKE-A2"}}"#;

fn ident(email: &str) -> Value {
    serde_json::json!({"emailAddress": email, "accountUuid": format!("uuid-{email}")})
}

struct World {
    _t: tempfile::TempDir,
    live: Live,
    profile: PathBuf,
}

/// A home whose live login is A (`a@example.com`, with other keys in `.claude.json`), and a profile where B is parked.
fn world() -> World {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let profile = t.path().join("profile");
    let live = Live::of_home(&home);
    fs::create_dir_all(live.creds.parent().unwrap()).unwrap();
    fs::write(&live.creds, A).unwrap();
    fs::write(
        &live.state,
        serde_json::to_vec(&serde_json::json!({"oauthAccount": ident("a@example.com"), "numStartups": 7, "projects": {"x": 1}}))
            .unwrap(),
    )
    .unwrap();
    let b = parked_dir(&profile, "3fa9c2d1");
    fs::create_dir_all(&b).unwrap();
    fs::write(b.join(CREDS), B).unwrap();
    fs::write(
        b.join(STATE),
        serde_json::to_vec(
            &serde_json::json!({"oauthAccount": ident("b@example.com"), "theme": "dark"}),
        )
        .unwrap(),
    )
    .unwrap();
    World {
        _t: t,
        live,
        profile,
    }
}

fn state(p: &Path) -> Value {
    serde_json::from_slice(&fs::read(p).unwrap()).unwrap()
}

fn accounts() -> Vec<(String, Option<String>)> {
    vec![
        ("default".into(), Some("a@example.com".into())),
        ("3fa9c2d1".into(), Some("b@example.com".into())),
        ("5be0a7c4".into(), None),
    ]
}

#[test]
fn the_live_logins_owner_is_found_by_the_identitys_email_and_never_guessed() {
    let a = accounts();
    assert_eq!(outgoing(false, None, "3fa9c2d1", &a), Ok(Outgoing::Nobody));
    assert_eq!(
        outgoing(true, Some("A@Example.com"), "3fa9c2d1", &a),
        Ok(Outgoing::Another("default".into()))
    );
    assert_eq!(
        outgoing(true, Some("b@example.com"), "3fa9c2d1", &a),
        Ok(Outgoing::Target)
    );
    assert_eq!(
        outgoing(true, None, "3fa9c2d1", &a),
        Err(Fail::OwnerUnknown)
    );
    assert_eq!(
        outgoing(true, Some("stranger@example.com"), "3fa9c2d1", &a),
        Err(Fail::OwnerUnknown)
    );
    assert_eq!(
        email_in(r#"{"oauthAccount":{"emailAddress":" Max@Example.com "}}"#).as_deref(),
        Some("max@example.com")
    );
    assert_eq!(email_in(r#"{"oauthAccount":{}}"#), None);
    assert_eq!(email_in("not json"), None);
}

/// Rule 1660: a switch parks the live login under its owner, writes the incoming one and its identity, and leaves
/// every other key of `~/.claude.json` as it was.
#[test]
fn a_switch_parks_the_outgoing_login_and_makes_the_incoming_one_live() {
    let w = world();
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    assert_eq!(make_live(&w.live, Some(&def), &b), Ok(Done::Switched));
    assert_eq!(fs::read(&w.live.creds).unwrap(), B);
    let st = state(&w.live.state);
    assert_eq!(st["oauthAccount"], ident("b@example.com"));
    assert_eq!(st["numStartups"], 7, "other keys kept");
    assert_eq!(st["projects"]["x"], 1);
    assert_eq!(fs::read(def.join(CREDS)).unwrap(), A, "A parked");
    assert_eq!(
        state(&def.join(STATE))["oauthAccount"],
        ident("a@example.com")
    );
    // And back: B's live login (refreshed meanwhile) is parked, A is live again.
    fs::write(
        &w.live.creds,
        A2.iter()
            .map(|c| if *c == b'A' { b'B' } else { *c })
            .collect::<Vec<u8>>(),
    )
    .unwrap();
    let b_refreshed = fs::read(&w.live.creds).unwrap();
    assert_eq!(make_live(&w.live, Some(&b), &def), Ok(Done::Switched));
    assert_eq!(fs::read(&w.live.creds).unwrap(), A);
    assert_eq!(
        fs::read(b.join(CREDS)).unwrap(),
        b_refreshed,
        "a refreshed token is never lost"
    );
    assert_eq!(state(&w.live.state)["oauthAccount"], ident("a@example.com"));
    assert_eq!(
        state(&b.join(STATE))["theme"],
        "dark",
        "the parked file's other keys kept"
    );
}

#[test]
fn switching_to_the_live_account_parks_it_again_and_changes_nothing_live() {
    let w = world();
    let def = parked_dir(&w.profile, "default");
    fs::create_dir_all(&def).unwrap();
    assert_eq!(make_live(&w.live, Some(&def), &def), Ok(Done::AlreadyLive));
    assert_eq!(fs::read(&w.live.creds).unwrap(), A);
    assert_eq!(fs::read(def.join(CREDS)).unwrap(), A);
}

/// Rule 1665: an account with no parked login or identity is never made live, and nothing changes.
#[test]
fn an_account_with_no_parked_login_or_identity_is_refused_untouched() {
    let w = world();
    let def = parked_dir(&w.profile, "default");
    let empty = parked_dir(&w.profile, "5be0a7c4");
    fs::create_dir_all(&empty).unwrap();
    assert_eq!(
        make_live(&w.live, Some(&def), &empty),
        Err(Fail::NotSignedIn)
    );
    fs::write(empty.join(CREDS), B).unwrap();
    assert_eq!(
        make_live(&w.live, Some(&def), &empty),
        Err(Fail::NoIdentity)
    );
    assert_eq!(fs::read(&w.live.creds).unwrap(), A);
    assert_eq!(state(&w.live.state)["oauthAccount"], ident("a@example.com"));
    assert!(!def.join(CREDS).exists(), "nothing parked either");
}

/// Rule 1665: a failed write puts the old login and identity back.
#[test]
fn a_failed_identity_write_rolls_the_login_back() {
    let w = world();
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    // `~/.claude.json` is not a JSON object: the identity cannot be merged in.
    fs::write(&w.live.state, b"[1,2,3]").unwrap();
    assert_eq!(make_live(&w.live, Some(&def), &b), Err(Fail::Write));
    assert_eq!(fs::read(&w.live.creds).unwrap(), A, "the login put back");
    assert_eq!(fs::read(&w.live.state).unwrap(), b"[1,2,3]");
}

#[test]
fn a_failed_login_write_leaves_the_live_files_as_they_were() {
    let w = world();
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    // The live login's place is a folder: the rename fails.
    fs::remove_file(&w.live.creds).unwrap();
    fs::create_dir_all(w.live.creds.join("x")).unwrap();
    assert_eq!(make_live(&w.live, None, &b), Err(Fail::Write));
    assert!(w.live.creds.is_dir());
    assert_eq!(state(&w.live.state)["oauthAccount"], ident("a@example.com"));
    let _ = def;
}

#[test]
fn with_nobody_live_the_incoming_login_is_written() {
    let w = world();
    fs::remove_file(&w.live.creds).unwrap();
    fs::remove_file(&w.live.state).unwrap();
    let b = parked_dir(&w.profile, "3fa9c2d1");
    assert_eq!(make_live(&w.live, None, &b), Ok(Done::Switched));
    assert_eq!(fs::read(&w.live.creds).unwrap(), B);
    assert_eq!(state(&w.live.state)["oauthAccount"], ident("b@example.com"));
}

fn owner(b: &[u8]) -> Option<String> {
    let s = String::from_utf8_lossy(b);
    if s.contains("FAKE-A") {
        Some("a@example.com".into())
    } else if s.contains("FAKE-B") {
        Some("b@example.com".into())
    } else {
        None
    }
}

/// Rule 1665: a session still on the old account refreshed its token into the live file: those bytes are parked under
/// their account and the live account's login is back.
#[test]
fn a_wrong_accounts_refresh_is_parked_and_the_live_account_restored() {
    let w = world();
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    make_live(&w.live, Some(&def), &b).unwrap();
    let mut watch = Watch::default();
    watch.seen(&w.live);
    let parked_of = |e: &str| (e == "a@example.com").then(|| ("default".to_string(), def.clone()));
    assert_eq!(
        watch.look(&w.live, &b, "b@example.com", &owner, &parked_of),
        Watched::Same
    );
    fs::write(&w.live.creds, A2).unwrap();
    assert_eq!(
        watch.look(&w.live, &b, "b@example.com", &owner, &parked_of),
        Watched::Restored("default".into())
    );
    assert_eq!(
        fs::read(def.join(CREDS)).unwrap(),
        A2,
        "A's refreshed login parked"
    );
    assert_eq!(fs::read(&w.live.creds).unwrap(), B, "B live again");
    assert_eq!(
        watch.look(&w.live, &b, "b@example.com", &owner, &parked_of),
        Watched::Same
    );
}

#[test]
fn the_live_accounts_own_refresh_is_parked_and_an_unsure_owner_touches_nothing() {
    let w = world();
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    make_live(&w.live, Some(&def), &b).unwrap();
    let mut watch = Watch::default();
    watch.seen(&w.live);
    let none = |_: &str| None;
    let b2 = br#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-FAKE-B2"}}"#;
    fs::write(&w.live.creds, b2).unwrap();
    assert_eq!(
        watch.look(&w.live, &b, "b@example.com", &owner, &none),
        Watched::Kept
    );
    assert_eq!(fs::read(b.join(CREDS)).unwrap(), b2);
    let unknown = br#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-SOMEONE"}}"#;
    fs::write(&w.live.creds, unknown).unwrap();
    assert_eq!(
        watch.look(&w.live, &b, "b@example.com", &owner, &none),
        Watched::Unsure
    );
    assert_eq!(
        fs::read(&w.live.creds).unwrap(),
        unknown,
        "never overwritten when unsure"
    );
    assert_eq!(fs::read(b.join(CREDS)).unwrap(), b2);
}

#[test]
fn a_log_fingerprint_is_eight_hex() {
    let f = fp8(A);
    assert_eq!(f.len(), 8);
    assert!(f.bytes().all(|c| c.is_ascii_hexdigit()));
    assert!(!f.contains("FAKE"));
}
