//! The last use read of every account, kept in `usage.json` in the profile (rule 2215), so the card, the account menu and
//! Settings > Accounts show it at once after a restart. Numbers, names of limits and times only: never a login. The
//! email is there to tell whether the account still has the login the numbers are of, as `accounts.json` has it.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::account_limits::AccountUse;
use crate::accounts::Email;
use crate::usage_feed::{AiUsage, Limit, ModelLimit, NamedLimit, Report, Window};

/// The file's name in the profile.
pub const FILE: &str = "usage.json";
/// More than any real file: a bigger one is not read.
const MAX_BYTES: u64 = 1024 * 1024;
/// More limits of one account than any AI gives.
const MAX_LIMITS: usize = 64;
/// How far ahead of this computer's clock a reading may be.
const AHEAD_S: i64 = 60;

/// One account's last reading.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub ai: String,
    pub id: String,
    pub email: Option<Email>,
    /// When it came (Unix seconds).
    pub at: i64,
    pub used: AccountUse,
}

fn limit_json(l: &Limit) -> Value {
    json!({ "used": l.used, "resets_at": l.resets_at })
}

fn limit_from(v: &Value) -> Option<Limit> {
    Some(Limit {
        used: percent(v.get("used")?)?,
        resets_at: v.get("resets_at")?.as_i64()?,
    })
}

fn percent(v: &Value) -> Option<f32> {
    let n = v.as_f64().filter(|n| n.is_finite())?;
    Some(n.clamp(0.0, 100.0) as f32)
}

fn text(v: &Value, key: &str) -> Option<String> {
    let s = v.get(key)?.as_str()?;
    (s.chars().count() <= 200 && !s.chars().any(char::is_control)).then(|| s.to_string())
}

fn window_word(w: Window) -> &'static str {
    match w {
        Window::FiveHour => "5h",
        Window::Weekly => "week",
        Window::Other => "other",
    }
}

fn window_from(s: &str) -> Window {
    match s {
        "5h" => Window::FiveHour,
        "week" => Window::Weekly,
        _ => Window::Other,
    }
}

fn named_json(l: &NamedLimit) -> Value {
    json!({
        "group": l.group,
        "group_name": l.group_name,
        "window": window_word(l.window),
        "name": l.name,
        "used": l.used,
        "resets_at": l.resets_at,
        "expires_at": l.expires_at,
        "left": l.left,
        "as_left": l.as_left,
        "span": l.span,
    })
}

fn named_from(v: &Value) -> Option<NamedLimit> {
    let num = |k: &str| v.get(k).and_then(Value::as_i64);
    Some(NamedLimit {
        group: text(v, "group"),
        group_name: text(v, "group_name").unwrap_or_default(),
        window: window_from(v.get("window")?.as_str()?),
        name: text(v, "name")?,
        used: v.get("used").and_then(percent),
        resets_at: num("resets_at"),
        expires_at: num("expires_at"),
        left: (v.get("left").and_then(Value::as_f64)).filter(|n| n.is_finite() && *n >= 0.0),
        as_left: v.get("as_left").and_then(Value::as_bool).unwrap_or(false),
        span: num("span"),
        read_at: None,
    })
}

fn used_json(u: &AccountUse) -> (&'static str, Value) {
    match u {
        AccountUse::Claude(r) => (
            "claude",
            json!({
                "five_hour": r.five_hour.as_ref().map(limit_json),
                "weekly": r.weekly.as_ref().map(limit_json),
                "models": r.models.as_ref().map(|m| m
                    .iter()
                    .map(|m| json!({ "name": m.name, "limit": m.limit.as_ref().map(limit_json) }))
                    .collect::<Vec<_>>()),
            }),
        ),
        AccountUse::Codex(u) => (
            "limits",
            Value::Array(u.limits.iter().map(named_json).collect()),
        ),
    }
}

fn used_from(v: &Value) -> Option<AccountUse> {
    if let Some(c) = v.get("claude") {
        let models = c.get("models").and_then(Value::as_array).map(|a| {
            a.iter()
                .take(MAX_LIMITS)
                .filter_map(|m| {
                    Some(ModelLimit {
                        name: text(m, "name")?,
                        limit: m.get("limit").and_then(limit_from),
                    })
                })
                .collect()
        });
        return Some(AccountUse::Claude(Report {
            five_hour: c.get("five_hour").and_then(limit_from),
            weekly: c.get("weekly").and_then(limit_from),
            models,
        }));
    }
    let limits = v.get("limits")?.as_array()?;
    Some(AccountUse::Codex(AiUsage {
        limits: limits
            .iter()
            .take(MAX_LIMITS)
            .filter_map(named_from)
            .collect(),
        ..AiUsage::default()
    }))
}

/// The file's text for `all`, in a fixed order.
pub fn to_text(mut all: Vec<Saved>) -> String {
    all.sort_by(|a, b| (&a.ai, &a.id).cmp(&(&b.ai, &b.id)));
    let list: Vec<Value> = all
        .iter()
        .map(|s| {
            let mut m = Map::new();
            m.insert("ai".into(), json!(s.ai));
            m.insert("id".into(), json!(s.id));
            m.insert("email".into(), json!(s.email.as_ref().map(Email::as_str)));
            m.insert("at".into(), json!(s.at));
            let (key, used) = used_json(&s.used);
            m.insert(key.into(), used);
            Value::Object(m)
        })
        .collect();
    json!({ "version": 1, "accounts": list }).to_string()
}

/// The readings in the file's text; one that does not read, or that is from the future, is left out.
pub fn from_text(t: &str, now_unix: i64) -> Vec<Saved> {
    let Ok(v) = serde_json::from_str::<Value>(t) else {
        return Vec::new();
    };
    let one = |v: &Value| {
        let at = v
            .get("at")?
            .as_i64()
            .filter(|at| *at > 0 && *at <= now_unix + AHEAD_S)?;
        Some(Saved {
            ai: text(v, "ai")?,
            id: text(v, "id")?,
            email: v.get("email").and_then(Value::as_str).and_then(Email::new),
            at,
            used: used_from(v)?,
        })
    };
    v.get("accounts")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(one).collect())
        .unwrap_or_default()
}

/// The readings kept in `profile`. BLOCKING (a small file).
pub fn load(profile: &Path, now_unix: i64) -> Vec<Saved> {
    let p = profile.join(FILE);
    // sync-ok: the accounts worker, never the UI thread
    if std::fs::metadata(&p).map_or(true, |m| m.len() > MAX_BYTES) {
        return Vec::new();
    }
    // sync-ok: the accounts worker, never the UI thread
    std::fs::read_to_string(p).map_or_else(|_| Vec::new(), |t| from_text(&t, now_unix))
}

/// Keeps `text` ([`to_text`]) in `profile`. BLOCKING (a small file).
pub fn save(profile: &Path, text: &str) -> std::io::Result<()> {
    flare_settings::atomic::write_atomic(&profile.join(FILE), text) // sync-ok: the accounts worker
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_040_000;

    fn claude(at: i64) -> Saved {
        let l = |used| Limit {
            used,
            resets_at: NOW + 9_000,
        };
        Saved {
            ai: "claude".into(),
            id: "3fa9c2d1".into(),
            email: Email::new("work@company.com"),
            at,
            used: AccountUse::Claude(Report {
                five_hour: None,
                weekly: Some(l(97.5)),
                models: Some(vec![
                    ModelLimit {
                        name: "Fable".into(),
                        limit: Some(l(12.0)),
                    },
                    ModelLimit {
                        name: "Opus".into(),
                        limit: None,
                    },
                ]),
            }),
        }
    }

    fn agy() -> Saved {
        let mut left = NamedLimit::pct(Some("3p"), Window::Weekly, "Weekly", 0.0, None);
        left.used = None;
        left.left = Some(12.0);
        left.as_left = true;
        left.group_name = "Claude and GPT models".into();
        left.expires_at = Some(NOW + 60);
        Saved {
            ai: "agy".into(),
            id: "default".into(),
            email: None,
            at: NOW - 5,
            used: AccountUse::Codex(AiUsage {
                limits: vec![
                    NamedLimit::pct(None, Window::FiveHour, "5-hour", 41.0, Some(NOW + 60)),
                    left,
                ],
                ..AiUsage::default()
            }),
        }
    }

    /// Rule 2215: what is kept is what is read again.
    #[test]
    fn the_readings_come_back_as_they_were() {
        let all = vec![agy(), claude(NOW - 90_000)];
        assert_eq!(from_text(&to_text(all.clone()), NOW), all);
        let tmp = tempfile::tempdir().expect("a temp dir");
        assert_eq!(load(tmp.path(), NOW), vec![]);
        save(tmp.path(), &to_text(all.clone())).expect("it writes");
        assert_eq!(load(tmp.path(), NOW), all);
    }

    /// Junk, a number that is none, and a reading from the future are left out; the others stay.
    #[test]
    fn what_does_not_read_is_left_out() {
        for t in ["", "[]", "{", r#"{"accounts":5}"#, r#"{"accounts":[5,{}]}"#] {
            assert_eq!(from_text(t, NOW), vec![], "{t}");
        }
        let all = to_text(vec![agy(), claude(NOW + 3_600)]);
        assert_eq!(from_text(&all, NOW), vec![agy()]);
        let high = to_text(vec![claude(NOW)]).replace("97.5", "970.5");
        let got = from_text(&high, NOW);
        let AccountUse::Claude(r) = &got[0].used else {
            panic!("a Claude reading");
        };
        assert_eq!(r.weekly.map(|l| l.used), Some(100.0));
    }
}
