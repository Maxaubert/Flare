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

// ---- review (2026-12-16): what a break-it pass found ----

/// A hook on a path.
type PathHook = Option<Box<dyn Fn(&Path)>>;

thread_local! {
    /// Runs right before `~/.claude.json` is read for the identity merge: a running Claude session's write.
    static BEFORE_STATE: std::cell::RefCell<PathHook> = const { std::cell::RefCell::new(None) };
}

/// Called by `set_identity` in tests only.
pub(super) fn before_state_write(path: &Path) {
    BEFORE_STATE.with(|h| {
        if let Some(f) = h.borrow().as_ref() {
            f(path);
        }
    });
}

/// A running session writes `~/.claude.json` while a switch runs: its write is kept, the identity is the incoming one.
#[test]
fn a_sessions_write_to_claude_json_during_a_switch_is_kept() {
    let w = world();
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    BEFORE_STATE.with(|h| {
        *h.borrow_mut() = Some(Box::new(|p: &Path| {
            let mut v: Value = serde_json::from_slice(&fs::read(p).unwrap()).unwrap();
            v["numStartups"] = 8.into();
            v["tipsHistory"] = serde_json::json!({"t": 1});
            fs::write(p, serde_json::to_vec(&v).unwrap()).unwrap();
        }));
    });
    let r = make_live(&w.live, Some(&def), &b);
    BEFORE_STATE.with(|h| *h.borrow_mut() = None);
    assert_eq!(r, Ok(Done::Switched));
    let st = state(&w.live.state);
    assert_eq!(st["oauthAccount"], ident("b@example.com"));
    assert_eq!(st["numStartups"], 8, "the session's write kept");
    assert_eq!(st["tipsHistory"]["t"], 1);
}

/// A failed identity write puts back the identity only: what a session wrote meanwhile stays.
#[test]
fn a_failed_switch_puts_back_the_identity_and_keeps_a_sessions_write() {
    let w = world();
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    BEFORE_STATE.with(|h| {
        *h.borrow_mut() = Some(Box::new(|p: &Path| {
            // The session's write, then the state file's place is taken by a folder for the merge (a write failure).
            let mut v: Value = serde_json::from_slice(&fs::read(p).unwrap()).unwrap();
            if v.get("fresh").is_none() {
                v["fresh"] = true.into();
                fs::write(p, serde_json::to_vec(&v).unwrap()).unwrap();
                let mut tmp = p.as_os_str().to_os_string();
                tmp.push(format!(".flare-{}.tmp", std::process::id()));
                fs::create_dir_all(PathBuf::from(tmp).join("x")).unwrap();
            }
        }));
    });
    let r = make_live(&w.live, Some(&def), &b);
    BEFORE_STATE.with(|h| *h.borrow_mut() = None);
    assert_eq!(r, Err(Fail::Write));
    assert_eq!(fs::read(&w.live.creds).unwrap(), A, "the login put back");
    let st = state(&w.live.state);
    assert_eq!(st["oauthAccount"], ident("a@example.com"));
    assert_eq!(st["fresh"], true, "the session's write kept");
}

/// The parked bytes tell the owner before a stale identity does.
#[test]
fn a_live_login_that_is_a_parked_copy_belongs_to_that_account() {
    let a = accounts();
    let parked = vec![
        ("default".to_string(), Some(A.to_vec())),
        ("3fa9c2d1".to_string(), Some(B.to_vec())),
        ("5be0a7c4".to_string(), None),
    ];
    // The identity says A (stale), the bytes are B's parked copy.
    assert_eq!(
        outgoing_of(Some(B), Some("a@example.com"), "default", &a, &parked),
        Ok(Outgoing::Another("3fa9c2d1".into()))
    );
    assert_eq!(
        outgoing_of(Some(B), Some("a@example.com"), "3fa9c2d1", &a, &parked),
        Ok(Outgoing::Target)
    );
    // No parked copy matches (a refreshed token): the identity decides, as before.
    assert_eq!(
        outgoing_of(Some(A2), Some("a@example.com"), "3fa9c2d1", &a, &parked),
        Ok(Outgoing::Another("default".into()))
    );
    // Two accounts with the same bytes: not certain, so the identity decides.
    let twice = vec![
        ("default".to_string(), Some(B.to_vec())),
        ("3fa9c2d1".to_string(), Some(B.to_vec())),
    ];
    assert_eq!(owner_by_bytes(B, &twice), None);
    assert_eq!(
        outgoing_of(None, None, "3fa9c2d1", &a, &parked),
        Ok(Outgoing::Nobody)
    );
}

/// An owner that cannot be told is asked about once per change of the file, never at every look.
#[test]
fn an_unknown_owner_is_asked_once_per_change() {
    let w = world();
    let b = parked_dir(&w.profile, "3fa9c2d1");
    let calls = std::cell::Cell::new(0);
    let nobody = |_: &[u8]| {
        calls.set(calls.get() + 1);
        None
    };
    let none = |_: &str| None;
    let mut watch = Watch::default();
    assert_eq!(
        watch.look(&w.live, &b, "b@example.com", &nobody, &none),
        Watched::Unsure
    );
    for _ in 0..3 {
        assert_eq!(
            watch.look(&w.live, &b, "b@example.com", &nobody, &none),
            Watched::Same
        );
    }
    assert_eq!(calls.get(), 1);
    fs::write(&w.live.creds, A2).unwrap();
    let _ = watch.look(&w.live, &b, "b@example.com", &nobody, &none);
    assert_eq!(calls.get(), 2, "a new login is asked about");
}

/// Another Flare copy switched, or someone signed in by hand: login and identity both changed. The watch leaves it
/// alone (two copies never fight over the live login).
#[test]
fn a_login_whose_identity_changed_too_is_never_fought() {
    let w = world();
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    make_live(&w.live, Some(&def), &b).unwrap();
    let mut watch = Watch::default();
    watch.seen(&w.live);
    // The other copy makes A live again: its login and its identity.
    fs::write(&w.live.creds, A2).unwrap();
    let mut st = state(&w.live.state);
    st["oauthAccount"] = ident("a@example.com");
    fs::write(&w.live.state, serde_json::to_vec(&st).unwrap()).unwrap();
    let parked_of = |e: &str| (e == "a@example.com").then(|| ("default".to_string(), def.clone()));
    assert_eq!(
        watch.look(&w.live, &b, "b@example.com", &owner, &parked_of),
        Watched::Elsewhere,
        "and the window hears of it (rule 2232)"
    );
    assert_eq!(
        fs::read(&w.live.creds).unwrap(),
        A2,
        "left as the other copy wrote it"
    );
    assert_eq!(fs::read(b.join(CREDS)).unwrap(), B);
}

/// Rule 2232: a switch of another program is said once: not for a refresh of that account's login, not for what was so
/// at the first look, and again when it goes back.
#[test]
fn a_switch_made_elsewhere_is_said_once() {
    let w = world();
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    make_live(&w.live, Some(&def), &b).unwrap();
    let parked_of = |e: &str| (e == "a@example.com").then(|| ("default".to_string(), def.clone()));
    let write = |login: &[u8], email: &str| {
        fs::write(&w.live.creds, login).unwrap();
        let mut st = state(&w.live.state);
        st["oauthAccount"] = ident(email);
        fs::write(&w.live.state, serde_json::to_vec(&st).unwrap()).unwrap();
    };
    let look = |watch: &mut Watch| watch.look(&w.live, &b, "b@example.com", &owner, &parked_of);
    let mut watch = Watch::default();
    assert_eq!(look(&mut watch), Watched::Kept);
    write(A, "a@example.com");
    assert_eq!(look(&mut watch), Watched::Elsewhere);
    write(A2, "a@example.com");
    assert_eq!(look(&mut watch), Watched::Unsure, "only refreshed");
    write(B, "b@example.com");
    assert_eq!(look(&mut watch), Watched::Elsewhere, "and back");
    write(A, "a@example.com");
    assert_eq!(look(&mut Watch::default()), Watched::Unsure, "so at first");
}

/// The live file changed again while its owner was asked about: the newer write is never overwritten (it is looked at
/// next time).
#[test]
fn a_write_while_the_owner_is_asked_is_never_overwritten() {
    let w = world();
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    make_live(&w.live, Some(&def), &b).unwrap();
    let mut watch = Watch::default();
    watch.seen(&w.live);
    fs::write(&w.live.creds, A2).unwrap();
    let newer = br#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-FAKE-B3"}}"#;
    let creds = w.live.creds.clone();
    let asked = |bytes: &[u8]| {
        fs::write(&creds, newer).unwrap();
        owner(bytes)
    };
    let parked_of = |e: &str| (e == "a@example.com").then(|| ("default".to_string(), def.clone()));
    assert_eq!(
        watch.look(&w.live, &b, "b@example.com", &asked, &parked_of),
        Watched::Unsure
    );
    assert_eq!(fs::read(&w.live.creds).unwrap(), newer);
}

// ---- the LiveSlot seam (rules 1931 to 1933): logins kept somewhere other than files ----

thread_local! {
    /// The slot `Live::of_this_system` gives in this test (None: files).
    static SYSTEM: std::cell::RefCell<Option<LiveSlot>> = const { std::cell::RefCell::new(None) };
}

/// What `Live::of_this_system` gives in a test build: files, or the slot the test set with [`use_system_slot`].
pub(crate) fn system_slot() -> Option<LiveSlot> {
    SYSTEM.with(|s| s.borrow().clone())
}

/// Makes `Live::of_this_system` give `slot` on this thread (None: files again).
pub(crate) fn use_system_slot(slot: Option<LiveSlot>) {
    SYSTEM.with(|s| *s.borrow_mut() = slot);
}

/// Logins in memory, the way the keychain keeps them: the live one under "live", a parked folder's under its path.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    inner: std::sync::Arc<std::sync::Mutex<MemoryInner>>,
}

#[derive(Debug, Default)]
struct MemoryInner {
    items: std::collections::HashMap<String, (Vec<u8>, i64)>,
    /// Whether the live login may be made when there is none (the keychain's may not, rule 1932).
    live_made: bool,
    /// The stamp the next write gets.
    clock: i64,
    /// How often a login's bytes were read.
    reads: usize,
    /// The next write to this key stores other bytes than it was given (a write the read back catches).
    garble: Option<String>,
    /// Reads of this key fail, as a keychain read the person denied.
    deny: Option<String>,
}

impl Memory {
    /// Logins in memory; `live_made`: whether the live one may be made when there is none.
    pub fn new(live_made: bool) -> Memory {
        let m = Memory::default();
        m.inner.lock().unwrap().live_made = live_made;
        m.inner.lock().unwrap().clock = 1_000;
        m
    }
    pub fn live(&self) -> MemorySlot {
        let create = self.inner.lock().unwrap().live_made;
        MemorySlot {
            m: self.clone(),
            key: "live".into(),
            create,
        }
    }
    pub fn parked(&self, dir: &Path) -> MemorySlot {
        MemorySlot {
            m: self.clone(),
            key: dir.to_string_lossy().into_owned(),
            create: true,
        }
    }
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        self.inner
            .lock()
            .unwrap()
            .items
            .get(key)
            .map(|i| i.0.clone())
    }
    pub fn put(&self, key: &str, b: &[u8]) {
        let mut i = self.inner.lock().unwrap();
        let at = i.clock;
        i.items.insert(key.to_string(), (b.to_vec(), at));
    }
    pub fn tick(&self, s: i64) {
        self.inner.lock().unwrap().clock += s;
    }
    pub fn reads(&self) -> usize {
        self.inner.lock().unwrap().reads
    }
}

#[derive(Clone, Debug)]
pub struct MemorySlot {
    m: Memory,
    key: String,
    create: bool,
}

impl MemorySlot {
    pub fn read(&self) -> std::io::Result<Option<Vec<u8>>> {
        let mut i = self.m.inner.lock().unwrap();
        i.reads += 1;
        if i.deny.as_deref() == Some(&self.key[..]) {
            return Err(std::io::Error::other("denied"));
        }
        Ok(i.items.get(&self.key).map(|x| x.0.clone()))
    }
    pub fn write(&self, b: &[u8]) -> std::io::Result<()> {
        let mut i = self.m.inner.lock().unwrap();
        if !self.create && !i.items.contains_key(&self.key) {
            return Err(std::io::Error::other("never made"));
        }
        let at = i.clock;
        let mut b = b.to_vec();
        if i.garble.as_deref() == Some(&self.key[..]) {
            i.garble = None;
            b.push(b'!');
        }
        i.items.insert(self.key.clone(), (b, at));
        Ok(())
    }
    pub fn remove(&self) -> std::io::Result<()> {
        // As the keychain's: a live login that is never made is never deleted either (rule 1932).
        if !self.create {
            return Ok(());
        }
        self.m.inner.lock().unwrap().items.remove(&self.key);
        Ok(())
    }
    pub fn may_make(&self) -> bool {
        self.create
    }
    pub fn stamp(&self) -> Option<i64> {
        self.m
            .inner
            .lock()
            .unwrap()
            .items
            .get(&self.key)
            .map(|x| x.1)
    }
}

/// [`world`], with the logins in memory: A live, B parked under 3fa9c2d1, no login file anywhere.
fn memory_world(live_made: bool) -> (World, Memory) {
    let mut w = world();
    let m = Memory::new(live_made);
    m.put("live", &fs::read(&w.live.creds).unwrap());
    fs::remove_file(&w.live.creds).unwrap();
    let b = parked_dir(&w.profile, "3fa9c2d1");
    m.put(&b.to_string_lossy(), &fs::read(b.join(CREDS)).unwrap());
    fs::remove_file(b.join(CREDS)).unwrap();
    w.live.slot = LiveSlot::Memory(m.clone());
    (w, m)
}

/// Rule 1931: with the logins in a slot (the macOS keychain), a switch parks and writes them there, never in a file;
/// the identities stay in the `.claude.json` files.
#[test]
fn a_switch_moves_the_logins_through_the_slot_and_writes_no_login_file() {
    let (w, m) = memory_world(false);
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    assert_eq!(make_live(&w.live, Some(&def), &b), Ok(Done::Switched));
    assert_eq!(m.get("live").as_deref(), Some(B));
    assert_eq!(
        m.get(&def.to_string_lossy()).as_deref(),
        Some(A),
        "A parked"
    );
    assert!(!w.live.creds.exists(), "no live login file");
    assert!(!def.join(CREDS).exists(), "no parked login file");
    assert_eq!(state(&w.live.state)["oauthAccount"], ident("b@example.com"));
    assert_eq!(
        state(&def.join(STATE))["oauthAccount"],
        ident("a@example.com")
    );
    // And back.
    assert_eq!(make_live(&w.live, Some(&b), &def), Ok(Done::Switched));
    assert_eq!(m.get("live").as_deref(), Some(A));
    assert_eq!(m.get(&b.to_string_lossy()).as_deref(), Some(B));
}

/// Rule 1932: a live login that may not be made (the keychain's) and is not there: the switch fails and nothing changes.
#[test]
fn a_live_slot_that_is_never_made_refuses_a_switch_with_nobody_live() {
    let (w, m) = memory_world(false);
    m.inner.lock().unwrap().items.remove("live");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    assert_eq!(make_live(&w.live, None, &b), Err(Fail::NoLiveLogin));
    assert_eq!(m.get("live"), None, "never made");
    assert_eq!(state(&w.live.state)["oauthAccount"], ident("a@example.com"));
    // Files (Windows) still make the live file, as before.
    let w = world();
    fs::remove_file(&w.live.creds).unwrap();
    let b = parked_dir(&w.profile, "3fa9c2d1");
    assert_eq!(make_live(&w.live, None, &b), Ok(Done::Switched));
}

/// Rule 1931: a failed identity write puts the slot's login back byte for byte.
#[test]
fn a_failed_identity_write_rolls_the_slots_login_back() {
    let (w, m) = memory_world(false);
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    fs::write(&w.live.state, b"[1,2,3]").unwrap();
    assert_eq!(make_live(&w.live, Some(&def), &b), Err(Fail::Write));
    assert_eq!(m.get("live").as_deref(), Some(A), "the login put back");
}

/// Rule 1931: a live write whose read back differs puts the old login back byte for byte, and the switch fails.
#[test]
fn a_live_write_that_reads_back_wrong_puts_the_old_login_back() {
    let (w, m) = memory_world(false);
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    m.inner.lock().unwrap().garble = Some("live".into());
    assert_eq!(make_live(&w.live, Some(&def), &b), Err(Fail::Write));
    assert_eq!(m.get("live").as_deref(), Some(A), "the old login back");
    assert_eq!(
        m.get(&def.to_string_lossy()).as_deref(),
        Some(A),
        "and parked under its owner first"
    );
    assert_eq!(state(&w.live.state)["oauthAccount"], ident("a@example.com"));
}

/// Rule 1933: the watch looks at a slot's stamp first; its bytes are read only when the stamp moved, or when it
/// could have moved within the same second.
#[test]
fn the_watch_reads_a_slots_bytes_only_when_its_stamp_moved() {
    assert!(unchanged(Some((5, 6)), Some(5)));
    assert!(!unchanged(Some((5, 5)), Some(5)), "same second: read again");
    assert!(!unchanged(Some((5, 6)), Some(7)));
    assert!(!unchanged(None, Some(5)));
    assert!(!unchanged(Some((5, 6)), None), "no stamp: always read");

    let (w, m) = memory_world(false);
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    // Stamps far in the past: a look is surely after them.
    make_live(&w.live, Some(&def), &b).unwrap();
    let mut watch = Watch::default();
    watch.seen(&w.live);
    let parked_of = |e: &str| (e == "a@example.com").then(|| ("default".to_string(), def.clone()));
    let before = m.reads();
    for _ in 0..3 {
        assert_eq!(
            watch.look(&w.live, &b, "b@example.com", &owner, &parked_of),
            Watched::Same
        );
    }
    assert_eq!(m.reads(), before, "no bytes read while the stamp stood");
    // A session refreshes A's token into the live slot.
    m.tick(10);
    m.put("live", A2);
    assert_eq!(
        watch.look(&w.live, &b, "b@example.com", &owner, &parked_of),
        Watched::Restored("default".into())
    );
    assert_eq!(m.get("live").as_deref(), Some(B), "B live again");
    assert_eq!(m.get(&def.to_string_lossy()).as_deref(), Some(A2));
}

/// Rule 1933: a live login whose read failed (the person denied the keychain's access dialog) is not read again until
/// its stamp moves: no dialog at every tick.
#[test]
fn a_denied_read_is_not_retried_until_the_stamp_moves() {
    let (w, m) = memory_world(false);
    let def = parked_dir(&w.profile, "default");
    let b = parked_dir(&w.profile, "3fa9c2d1");
    make_live(&w.live, Some(&def), &b).unwrap();
    let mut watch = Watch::default();
    watch.seen(&w.live);
    let parked_of = |e: &str| (e == "a@example.com").then(|| ("default".to_string(), def.clone()));
    // A refresh moves the stamp; the person denies the read.
    m.tick(10);
    m.put("live", A2);
    m.tick(10);
    m.inner.lock().unwrap().deny = Some("live".into());
    let before = m.reads();
    assert_eq!(
        watch.look(&w.live, &b, "b@example.com", &owner, &parked_of),
        Watched::Same
    );
    assert_eq!(m.reads(), before + 1, "asked once");
    for _ in 0..3 {
        assert_eq!(
            watch.look(&w.live, &b, "b@example.com", &owner, &parked_of),
            Watched::Same
        );
    }
    assert_eq!(
        m.reads(),
        before + 1,
        "not asked again while the stamp stood"
    );
    // The stamp moves again: read once more, and now allowed.
    m.inner.lock().unwrap().deny = None;
    m.put("live", A2);
    m.tick(10);
    m.put("live", A2);
    assert_eq!(
        watch.look(&w.live, &b, "b@example.com", &owner, &parked_of),
        Watched::Restored("default".into())
    );
    // A watch whose very first read is denied does not ask again either.
    let mut fresh = Watch::default();
    m.tick(10);
    m.inner.lock().unwrap().deny = Some("live".into());
    let before = m.reads();
    for _ in 0..3 {
        assert_eq!(
            fresh.look(&w.live, &b, "b@example.com", &owner, &parked_of),
            Watched::Same
        );
    }
    assert_eq!(m.reads(), before + 1, "a first denied read is not retried");
}

/// Rule 1934: the live switch runs on a Mac (its live login is a keychain item), as on Windows.
#[cfg(target_os = "macos")]
#[test]
fn the_live_switch_runs_on_a_mac() {
    assert!(supported());
    assert_eq!(
        crate::claude_relay::launch_allowed(supported(), &|_| None),
        Ok(())
    );
}
