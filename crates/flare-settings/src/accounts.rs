//! The accounts of each AI (rules 1533 to 1541, spec `docs/superpowers/specs/2026-12-13-accounts-design.md`):
//! `<profile>/accounts.json`, which accounts Flare knows per AI, which one is in use, and what was last read of each
//! (its email and plan, cached for the quick view and Settings until the next read).
//!
//! Every AI starts with its default account (id [`DEFAULT_ID`]): the user's normal home (`~/.claude`, `~/.codex`, agy's
//! one login), never moved. Claude's and Codex's can be taken off the list (rule 1600), and comes back when that home is
//! signed in again (rule 1603). An extra account (Claude and Codex only) lives in `<profile>/accounts/<ai>/<id>/`
//! and its own picture, when it has one, in `<profile>/avatars/<ai>-<id>.png`. An id is 8 lower-case hex characters,
//! and every path in the file must be exactly the one its AI and id make: anything else is dropped on read, so the file
//! can never point outside the profile. Junk reads as the defaults, never a crash. Pure, apart from [`load`] and
//! [`save`].

use std::path::Path;

use serde_json::{Map, Value, json};

/// The file in the profile folder.
pub const FILE: &str = "accounts.json";
/// The default account's id.
pub const DEFAULT_ID: &str = "default";
/// The AIs, in the strip's order (the ids of the quick view's `AIS`).
pub const AIS: [&str; 3] = crate::quick_view::AIS;
/// The longest email kept (RFC 5321's path limit).
pub const EMAIL_MAX: usize = 254;
/// The longest plan name kept (as the quick view's plans).
pub const PLAN_MAX: usize = 40;

/// This computer as the settings name it: "this Mac" on macOS, "this PC" elsewhere.
pub const THIS_COMPUTER: &str = if cfg!(target_os = "macos") {
    "this Mac"
} else {
    "this PC"
};

/// Whether `ai` can have more than its default account. agy keeps one login on this PC (its token is one Credential
/// Manager entry that no folder variable moves), so it cannot, for now.
pub fn multi(ai: &str) -> bool {
    AIS.contains(&ai) && ai != crate::quick_view::AI_AGY
}

/// An account's email. It never leaves this PC: its `Debug` hides it, and it has no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct Email(String);

impl Email {
    /// The text as an email, trimmed: `None` for an empty one, one over [`EMAIL_MAX`], or one with a control character.
    pub fn new(s: &str) -> Option<Email> {
        let s = s.trim();
        (!s.is_empty() && s.len() <= EMAIL_MAX && !s.chars().any(char::is_control))
            .then(|| Email(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The same address, whatever its case.
    pub fn same(&self, other: &Email) -> bool {
        self.0.to_lowercase() == other.0.to_lowercase()
    }
}

impl std::fmt::Debug for Email {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Email(hidden)")
    }
}

/// One account as the file keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    /// Last read; `None` until the first read, and for a login that names no email.
    pub email: Option<Email>,
    /// Last read ("Ultra", "Pro").
    pub plan: Option<String>,
    /// The user picked a picture of their own (it is at [`avatar_rel`]); false draws the default avatar.
    pub avatar: bool,
    /// The email this account had before another login took its place (rule 1606); `None` when none did.
    pub was: Option<Email>,
    /// An extra account a login was seen in while no email could be read of it (rule 1617): it was signed in once, so
    /// it is never taken for one whose sign-in was given up. An email says the same, so this is false with one.
    pub signed: bool,
}

impl Account {
    pub fn new(id: &str) -> Account {
        Account {
            id: id.to_string(),
            email: None,
            plan: None,
            avatar: false,
            was: None,
            signed: false,
        }
    }

    pub fn is_default(&self) -> bool {
        self.id == DEFAULT_ID
    }

    /// Nothing here says this extra account was ever signed in (rule 1617): an entry an older Flare made before the
    /// sign-in. Only its folder and the AI's own program can tell for sure.
    pub fn never_signed(&self) -> bool {
        !self.is_default()
            && !self.signed
            && !self.avatar
            && self.email.is_none()
            && self.plan.is_none()
            && self.was.is_none()
    }
}

/// Why an account's row needs a word (rule 1606).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Another login took this account's place. `same`: the new one is also another row's.
    Changed { was: Email, same: bool },
    /// The same login as a row before it.
    Same,
}

/// One AI's accounts: the default first (unless it was removed, rule 1600), then the extra ones in the order they were
/// added. The list is empty once the last one was removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiAccounts {
    /// The account in use: one of the list's, or [`DEFAULT_ID`] with the default removed when none is (the last one was
    /// removed, and no other has finished its sign-in yet): a new tab then runs in the user's own home, where the AI
    /// asks for its own login.
    pub active: String,
    pub list: Vec<Account>,
    /// The person removed the default account: it is not listed until its home is signed in again (rule 1603).
    pub default_removed: bool,
    /// Extra accounts taken off the list whose folder is still there (rule 1602): a session may still run under them.
    pub leaving: Vec<String>,
    /// Extra accounts whose sign-in has not finished (rule 1617): their folder is there, and they are no account yet, so
    /// nothing that shows, counts or picks accounts sees them.
    pub adding: Vec<String>,
    /// An account was removed at some time: conversations it started may still be resumed under another one, so a
    /// resume keeps its leave to cross accounts (rule 1602).
    pub crossed: bool,
}

impl Default for AiAccounts {
    fn default() -> Self {
        AiAccounts {
            active: DEFAULT_ID.to_string(),
            list: vec![Account::new(DEFAULT_ID)],
            default_removed: false,
            leaving: Vec::new(),
            adding: Vec::new(),
            crossed: false,
        }
    }
}

impl AiAccounts {
    pub fn find(&self, id: &str) -> Option<&Account> {
        self.list.iter().find(|a| a.id == id)
    }

    fn find_mut(&mut self, id: &str) -> Option<&mut Account> {
        self.list.iter_mut().find(|a| a.id == id)
    }

    /// `id` is an account, or one whose sign-in has not finished (rule 1617): a tab may run in its folder.
    pub fn knows(&self, id: &str) -> bool {
        self.find(id).is_some() || self.adding.iter().any(|x| x == id)
    }

    /// The one in use was listed at `at` and is not any more: the default is in use, else the next one; never one that
    /// never signed in (rule 1617).
    fn fall_back(&mut self, at: usize) {
        let mut next = self.list[at..].iter().chain(&self.list[..at]);
        self.active = self
            .find(DEFAULT_ID)
            .or_else(|| next.find(|x| !x.never_signed()))
            .map_or(DEFAULT_ID, |x| x.id.as_str())
            .to_string();
    }

    /// The account in use; `None` when there is none (rule 1601).
    pub fn active(&self) -> Option<&Account> {
        self.find(&self.active)
    }

    /// Whether a resume may meet a conversation of another account (rules 1543 and 1602).
    pub fn several(&self) -> bool {
        self.list.len() > 1 || self.default_removed || self.crossed
    }

    /// Each row's notice, in the list's order (rule 1606): an account whose login changed, and every row after the
    /// first of those with one email. Of two equal rows, the one whose login did not change stays without a word.
    pub fn notices(&self) -> Vec<Option<Notice>> {
        let same = |a: &Account, b: &Account| match (&a.email, &b.email) {
            (Some(x), Some(y)) => x.same(y),
            _ => false,
        };
        self.list
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let twin = |j: usize, b: &Account| j != i && same(a, b);
                if let Some(was) = &a.was {
                    let same = self.list.iter().enumerate().any(|(j, b)| twin(j, b));
                    return Some(Notice::Changed {
                        was: was.clone(),
                        same,
                    });
                }
                self.list[..i]
                    .iter()
                    .enumerate()
                    .any(|(j, b)| b.was.is_none() && twin(j, b))
                    .then_some(Notice::Same)
            })
            .collect()
    }
}

/// Every AI's accounts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Accounts {
    pub claude: AiAccounts,
    pub codex: AiAccounts,
    pub agy: AiAccounts,
}

/// Whether `id` can name an account: [`DEFAULT_ID`], or 8 lower-case hex characters.
pub fn valid_id(id: &str) -> bool {
    id == DEFAULT_ID
        || (id.len() == 8 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// A new extra account's id from 32 random bits.
pub fn id_from(bits: u32) -> String {
    format!("{bits:08x}")
}

/// An extra account's folder, relative to the profile (forward slashes): `accounts/<ai>/<id>`. `None` for the default
/// account (the user's own home), an AI that keeps one login, or an id that is not one.
pub fn dir_rel(ai: &str, id: &str) -> Option<String> {
    (multi(ai) && id != DEFAULT_ID && valid_id(id)).then(|| format!("accounts/{ai}/{id}"))
}

/// An account's own picture, relative to the profile: `avatars/<ai>-<id>.png`.
pub fn avatar_rel(ai: &str, id: &str) -> Option<String> {
    (AIS.contains(&ai) && valid_id(id)).then(|| format!("avatars/{ai}-{id}.png"))
}

/// The default avatar's letter: the email's first letter or digit in capitals, else the AI's first letter.
pub fn initial(email: Option<&Email>, ai: &str) -> String {
    email
        .and_then(|e| e.as_str().chars().find(|c| c.is_alphanumeric()))
        .or_else(|| ai.chars().next())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

/// A plan name as kept: trimmed, at most [`PLAN_MAX`] long, no control character.
pub fn clean_plan(p: &str) -> Option<String> {
    let p = p.trim();
    (!p.is_empty() && p.len() <= PLAN_MAX && !p.chars().any(char::is_control))
        .then(|| p.to_string())
}

impl Accounts {
    pub fn of(&self, ai: &str) -> Option<&AiAccounts> {
        match ai {
            "claude" => Some(&self.claude),
            "codex" => Some(&self.codex),
            "agy" => Some(&self.agy),
            _ => None,
        }
    }

    fn of_mut(&mut self, ai: &str) -> Option<&mut AiAccounts> {
        match ai {
            "claude" => Some(&mut self.claude),
            "codex" => Some(&mut self.codex),
            "agy" => Some(&mut self.agy),
            _ => None,
        }
    }

    /// The id of `ai`'s account in use ([`DEFAULT_ID`] for an AI not known).
    pub fn active_id(&self, ai: &str) -> &str {
        self.of(ai)
            .and_then(AiAccounts::active)
            .map_or(DEFAULT_ID, |a| a.id.as_str())
    }

    /// Makes `id` the account in use. False when it is not one of `ai`'s, or already in use.
    pub fn set_active(&mut self, ai: &str, id: &str) -> bool {
        let Some(a) = self.of_mut(ai) else {
            return false;
        };
        if a.find(id).is_none() || a.active == id {
            return false;
        }
        a.active = id.to_string();
        true
    }

    /// Remembers the folder of an account whose sign-in is about to start (rule 1617). False as for
    /// [`Accounts::add`].
    pub fn begin(&mut self, ai: &str, id: &str) -> bool {
        if dir_rel(ai, id).is_none() {
            return false;
        }
        let Some(a) = self.of_mut(ai).filter(|a| !a.knows(id)) else {
            return false;
        };
        a.adding.push(id.to_string());
        true
    }

    /// Its sign-in finished (rule 1617): it is an account from now on. False when it was not being added.
    pub fn finish(&mut self, ai: &str, id: &str) -> bool {
        if !self.forget(ai, id) || !self.add(ai, id) {
            return false;
        }
        self.saw_login(ai, id);
        true
    }

    /// Its sign-in was given up and its folder is gone (rule 1617). False when it was not being added.
    pub fn forget(&mut self, ai: &str, id: &str) -> bool {
        let Some(a) = self.of_mut(ai) else {
            return false;
        };
        let n = a.adding.len();
        a.adding.retain(|x| x != id);
        a.adding.len() != n
    }

    /// A listed account an older Flare made before its sign-in, which never came (rule 1617): it waits for one out of
    /// the list. In use, it falls back as a removed one does (rule 1601). False for one that shows any sign of a login.
    pub fn unlist(&mut self, ai: &str, id: &str) -> bool {
        let Some(a) = self.of_mut(ai) else {
            return false;
        };
        let Some(at) = a.list.iter().position(|x| x.id == id && x.never_signed()) else {
            return false;
        };
        a.list.remove(at);
        a.adding.push(id.to_string());
        if a.active == id {
            a.fall_back(at);
        }
        true
    }

    /// A login was seen in this extra account (rule 1617). False when that was known.
    pub fn saw_login(&mut self, ai: &str, id: &str) -> bool {
        self.of_mut(ai)
            .and_then(|a| a.find_mut(id))
            .filter(|x| !x.is_default() && x.email.is_none())
            .is_some_and(|x| !std::mem::replace(&mut x.signed, true))
    }

    /// Adds an extra account. False for an AI that keeps one login, a bad id, or one already there.
    pub fn add(&mut self, ai: &str, id: &str) -> bool {
        if dir_rel(ai, id).is_none() {
            return false;
        }
        let Some(a) = self.of_mut(ai) else {
            return false;
        };
        if a.find(id).is_some() {
            return false;
        }
        a.list.push(Account::new(id));
        true
    }

    /// Takes an account out (agy's never goes). When it was in use, the default is in use again, or with no default the
    /// next one that has signed in (after the last one, the first), or none is (rule 1601). An extra account's folder is
    /// remembered in `leaving` until it is deleted (rule 1602). False when nothing was taken out.
    pub fn remove(&mut self, ai: &str, id: &str) -> bool {
        let Some(a) = self.of_mut(ai) else {
            return false;
        };
        if !multi(ai) {
            return false;
        }
        let Some(at) = a.list.iter().position(|x| x.id == id) else {
            return false;
        };
        a.list.remove(at);
        a.crossed = true;
        if id == DEFAULT_ID {
            a.default_removed = true;
        } else {
            a.leaving.push(id.to_string());
        }
        if a.active == id {
            a.fall_back(at);
        }
        true
    }

    /// The removed default account's home is signed in again (rule 1603): it is listed again, first, with nothing read
    /// yet. The account in use stays (with none left, the default is it). False when it was not removed.
    pub fn restore_default(&mut self, ai: &str) -> bool {
        let Some(a) = self.of_mut(ai).filter(|a| a.default_removed) else {
            return false;
        };
        a.default_removed = false;
        a.list.insert(0, Account::new(DEFAULT_ID));
        true
    }

    /// An account of `ai` was removed at some time, found out later (rule 1609). False when that was known.
    pub fn note_removal(&mut self, ai: &str) -> bool {
        self.of_mut(ai)
            .is_some_and(|a| !std::mem::replace(&mut a.crossed, true))
    }

    /// A removed account's folder is gone (rule 1602).
    pub fn left(&mut self, ai: &str, id: &str) -> bool {
        let Some(a) = self.of_mut(ai) else {
            return false;
        };
        let n = a.leaving.len();
        a.leaving.retain(|x| x != id);
        a.leaving.len() != n
    }

    /// The person keeps the login that took an account's place (rule 1606): its notice goes.
    pub fn keep_login(&mut self, ai: &str, id: &str) -> bool {
        self.of_mut(ai)
            .and_then(|a| a.find_mut(id))
            .is_some_and(|acc| acc.was.take().is_some())
    }

    /// Sets whether the account shows its own picture. False when nothing changed.
    pub fn set_avatar(&mut self, ai: &str, id: &str, own: bool) -> bool {
        match self.of_mut(ai).and_then(|a| a.find_mut(id)) {
            Some(acc) if acc.avatar != own => {
                acc.avatar = own;
                true
            }
            _ => false,
        }
    }

    /// Keeps what was read of an account: a `None` keeps the last. Another email than the last one is a changed login
    /// (rule 1606): the account remembers the first one it had until that one is back. False when nothing changed.
    pub fn set_read(
        &mut self,
        ai: &str,
        id: &str,
        email: Option<Email>,
        plan: Option<String>,
    ) -> bool {
        let Some(acc) = self.of_mut(ai).and_then(|a| a.find_mut(id)) else {
            return false;
        };
        let mut changed = false;
        if let Some(e) = email
            && acc.email.as_ref() != Some(&e)
        {
            let before = acc.email.take().filter(|b| !b.same(&e));
            acc.was = acc.was.take().or(before).filter(|w| !w.same(&e));
            acc.email = Some(e);
            acc.signed = false;
            changed = true;
        }
        if let Some(p) = plan.as_deref().and_then(clean_plan)
            && acc.plan.as_ref() != Some(&p)
        {
            acc.plan = Some(p);
            changed = true;
        }
        changed
    }
}

/// One AI's accounts from its JSON: the default first whatever the file's order (none when it was removed), bad or repeated entries dropped, an
/// extra account for an AI that keeps one login dropped, an unknown active id read as the default.
fn parse_ai(ai: &str, v: Option<&Value>) -> AiAccounts {
    let mut out = AiAccounts::default();
    let Some(o) = v.and_then(Value::as_object) else {
        return out;
    };
    for e in o
        .get("list")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = e.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !valid_id(id) || (id != DEFAULT_ID && !multi(ai)) {
            continue;
        }
        // Every path must be the one the AI and the id make, or the entry is not Flare's.
        let dir = e.get("dir").and_then(Value::as_str);
        if dir.map(str::to_string) != dir_rel(ai, id) {
            continue;
        }
        let avatar = match e.get("avatar") {
            None | Some(Value::Null) => false,
            Some(Value::String(s)) if Some(s.as_str()) == avatar_rel(ai, id).as_deref() => true,
            Some(_) => continue,
        };
        let email = e.get("email").and_then(Value::as_str).and_then(Email::new);
        let acc = Account {
            id: id.to_string(),
            signed: id != DEFAULT_ID
                && email.is_none()
                && e.get("signed").and_then(Value::as_bool) == Some(true),
            email,
            plan: e.get("plan").and_then(Value::as_str).and_then(clean_plan),
            avatar,
            was: e.get("was").and_then(Value::as_str).and_then(Email::new),
        };
        if id == DEFAULT_ID {
            out.list[0] = acc;
        } else if out.find(id).is_none() {
            out.list.push(acc);
        }
    }
    let yes = |k: &str| multi(ai) && o.get(k).and_then(Value::as_bool) == Some(true);
    out.crossed = yes("crossed");
    if yes("default_removed") {
        out.default_removed = true;
        out.list.remove(0);
    }
    let ids = |k: &str| {
        let v = o.get(k).and_then(Value::as_array).into_iter().flatten();
        v.filter_map(Value::as_str)
            .filter(|id| dir_rel(ai, id).is_some())
            .map(str::to_string)
    };
    for id in ids("leaving") {
        if out.find(&id).is_none() && !out.leaving.contains(&id) {
            out.leaving.push(id);
        }
    }
    for id in ids("adding") {
        if !out.knows(&id) && !out.leaving.contains(&id) {
            out.adding.push(id);
        }
    }
    match o.get("active").and_then(Value::as_str) {
        Some(active) if out.find(active).is_some() || active == DEFAULT_ID => {
            out.active = active.to_string();
        }
        _ => out.active = out.list.first().map_or(DEFAULT_ID, |a| &a.id).to_string(),
    }
    out
}

/// The accounts in a file's text; anything not shaped right reads as the defaults.
pub fn parse(raw: &str) -> Accounts {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Accounts::default();
    };
    Accounts {
        claude: parse_ai("claude", v.get("claude")),
        codex: parse_ai("codex", v.get("codex")),
        agy: parse_ai("agy", v.get("agy")),
    }
}

fn ai_json(ai: &str, a: &AiAccounts) -> Value {
    let list: Vec<Value> = a
        .list
        .iter()
        .map(|acc| {
            let mut v = json!({
                "id": acc.id,
                "email": acc.email.as_ref().map(Email::as_str),
                "plan": acc.plan,
                "avatar": if acc.avatar { avatar_rel(ai, &acc.id) } else { None },
                "dir": dir_rel(ai, &acc.id),
            });
            if let Some(was) = &acc.was {
                v["was"] = json!(was.as_str());
            }
            if acc.signed {
                v["signed"] = json!(true);
            }
            v
        })
        .collect();
    // The later keys are written only when they say something: a file that needs none is as it always was.
    let mut v = json!({"active": a.active, "list": list});
    if a.default_removed {
        v["default_removed"] = json!(true);
    }
    if a.crossed {
        v["crossed"] = json!(true);
    }
    if !a.leaving.is_empty() {
        v["leaving"] = json!(a.leaving);
    }
    if !a.adding.is_empty() {
        v["adding"] = json!(a.adding);
    }
    v
}

/// The file's text.
pub fn to_json(a: &Accounts) -> String {
    let mut m = Map::new();
    m.insert("version".into(), json!(1));
    for ai in AIS {
        if let Some(x) = a.of(ai) {
            m.insert(ai.into(), ai_json(ai, x));
        }
    }
    serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_default()
}

/// The accounts in `<profile>/accounts.json` (the defaults when there is none). BLOCKING: a worker or the start.
pub fn load(profile: &Path) -> Accounts {
    // sync-ok: the accounts worker or the start, never a frame
    match std::fs::read_to_string(profile.join(FILE)) {
        Ok(raw) => parse(&raw),
        Err(_) => Accounts::default(),
    }
}

/// Writes `<profile>/accounts.json` atomically. BLOCKING.
pub fn save(profile: &Path, a: &Accounts) -> std::io::Result<()> {
    crate::atomic::write_atomic(&profile.join(FILE), &to_json(a)) // sync-ok: a small file, on a pick or a worker
}

#[cfg(test)]
mod tests {
    use super::*;

    fn em(s: &str) -> Option<Email> {
        Email::new(s)
    }

    #[test]
    fn the_defaults_are_one_default_account_per_ai_in_use() {
        let a = Accounts::default();
        for ai in AIS {
            let x = a.of(ai).expect("a known AI");
            assert_eq!(x.list.len(), 1);
            assert!(x.active().is_some_and(Account::is_default));
            assert_eq!(a.active_id(ai), DEFAULT_ID);
        }
        assert_eq!(parse(""), Accounts::default());
        assert_eq!(parse("[1,2]"), Accounts::default());
        assert_eq!(parse(r#"{"claude":5}"#), Accounts::default());
    }

    /// Rule 1533: an id is 8 lower-case hex characters, and every path is the one the AI and the id make.
    #[test]
    fn ids_and_paths_are_checked_so_nothing_points_outside_the_profile() {
        assert!(valid_id("default") && valid_id("3fa9c2d1"));
        for bad in [
            "",
            "3FA9C2D1",
            "3fa9c2d",
            "3fa9c2d10",
            "../x/abc",
            "3fa9c2g1",
            "a/b",
        ] {
            assert!(!valid_id(bad), "{bad}");
        }
        assert_eq!(
            dir_rel("claude", "3fa9c2d1").as_deref(),
            Some("accounts/claude/3fa9c2d1")
        );
        assert_eq!(dir_rel("claude", DEFAULT_ID), None);
        assert_eq!(dir_rel("agy", "3fa9c2d1"), None);
        assert_eq!(
            avatar_rel("codex", "default").as_deref(),
            Some("avatars/codex-default.png")
        );
        assert_eq!(id_from(0x3fa9_c2d1), "3fa9c2d1");
        assert_eq!(id_from(7), "00000007");
        let raw = r#"{"claude":{"active":"3fa9c2d1","list":[
            {"id":"3fa9c2d1","dir":"accounts/claude/3fa9c2d1","email":"w@c.com"},
            {"id":"0000000a","dir":"C:/Windows"},
            {"id":"0000000b","dir":"accounts/claude/0000000b","avatar":"../../evil.png"},
            {"id":"../../x","dir":"accounts/claude/../../x"},
            {"id":"0000000c"},
            {"id":"3fa9c2d1","dir":"accounts/claude/3fa9c2d1","email":"again@c.com"}]},
          "agy":{"active":"0000000d","list":[{"id":"0000000d","dir":null}]}}"#;
        let a = parse(raw);
        let ids: Vec<&str> = a.claude.list.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, ["default", "3fa9c2d1"]);
        assert_eq!(a.claude.active, "3fa9c2d1");
        assert_eq!(a.claude.list[1].email, em("w@c.com"));
        assert_eq!(a.agy, AiAccounts::default());
    }

    #[test]
    fn a_round_trip_keeps_everything() {
        let mut a = Accounts::default();
        assert!(a.add("claude", "3fa9c2d1"));
        assert!(a.add("codex", "00c0ffee"));
        assert!(a.set_active("claude", "3fa9c2d1"));
        assert!(a.set_read("claude", DEFAULT_ID, em("me@x.com"), Some("Ultra".into())));
        assert!(a.set_read("claude", "3fa9c2d1", em("w@c.com"), Some("Pro".into())));
        assert!(a.set_avatar("claude", "3fa9c2d1", true));
        let text = to_json(&a);
        assert!(text.contains("\"avatars/claude-3fa9c2d1.png\""));
        assert!(text.contains("\"accounts/codex/00c0ffee\""));
        assert_eq!(parse(&text), a);
    }

    #[test]
    fn a_removed_active_falls_back_to_the_default() {
        let mut a = Accounts::default();
        assert!(!a.add("agy", "3fa9c2d1"), "agy keeps one login");
        assert!(!a.add("claude", "BAD"));
        assert!(a.add("claude", "3fa9c2d1"));
        assert!(!a.add("claude", "3fa9c2d1"), "no repeat");
        assert!(a.set_active("claude", "3fa9c2d1"));
        assert!(!a.set_active("claude", "3fa9c2d1"), "already in use");
        assert!(!a.set_active("claude", "ffffffff"), "not an account");
        assert!(a.remove("claude", "3fa9c2d1"));
        assert_eq!(a.active_id("claude"), DEFAULT_ID);
        assert!(!a.remove("claude", "3fa9c2d1"));
        assert_eq!(a.claude.leaving, ["3fa9c2d1"], "its folder is still there");
        assert!(a.claude.several(), "its conversations can still be resumed");
        assert!(a.left("claude", "3fa9c2d1") && !a.left("claude", "3fa9c2d1"));
    }

    /// Rules 1600 and 1601: the default account can go too, the next in the list is in use, the last one leaves an
    /// empty list, and the file keeps all of it. agy's never goes.
    #[test]
    fn the_default_can_be_removed_and_the_next_is_in_use() {
        let mut a = Accounts::default();
        assert!(!a.remove("agy", DEFAULT_ID));
        a.add("claude", "3fa9c2d1");
        a.add("claude", "5be0a7c4");
        a.set_read("claude", "3fa9c2d1", em("w@x.com"), None);
        assert!(a.remove("claude", DEFAULT_ID));
        assert!(!a.remove("claude", DEFAULT_ID), "once");
        assert_eq!(a.active_id("claude"), "3fa9c2d1");
        assert!(a.claude.default_removed && a.claude.several());
        let mut signed = a.clone();
        signed.add("claude", "0000000a");
        signed.set_read("claude", "0000000a", em("a@x.com"), None);
        signed.remove("claude", "3fa9c2d1");
        assert_eq!(
            signed.active_id("claude"),
            "0000000a",
            "never one that never signed in"
        );
        assert!(a.saw_login("claude", "5be0a7c4"), "a login with no email");
        assert_eq!(parse(&to_json(&a)), a, "a restart does not bring it back");
        assert!(a.remove("claude", "3fa9c2d1"));
        assert_eq!(a.active_id("claude"), "5be0a7c4");
        assert!(a.remove("claude", "5be0a7c4"));
        assert!(a.claude.list.is_empty() && a.claude.active().is_none());
        assert_eq!(a.active_id("claude"), DEFAULT_ID);
        assert_eq!(parse(&to_json(&a)), a);
        // An account added to an empty list is not in use before its sign-in, also after a restart.
        a.add("claude", "00c0ffee");
        assert!(a.claude.active().is_none());
        assert_eq!(parse(&to_json(&a)), a);
        // Signed in again (rule 1603): listed first; the account in use stays.
        assert!(a.restore_default("claude") && !a.restore_default("claude"));
        assert_eq!(a.claude.list[0].id, DEFAULT_ID);
        let text = to_json(&Accounts::default());
        for k in [
            "default_removed",
            "crossed",
            "leaving",
            "was",
            "adding",
            "signed",
        ] {
            assert!(!text.contains(k), "{k} only when needed");
        }
        // Junk: the default is dropped whatever the list says, and a folder is only named by a valid id.
        let a = parse(
            r#"{"claude":{"active":"ffffffff","default_removed":true,"leaving":["default","../x","0000000a","0000000a"],
            "list":[{"id":"default","dir":null},{"id":"3fa9c2d1","dir":"accounts/claude/3fa9c2d1"}]},
            "agy":{"default_removed":true,"crossed":true}}"#,
        );
        assert_eq!(a.active_id("claude"), "3fa9c2d1");
        assert_eq!(a.claude.list.len(), 1);
        assert_eq!(a.claude.leaving, ["0000000a"]);
        assert_eq!(a.agy, AiAccounts::default());
    }

    /// Rule 1617: an account being added is no account: not listed, not counted, not one to pick or fall back to, also
    /// after a restart. It is one once its sign-in finished. A listed one leaves the list only with no sign of a login.
    #[test]
    fn an_account_being_added_is_in_no_list() {
        let mut a = Accounts::default();
        assert!(!a.begin("agy", "3fa9c2d1"));
        assert!(!a.begin("claude", "BAD"));
        assert!(a.begin("claude", "3fa9c2d1") && !a.begin("claude", "3fa9c2d1"));
        assert!(a.claude.knows("3fa9c2d1") && a.claude.find("3fa9c2d1").is_none());
        assert!(!a.claude.several() && !a.set_active("claude", "3fa9c2d1"));
        assert_eq!(parse(&to_json(&a)), a);
        assert!(a.remove("claude", DEFAULT_ID));
        assert!(a.claude.active().is_none() && !a.remove("claude", "3fa9c2d1"));
        assert!(a.finish("claude", "3fa9c2d1") && !a.finish("claude", "3fa9c2d1"));
        assert!(a.claude.list[0].signed && a.claude.adding.is_empty());
        assert_eq!(parse(&to_json(&a)), a, "its login is remembered");
        assert!(!a.unlist("claude", "3fa9c2d1"), "it was signed in");
        a.set_read("claude", "3fa9c2d1", em("a@x.com"), None);
        assert!(!a.claude.list[0].signed, "the email says it");
        assert_eq!(parse(&to_json(&a)), a);
        // An older Flare's entry.
        a.add("claude", "5be0a7c4");
        a.set_active("claude", "5be0a7c4");
        assert!(a.unlist("claude", "5be0a7c4"));
        assert_eq!(a.claude.active, "3fa9c2d1", "it was in use");
        assert_eq!(a.claude.adding, ["5be0a7c4"]);
        assert!(a.forget("claude", "5be0a7c4") && !a.forget("claude", "5be0a7c4"));
        // With the other one gone, one that never signed in is not in use.
        a.add("claude", "0000000a");
        a.remove("claude", "3fa9c2d1");
        assert!(a.claude.active().is_none());
        // Junk, and an id that is listed or leaving too.
        let a = parse(
            r#"{"claude":{"leaving":["0000000b"],"adding":["../x","default","3fa9c2d1","0000000b","0000000c","0000000c"],
            "list":[{"id":"3fa9c2d1","dir":"accounts/claude/3fa9c2d1"}]},"agy":{"adding":["0000000c"]}}"#,
        );
        assert_eq!(a.claude.adding, ["0000000c"]);
        assert!(a.agy.adding.is_empty());
    }

    /// Rule 1606: another email in an account's place is noticed and kept until the first one is back or the person
    /// keeps the new one; of two rows with one email, one always says so.
    #[test]
    fn a_changed_login_and_a_repeated_one_are_noticed() {
        let mut a = Accounts::default();
        a.add("claude", "3fa9c2d1");
        a.set_read("claude", DEFAULT_ID, em("one@x.com"), None);
        a.set_read("claude", "3fa9c2d1", em("two@x.com"), None);
        assert_eq!(a.claude.notices(), [None, None]);
        a.set_read("claude", DEFAULT_ID, em("One@x.com"), None);
        assert_eq!(a.claude.notices(), [None, None], "only its case changed");
        a.set_read("claude", DEFAULT_ID, em("two@x.com"), None);
        let was = em("One@x.com").unwrap();
        let changed = |same| {
            Some(Notice::Changed {
                was: was.clone(),
                same,
            })
        };
        assert_eq!(a.claude.notices(), [changed(true), None]);
        assert_eq!(parse(&to_json(&a)), a, "kept over a restart");
        a.set_read("claude", DEFAULT_ID, em("three@x.com"), None);
        assert_eq!(a.claude.notices(), [changed(false), None], "the first one");
        a.set_read("claude", DEFAULT_ID, em("one@x.com"), None);
        assert_eq!(a.claude.notices(), [None, None], "it is back");
        a.set_read("claude", DEFAULT_ID, em("two@x.com"), None);
        assert!(a.keep_login("claude", DEFAULT_ID));
        assert!(!a.keep_login("claude", DEFAULT_ID));
        assert_eq!(a.claude.notices(), [None, Some(Notice::Same)]);
    }

    #[test]
    fn a_read_keeps_the_last_on_none_and_cleans_its_words() {
        let mut a = Accounts::default();
        assert!(a.set_read("codex", DEFAULT_ID, em(" me@x.com "), None));
        assert!(!a.set_read("codex", DEFAULT_ID, None, None));
        assert!(!a.set_read("codex", DEFAULT_ID, None, Some(" ".into())));
        assert!(!a.set_read("codex", DEFAULT_ID, None, Some("x".repeat(PLAN_MAX + 1))));
        assert_eq!(a.codex.list[0].email, em("me@x.com"));
        assert_eq!(a.codex.list[0].plan, None);
        assert!(Email::new("a\nb").is_none());
        assert!(Email::new(&"a".repeat(EMAIL_MAX + 1)).is_none());
    }

    /// Rule 1540: an email never shows in a debug print.
    #[test]
    fn an_email_never_shows_in_debug() {
        let mut a = Accounts::default();
        a.set_read("claude", DEFAULT_ID, em("secret.person@example.com"), None);
        let dbg = format!("{a:?}");
        assert!(!dbg.contains("secret.person"), "{dbg}");
        assert!(dbg.contains("Email(hidden)"));
    }

    #[test]
    fn the_default_avatar_is_the_first_letter() {
        assert_eq!(initial(em("name@example.com").as_ref(), "claude"), "N");
        assert_eq!(initial(em("_x@y").as_ref(), "claude"), "X");
        assert_eq!(initial(None, "codex"), "C");
        assert_eq!(initial(None, "agy"), "A");
    }

    #[test]
    fn load_and_save_go_through_the_profile_file() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert_eq!(load(dir.path()), Accounts::default());
        let mut a = Accounts::default();
        a.add("claude", "3fa9c2d1");
        save(dir.path(), &a).expect("saved");
        assert_eq!(load(dir.path()), a);
    }
}
