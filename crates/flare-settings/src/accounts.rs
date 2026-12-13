//! The accounts of each AI (rules 1533 to 1541, spec `docs/superpowers/specs/2026-12-13-accounts-design.md`):
//! `<profile>/accounts.json`, which accounts Flare knows per AI, which one is in use, and what was last read of each
//! (its email and plan, cached for the quick view and Settings until the next read).
//!
//! Every AI always has its default account (id [`DEFAULT_ID`]): the user's normal home (`~/.claude`, `~/.codex`, agy's
//! one login), never moved or removed. An extra account (Claude and Codex only) lives in `<profile>/accounts/<ai>/<id>/`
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
    /// Last read; `None` until the first read (a new account before its sign-in).
    pub email: Option<Email>,
    /// Last read ("Ultra", "Pro").
    pub plan: Option<String>,
    /// The user picked a picture of their own (it is at [`avatar_rel`]); false draws the default avatar.
    pub avatar: bool,
}

impl Account {
    pub fn new(id: &str) -> Account {
        Account {
            id: id.to_string(),
            email: None,
            plan: None,
            avatar: false,
        }
    }

    pub fn is_default(&self) -> bool {
        self.id == DEFAULT_ID
    }
}

/// One AI's accounts: the default first, then the extra ones in the order they were added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiAccounts {
    pub active: String,
    pub list: Vec<Account>,
}

impl Default for AiAccounts {
    fn default() -> Self {
        AiAccounts {
            active: DEFAULT_ID.to_string(),
            list: vec![Account::new(DEFAULT_ID)],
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

    /// The account in use (the default when the kept id is gone).
    pub fn active(&self) -> &Account {
        self.find(&self.active).unwrap_or(&self.list[0])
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
        self.of(ai).map_or(DEFAULT_ID, |a| a.active().id.as_str())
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

    /// Takes an extra account out (the default never goes); when it was in use, the default is in use again. False when
    /// nothing was taken out.
    pub fn remove(&mut self, ai: &str, id: &str) -> bool {
        let Some(a) = self.of_mut(ai) else {
            return false;
        };
        if id == DEFAULT_ID || a.find(id).is_none() {
            return false;
        }
        a.list.retain(|x| x.id != id);
        if a.active == id {
            a.active = DEFAULT_ID.to_string();
        }
        true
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

    /// Keeps what was read of an account: a `None` keeps the last. False when nothing changed.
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
            acc.email = Some(e);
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

/// One AI's accounts from its JSON: the default first whatever the file's order, bad or repeated entries dropped, an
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
        let acc = Account {
            id: id.to_string(),
            email: e.get("email").and_then(Value::as_str).and_then(Email::new),
            plan: e.get("plan").and_then(Value::as_str).and_then(clean_plan),
            avatar,
        };
        if id == DEFAULT_ID {
            out.list[0] = acc;
        } else if out.find(id).is_none() {
            out.list.push(acc);
        }
    }
    if let Some(active) = o.get("active").and_then(Value::as_str)
        && out.find(active).is_some()
    {
        out.active = active.to_string();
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
            json!({
                "id": acc.id,
                "email": acc.email.as_ref().map(Email::as_str),
                "plan": acc.plan,
                "avatar": if acc.avatar { avatar_rel(ai, &acc.id) } else { None },
                "dir": dir_rel(ai, &acc.id),
            })
        })
        .collect();
    json!({"active": a.active, "list": list})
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
            assert!(x.active().is_default());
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
    fn the_default_is_never_removed_and_a_removed_active_falls_back() {
        let mut a = Accounts::default();
        assert!(!a.add("agy", "3fa9c2d1"), "agy keeps one login");
        assert!(!a.add("claude", "BAD"));
        assert!(a.add("claude", "3fa9c2d1"));
        assert!(!a.add("claude", "3fa9c2d1"), "no repeat");
        assert!(!a.remove("claude", DEFAULT_ID));
        assert!(a.set_active("claude", "3fa9c2d1"));
        assert!(!a.set_active("claude", "3fa9c2d1"), "already in use");
        assert!(!a.set_active("claude", "ffffffff"), "not an account");
        assert!(a.remove("claude", "3fa9c2d1"));
        assert_eq!(a.active_id("claude"), DEFAULT_ID);
        assert!(!a.remove("claude", "3fa9c2d1"));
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
