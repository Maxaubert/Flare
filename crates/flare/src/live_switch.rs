//! Ported from Hats by Filip Sushko (https://github.com/zyuzka/hats, MIT licence; NOTICE): AccountStore+Activate, AccountStore+Identity (outgoingLogin), AccountStore+Rollback.
//!
//! The live login switch (rules 1660 and 1665, spec `docs/superpowers/specs/2026-12-16-live-account-switch-design.md`):
//! every Claude tab reads one login, `~/.claude/.credentials.json`, and one identity, `oauthAccount` in
//! `~/.claude.json`. Each account keeps a parked copy of both in its folder (`<profile>/accounts/claude/<id>/`, the
//! default account's in `.../default/`). A switch parks the live login under the account it belongs to (so a token
//! refreshed since is never lost), writes the incoming account's parked login and identity into the live files, reads
//! both back, and puts the old bytes back when anything fails.
//!
//! Login bytes are copied whole: they are never logged or shown. Only two things are read out of them, in memory:
//! the access token for one profile call that says whose login it is ([`Watch`]), and nothing else. Logs carry an
//! 8-hex fingerprint at most.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::accounts::{JsonMap, write_owner_only};

/// The login file's name, live and parked.
pub const CREDS: &str = ".credentials.json";
/// The identity file's name in a parked folder.
pub const STATE: &str = ".claude.json";
/// The identity's key in a `.claude.json`.
pub const IDENTITY_KEY: &str = "oauthAccount";

/// The live login and identity. `creds` is the live login file where logins are files ([`LiveSlot::Files`]); `slot`
/// says where the logins really are.
#[derive(Clone, Debug)]
pub struct Live {
    pub creds: PathBuf,
    pub state: PathBuf,
    pub slot: LiveSlot,
}

impl Live {
    /// The live files of the home `home`: `~/.claude/.credentials.json` and `~/.claude.json`, logins as files.
    pub fn of_home(home: &Path) -> Live {
        Live {
            creds: home.join(".claude").join(CREDS),
            state: home.join(".claude.json"),
            slot: LiveSlot::Files,
        }
    }

    /// The live login and identity of `home` as Claude Code on this system keeps them (rule 1931): files on Windows
    /// and Linux, keychain items on macOS. A test build never names the real keychain item: it gets files, or the
    /// slot a test set ([`tests::system_slot`]).
    pub fn of_this_system(home: &Path) -> Live {
        // Changed only in a test build or on macOS: a plain Windows or Linux build keeps the files.
        #[cfg_attr(all(not(test), not(target_os = "macos")), allow(unused_mut))]
        let mut live = Live::of_home(home);
        #[cfg(test)]
        if let Some(slot) = tests::system_slot() {
            live.slot = slot;
        }
        #[cfg(all(target_os = "macos", not(test)))]
        if let Some(items) = macos::Items::real() {
            live.slot = LiveSlot::Keychain(items);
        }
        live
    }

    /// Where the live login is.
    pub fn login(&self) -> Slot {
        match &self.slot {
            LiveSlot::Files => Slot::File(self.creds.clone()),
            #[cfg(target_os = "macos")]
            LiveSlot::Keychain(items) => Slot::Item(items.live()),
            #[cfg(test)]
            LiveSlot::Memory(m) => Slot::Memory(m.live()),
        }
    }

    /// Where the parked login of the account whose parked folder is `dir` is.
    pub fn parked(&self, dir: &Path) -> Slot {
        match &self.slot {
            LiveSlot::Files => Slot::File(dir.join(CREDS)),
            #[cfg(target_os = "macos")]
            LiveSlot::Keychain(items) => Slot::Item(items.parked(dir)),
            #[cfg(test)]
            LiveSlot::Memory(m) => Slot::Memory(m.parked(dir)),
        }
    }
}

/// Where Claude logins are kept, live and parked (the LiveSlot seam, rule 1931). Identities stay in `.claude.json`
/// files everywhere.
#[derive(Clone, Debug)]
pub enum LiveSlot {
    /// Windows and Linux: the live `~/.claude/.credentials.json`, a parked `<dir>/.credentials.json`.
    Files,
    /// macOS: the live generic-password item "Claude Code-credentials", a parked folder's the item Claude Code makes
    /// for that folder as its `CLAUDE_CONFIG_DIR`.
    #[cfg(target_os = "macos")]
    Keychain(macos::Items),
    /// Tests: logins in memory.
    #[cfg(test)]
    Memory(tests::Memory),
}

/// One login's place: a file or a keychain item. Its bytes are copied whole, never parsed here.
#[derive(Clone, Debug)]
pub enum Slot {
    File(PathBuf),
    #[cfg(target_os = "macos")]
    Item(macos::Item),
    #[cfg(test)]
    Memory(tests::MemorySlot),
}

impl Slot {
    /// The login's bytes; None when there is none.
    pub fn read(&self) -> std::io::Result<Option<Vec<u8>>> {
        match self {
            Slot::File(p) => read(p),
            #[cfg(target_os = "macos")]
            Slot::Item(i) => i.read(),
            #[cfg(test)]
            Slot::Memory(m) => m.read(),
        }
    }

    /// Writes `bytes` and reads them back byte for byte. A file goes through a temp file and a rename; the live
    /// keychain item is only ever changed, never made (rule 1932).
    pub fn write(&self, bytes: &[u8]) -> std::io::Result<()> {
        match self {
            Slot::File(p) => write_renamed(p, bytes),
            #[cfg(target_os = "macos")]
            Slot::Item(i) => i.write(bytes),
            #[cfg(test)]
            Slot::Memory(m) => m.write(bytes),
        }?;
        if self.read()?.as_deref() != Some(bytes) {
            return Err(std::io::Error::other("read back differs"));
        }
        Ok(())
    }

    /// Takes the login away; none there is fine.
    pub fn remove(&self) -> std::io::Result<()> {
        match self {
            // sync-ok: the accounts worker
            Slot::File(p) => match std::fs::remove_file(p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
            #[cfg(target_os = "macos")]
            Slot::Item(i) => i.remove(),
            #[cfg(test)]
            Slot::Memory(m) => m.remove(),
        }
    }

    /// Whether a write may make the login when there is none: a file may, the live keychain item may not (rule 1932).
    pub fn may_make(&self) -> bool {
        match self {
            Slot::File(_) => true,
            #[cfg(target_os = "macos")]
            Slot::Item(i) => i.create,
            #[cfg(test)]
            Slot::Memory(m) => m.may_make(),
        }
    }

    /// When the login last changed, in whole Unix seconds, read without its bytes (a keychain item's modification
    /// date). None where there is no such cheap look: a file is hashed at every look, as before.
    pub fn stamp(&self) -> Option<i64> {
        match self {
            Slot::File(_) => None,
            #[cfg(target_os = "macos")]
            Slot::Item(i) => i.stamp(),
            #[cfg(test)]
            Slot::Memory(m) => m.stamp(),
        }
    }
}

/// Whether the live switch can reach this system's live login (rule 1934): Windows keeps it in a file, macOS in a
/// keychain item (for a known user). Elsewhere the old move stays.
pub fn supported() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::Items::real().is_some()
    }
    #[cfg(not(target_os = "macos"))]
    {
        cfg!(windows)
    }
}

/// An account's parked folder: `<profile>/accounts/claude/<id>` (the default account's too).
pub fn parked_dir(profile: &Path, id: &str) -> PathBuf {
    profile.join("accounts").join("claude").join(id)
}

/// The note of which account a switch made live: `<profile>/accounts/claude/live`, the id alone. None before the first
/// switch: the home's login is then the default account's, as before the relay.
pub const LIVE_FILE: &str = "live";

pub fn read_live_id(profile: &Path) -> Option<String> {
    let file = profile.join("accounts").join("claude").join(LIVE_FILE);
    // sync-ok: the accounts worker
    let t = std::fs::read_to_string(file).ok()?;
    let id = t.trim();
    flare_settings::accounts::valid_id(id).then(|| id.to_string())
}

pub fn write_live_id(profile: &Path, id: &str) -> std::io::Result<()> {
    write_verified(
        &profile.join("accounts").join("claude").join(LIVE_FILE),
        id.as_bytes(),
    )
}

/// Takes the live note away (a first switch that failed: as before any switch).
pub fn forget_live_id(profile: &Path) -> std::io::Result<()> {
    let file = profile.join("accounts").join("claude").join(LIVE_FILE);
    // sync-ok: the accounts worker
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Why a switch did not happen. The live files are as they were.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// The incoming account has no parked login.
    NotSignedIn,
    /// The incoming account has no parked identity: the next switch could not tell whose login is live.
    NoIdentity,
    /// The live login belongs to no listed account (someone signed in by hand): it is never overwritten.
    OwnerUnknown,
    /// A file could not be written or read back; the old bytes were put back.
    Write,
    /// There is no live login and this system's live slot may not be made (the macOS keychain item, rule 1932: a
    /// sign-out deleted it). Nothing was changed; the switch can only work again once Claude Code makes the item.
    NoLiveLogin,
}

/// What a switch did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    Switched,
    /// The incoming account's login was live already; it was parked again (a refreshed token kept).
    AlreadyLive,
}

/// The email in a `.claude.json`'s identity, lower case.
pub fn email_in(state: &str) -> Option<String> {
    let v: Value = serde_json::from_str(state).ok()?;
    let e = v.get(IDENTITY_KEY)?.get("emailAddress")?.as_str()?.trim();
    (!e.is_empty()).then(|| e.to_ascii_lowercase())
}

/// Whose the live login is (Hats' `outgoingLogin`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outgoing {
    /// No live login.
    Nobody,
    /// The incoming account's own.
    Target,
    /// Another listed account's: its id.
    Another(String),
}

/// The owner of the live login among `accounts` (id, email): by the email the live identity names. A live login with
/// no email, or with one no account has, is [`Fail::OwnerUnknown`] (never guessed).
pub fn outgoing(
    live_there: bool,
    live_email: Option<&str>,
    target: &str,
    accounts: &[(String, Option<String>)],
) -> Result<Outgoing, Fail> {
    if !live_there {
        return Ok(Outgoing::Nobody);
    }
    let email = live_email.ok_or(Fail::OwnerUnknown)?.to_ascii_lowercase();
    let owner = accounts
        .iter()
        .find(|(_, e)| e.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(&email)))
        .map(|(id, _)| id.clone())
        .ok_or(Fail::OwnerUnknown)?;
    Ok(if owner == target {
        Outgoing::Target
    } else {
        Outgoing::Another(owner)
    })
}

/// The account whose parked login is byte for byte the live one (`parked`: id and parked bytes). The bytes are the
/// surest owner: `~/.claude.json`'s identity can be stale (a session or another Flare wrote it), a parked copy cannot
/// lie about whose it is. None when no account's, or more than one's, matches.
pub fn owner_by_bytes(live: &[u8], parked: &[(String, Option<Vec<u8>>)]) -> Option<String> {
    let mut hits = parked
        .iter()
        .filter(|(_, b)| b.as_deref().is_some_and(|b| !b.is_empty() && b == live));
    let first = hits.next()?;
    hits.next().is_none().then(|| first.0.clone())
}

/// [`outgoing`], the parked bytes first: when the live login is byte for byte one account's parked copy, that account
/// owns it, whatever the identity says.
pub fn outgoing_of(
    live: Option<&[u8]>,
    live_email: Option<&str>,
    target: &str,
    accounts: &[(String, Option<String>)],
    parked: &[(String, Option<Vec<u8>>)],
) -> Result<Outgoing, Fail> {
    if let Some(owner) = live.and_then(|b| owner_by_bytes(b, parked)) {
        return Ok(if owner == target {
            Outgoing::Target
        } else {
            Outgoing::Another(owner)
        });
    }
    outgoing(live.is_some(), live_email, target, accounts)
}

pub(crate) fn read(p: &Path) -> std::io::Result<Option<Vec<u8>>> {
    // sync-ok: the accounts worker
    match std::fs::read(p) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Writes `bytes` to `path` through a temp file beside it and a rename, then reads it back.
fn write_verified(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_renamed(path, bytes)?;
    if read(path)?.as_deref() != Some(bytes) {
        return Err(std::io::Error::other("read back differs"));
    }
    Ok(())
}

/// Sets the identity in the `.claude.json` at `path` (None: takes it out), every other key as it is NOW: the file is
/// read again right before, as running Claude sessions write it all the time, and only the identity is checked after
/// (a session's write right after ours is theirs to make). Nothing is written when it is set already.
fn set_identity(path: &Path, identity: Option<&Value>) -> std::io::Result<()> {
    #[cfg(test)]
    tests::before_state_write(path);
    let now = read(path)?;
    if identity_of(now.as_deref()).as_ref() == identity {
        return Ok(());
    }
    let new = match identity {
        Some(id) => with_identity(now.as_deref(), id),
        None => without_identity(now.as_deref()),
    }
    .ok_or_else(|| std::io::Error::other("a .claude.json that is not a JSON object"))?;
    write_renamed(path, &new)?;
    if identity_of(read(path)?.as_deref()).as_ref() != identity {
        return Err(std::io::Error::other("the identity read back differs"));
    }
    Ok(())
}

/// Writes `bytes` to `path` through a temp file beside it and a rename.
fn write_renamed(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_renamed_with(path, |tmp| write_owner_only(tmp, bytes))
}

/// [`write_renamed`] with the temp file's write given (a test seam).
fn write_renamed_with(
    path: &Path,
    write: impl FnOnce(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        // sync-ok: the accounts worker
        std::fs::create_dir_all(dir)?;
    }
    // The temp name is this process's own: another Flare copy on the same home never writes into it.
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(format!(".flare-{}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    // sync-ok: the accounts worker
    let done = write(&tmp).and_then(|()| std::fs::rename(&tmp, path));
    if done.is_err() {
        // A write that failed half-way leaves login bytes in it.
        // sync-ok: the accounts worker; Flare's own temp file
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Puts `before` back in `slot` (takes the login away when there was none).
fn restore(slot: &Slot, before: Option<&[u8]>) {
    let r = match before {
        Some(b) => slot.write(b),
        None => slot.remove(),
    };
    if let Err(e) = r {
        log::warn!("live switch: a login could not be put back: {e}");
    }
}

/// The identity of the `.claude.json` text `state`.
fn identity_of(state: Option<&[u8]>) -> Option<Value> {
    let v: Value = serde_json::from_slice(state?).ok()?;
    v.get(IDENTITY_KEY).filter(|i| i.is_object()).cloned()
}

/// `state` with its identity set to `identity`, every other key as it was. None when `state` is not a JSON object.
fn with_identity(state: Option<&[u8]>, identity: &Value) -> Option<Vec<u8>> {
    let mut map = match state {
        None => JsonMap::new(),
        Some(b) => match serde_json::from_slice::<Value>(b).ok()? {
            Value::Object(m) => m,
            _ => return None,
        },
    };
    map.insert(IDENTITY_KEY.to_string(), identity.clone());
    serde_json::to_vec_pretty(&Value::Object(map)).ok()
}

/// `state` without its identity. None when `state` is not a JSON object.
fn without_identity(state: Option<&[u8]>) -> Option<Vec<u8>> {
    let Some(b) = state else {
        return Some(b"{}".to_vec());
    };
    match serde_json::from_slice::<Value>(b).ok()? {
        Value::Object(mut m) => {
            m.remove(IDENTITY_KEY);
            serde_json::to_vec_pretty(&Value::Object(m)).ok()
        }
        _ => None,
    }
}

/// Parks `creds` and `identity` in `dir`: the login whole in the folder's slot, the identity merged into its
/// `.claude.json`.
fn park(live: &Live, dir: &Path, creds: &[u8], identity: Option<&Value>) -> std::io::Result<()> {
    live.parked(dir).write(creds)?;
    if let Some(id) = identity {
        let st = dir.join(STATE);
        let old = read(&st)?;
        if identity_of(old.as_deref()).as_ref() != Some(id) {
            let new = with_identity(old.as_deref(), id)
                .ok_or_else(|| std::io::Error::other("a parked .claude.json that is not JSON"))?;
            write_verified(&st, &new)?;
        }
    }
    Ok(())
}

/// Makes the account whose parked folder is `target_dir` live (Hats' `activate`). `owner` is the outgoing account's
/// parked folder, from [`outgoing`]: None when nobody's login is live, `Some(target_dir)` when the target's is.
pub fn make_live(live: &Live, owner: Option<&Path>, target_dir: &Path) -> Result<Done, Fail> {
    let w = |_| Fail::Write;
    let slot = live.login();
    let live_before = slot.read().map_err(w)?;
    if live_before.is_none() && !slot.may_make() {
        return Err(Fail::NoLiveLogin);
    }
    let state_before = read(&live.state).map_err(w)?;
    if owner == Some(target_dir) {
        // Already live: parked again, so the parked copy has any token refreshed since.
        if let Some(b) = &live_before {
            park(
                live,
                target_dir,
                b,
                identity_of(state_before.as_deref()).as_ref(),
            )
            .map_err(w)?;
        }
        return Ok(Done::AlreadyLive);
    }
    let incoming = live
        .parked(target_dir)
        .read()
        .map_err(w)?
        .filter(|b| !b.is_empty())
        .ok_or(Fail::NotSignedIn)?;
    let incoming_id = identity_of(read(&target_dir.join(STATE)).map_err(w)?.as_deref())
        .ok_or(Fail::NoIdentity)?;
    // 1. The outgoing login is parked under its owner first: a refreshed token is never lost.
    if let (Some(dir), Some(b)) = (owner, &live_before) {
        park(live, dir, b, identity_of(state_before.as_deref()).as_ref()).map_err(w)?;
    }
    // 2. The incoming login, then its identity; each read back, and the old bytes back on any failure.
    if slot.write(&incoming).is_err() {
        restore(&slot, live_before.as_deref());
        return Err(Fail::Write);
    }
    // The identity is merged into `~/.claude.json` as it is now, not as it was read above: running sessions write it.
    if set_identity(&live.state, Some(&incoming_id)).is_err() {
        restore(&slot, live_before.as_deref());
        // Only the identity goes back; whatever else a session wrote meanwhile stays.
        if let Err(e) = set_identity(&live.state, identity_of(state_before.as_deref()).as_ref()) {
            log::warn!("live switch: the identity could not be put back: {e}");
        }
        return Err(Fail::Write);
    }
    log::info!(
        "live switch: login {} live now (was {})",
        fp8(&incoming),
        live_before
            .as_deref()
            .map_or_else(|| "none".to_string(), fp8),
    );
    Ok(Done::Switched)
}

/// 8 hex of a login file's SHA-256, for a log line.
pub fn fp8(b: &[u8]) -> String {
    String::from_utf8_lossy(&sha_hex(b)[..8]).into_owned()
}

/// The hex SHA-256 of some bytes: what a log line's fingerprint is taken from, never the bytes.
fn sha_hex(b: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    Sha256::digest(b)
        .iter()
        .flat_map(|x| format!("{x:02x}").into_bytes())
        .collect()
}

/// What the live-file watch did with a change (rule 1665).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Watched {
    /// Nothing changed since the last look.
    Same,
    /// The live account's own login changed (a refresh): parked again.
    Kept,
    /// Another account's login was written into the live file (a session that was still on it refreshed its token):
    /// those bytes are parked under that account (its id) and the live account's login is back. The sessions follow on
    /// their next call (with the relay fallback, the relay answers them once more).
    Restored(String),
    /// The computer signed in to another account, and not by this Flare (rule 2232): another Flare switched, or someone
    /// signed in by hand. Said once for each change, and it is left alone, never fought.
    Elsewhere,
    /// Whose it is could not be told: nothing was touched.
    Unsure,
}

/// The live-file watch: what the live login held when last seen, as a hash in memory only, and its stamp
/// ([`Slot::stamp`]) with when it was read.
#[derive(Debug, Default)]
pub struct Watch {
    last: Option<Vec<u8>>,
    stamp: Option<(i64, i64)>,
    /// The account that is live instead of this Flare's own, since another program made it so.
    other: Option<String>,
}

/// Now, in Unix seconds.
fn now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Whether a login whose stamp is `now` is surely as it was at the look `seen` (stamp, look time) (rule 1933): the
/// same stamp, and that stamp a whole second before the look. A stamp counts whole seconds, so a write in the same
/// second as the look could keep it: then the bytes are read again.
pub fn unchanged(seen: Option<(i64, i64)>, now: Option<i64>) -> bool {
    matches!((seen, now), (Some((s, at)), Some(n)) if s == n && s < at)
}

impl Watch {
    /// Remembers the live login as it is now (after a switch Flare made).
    #[cfg(test)]
    pub fn seen(&mut self, live: &Live) {
        let slot = live.login();
        let stamp = slot.stamp();
        self.last = slot.read().ok().flatten().map(|b| sha_hex(&b));
        self.stamp = stamp.map(|s| (s, now_s()));
    }

    /// Another program made `who` live. True when that is news: not at the first look, and not when its login is only
    /// refreshed.
    pub fn elsewhere(&mut self, who: &str) -> bool {
        let who = who.to_ascii_lowercase();
        let news = self.last.is_some() && self.other.as_ref() != Some(&who);
        self.other = Some(who);
        news
    }

    /// Notes the stamp read right before the bytes looked at.
    fn note(&mut self, stamp: Option<i64>, at: i64) {
        self.stamp = stamp.map(|s| (s, at));
    }

    /// Looks at the live file. `live_dir` is the live account's parked folder and `email` its email; `owner_of` says
    /// whose a login is (the profile call), as an email; `parked_of` gives the parked folder of the account with an
    /// email. When the owner is not certain nothing is touched.
    pub fn look(
        &mut self,
        live: &Live,
        live_dir: &Path,
        email: &str,
        owner_of: &dyn Fn(&[u8]) -> Option<String>,
        parked_of: &dyn Fn(&str) -> Option<(String, PathBuf)>,
    ) -> Watched {
        let slot = live.login();
        // This Flare made that account live itself since.
        if self.other.as_deref() == Some(email.to_ascii_lowercase().as_str()) {
            self.other = None;
        }
        // A keychain item is looked at by its stamp first: its bytes are read only when it may have changed.
        let at = now_s();
        let stamp = slot.stamp();
        // A stamp is noted only after its bytes were read, or their read failed.
        if unchanged(self.stamp, stamp) {
            return Watched::Same;
        }
        let now = match slot.read() {
            Ok(Some(now)) => now,
            Ok(None) => return Watched::Same,
            // A read that failed (the person denied the keychain's access dialog) is not tried again until the stamp
            // moves: the dialog never comes back at every tick.
            Err(_) => {
                self.note(stamp, at);
                return Watched::Same;
            }
        };
        self.note(stamp, at);
        let h = sha_hex(&now);
        if self.last.as_ref() == Some(&h) {
            return Watched::Same;
        }
        // Each login is asked about once: an owner that cannot be told is not asked again every look (one profile call
        // per change of the file, never a call every few seconds with the person's token).
        let first = self.last.replace(h).is_none();
        let Some(who) = owner_of(&now) else {
            return Watched::Unsure;
        };
        if who.eq_ignore_ascii_case(email) {
            let back = self.other.take().is_some();
            return match park(live, live_dir, &now, None) {
                Ok(()) if back => Watched::Elsewhere,
                Ok(()) => Watched::Kept,
                Err(_) => Watched::Unsure,
            };
        }
        // A session's token refresh writes the login only. When the identity changed too, the change was made on
        // purpose (another Flare copy switched, or someone signed in by hand): it is left alone, never fought.
        let identity = read(&live.state)
            .ok()
            .flatten()
            .and_then(|b| email_in(&String::from_utf8_lossy(&b)));
        if identity.is_some_and(|e| !e.eq_ignore_ascii_case(email)) {
            return if self.elsewhere(&who) && !first {
                Watched::Elsewhere
            } else {
                Watched::Unsure
            };
        }
        let Some((other, other_dir)) = parked_of(&who) else {
            return Watched::Unsure;
        };
        let Ok(Some(own)) = live.parked(live_dir).read() else {
            return Watched::Unsure;
        };
        if park(live, &other_dir, &now, None).is_err() {
            return Watched::Unsure;
        }
        // Only if the live login still holds what was looked at: a newer write is looked at next time.
        if slot.read().ok().flatten().as_deref() != Some(&now[..]) || slot.write(&own).is_err() {
            return Watched::Unsure;
        }
        self.last = Some(sha_hex(&own));
        // Flare's own write gives a new stamp: the next look reads the bytes once more and finds them the same.
        self.stamp = None;
        Watched::Restored(other)
    }
}

#[cfg(target_os = "macos")]
#[path = "live_switch_macos.rs"]
pub mod macos;

#[cfg(test)]
#[path = "live_switch_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
mod write_tests {
    use super::*;

    /// Rule 1660: a temp file whose write failed half-way holds login bytes, so it never stays.
    #[test]
    fn a_failed_write_leaves_no_temp_file_with_login_bytes() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join(CREDS);
        std::fs::write(&path, "old").unwrap();
        let r = write_renamed_with(&path, |tmp| {
            std::fs::write(tmp, "half a login")?;
            Err(std::io::Error::other("the disk is full"))
        });
        assert!(r.is_err());
        let names: Vec<_> = std::fs::read_dir(t.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, [CREDS]);
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
    }
}
