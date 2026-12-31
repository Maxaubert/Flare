//! The quick view's account source (issue #354, rules 1408 to 1411): the 5-hour and weekly limits read straight from
//! the person's Claude account, so the card stays current when Claude is used on a phone or the web (the status line
//! feed, `usage_feed`, moves only while a Claude Code session in a Flare tab runs).
//!
//! Always on while the quick view card shows (rule 1408, no switch since 2026-12-04). One GET to `https://api.anthropic.com/api/oauth/usage` with Claude
//! Code's own login: `<CLAUDE_CONFIG_DIR or ~/.claude>/.credentials.json` (`claudeAiOauth.accessToken`, with
//! `expiresAt` in Unix ms); on macOS the login keychain item of the account in use first (the same JSON, rule 1922,
//! `claude_keychain`), then the file. The endpoint is undocumented; a real call answered 200 on 2026-11-30 (the fixture
//! `tests/fixtures/usage_api_sample.json`). Only `five_hour` and `seven_day` are read, each null or
//! `{utilization: 0 to 100, resets_at: ISO-8601}`, and the entries of `limits` for one model
//! alone (rule 1419, `tests/fixtures/usage_api_fable.json`, 2026-12-01: Fable; no other model was seen yet, so the same
//! shape is assumed for the others).
//!
//! The token is read-only and short-lived here (rule 1409): it is never refreshed, never written, never logged, never
//! put in an error or a `Debug`, and is held only for the one request, in its header. An expired token is not sent:
//! the worker waits until the credentials change (the file's time, or on macOS the keychain item's mark; Claude Code
//! renews them when it runs) or 5 minutes pass.
//!
//! Pace (rule 1410): every 2 minutes while the card shows; at once when the switch goes on or the card appears; when
//! the popover opens on a reading over 30 s old. 429 or 5xx: 10 minutes. 401, 403, no login or an expired one: the
//! next credentials change or 5 minutes. A network error: the next normal tick. Never twice within 60 s, whatever
//! happens, also across a stop and a start (the pace is kept by the owner, not by the thread). The floor and the waits
//! are the account's: a switch of the account in use hands them over ([`Held`]).
//!
//! The accounts not in use are read by the same call ([`fetch_once`]), each with its own saved login, through
//! `accounts::AccountsIo::usage_of`: while the popover is open, and for the automatic switch (rule 1666). One
//! [`Pacer`] per account in `accounts_page` paces both.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

use crate::usage_feed::{FABLE, Limit, ModelLimit, Report, in_window, pct, unix_now};

/// The one address the token is ever sent to.
pub const URL: &str = "https://api.anthropic.com/api/oauth/usage";
/// The beta header the endpoint wants with an OAuth token.
const BETA: &str = "oauth-2025-04-20";
/// The normal pace while the card shows.
pub const EVERY_S: i64 = 120;
/// Never two tries closer than this.
pub const FLOOR_S: i64 = 60;
/// After a 429, a 5xx or an answer that is not the usage: wait this long.
pub const BUSY_S: i64 = 600;
/// After 401 or 403, no login or an expired one: wait this long, or until the credentials change.
pub const LOGIN_S: i64 = 300;
/// The popover asks for a new reading when the newest is older than this.
pub const FRESH_S: i64 = 30;
/// The whole request, connect to the last byte.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// While the worker waits for a new login, it looks at the credentials file's time this often.
const LOOK_EVERY_S: i64 = 15;
/// The pace of what the card could show but does not show now (rule 2217): the other AIs and the accounts not in use.
pub const BACKGROUND_S: i64 = 900;
/// The most of an answer that is read (the real one is under 1 KiB).
const BODY_MAX: u64 = 256 * 1024;
/// The most model limits kept besides Fable, and the most of a model's name (rule 1419).
const MODELS_MAX: usize = 8;
const MODEL_NAME_MAX: usize = 40;

/// Why a try gave no reading. Unit variants only: nothing from the credentials or the answer is carried (rule 1409).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No credentials, or no access token in them.
    NoLogin,
    /// The token's `expiresAt` has passed: not sent.
    Expired,
    /// 401 or 403.
    Refused,
    /// 429 or 5xx.
    Busy,
    /// No answer: no connection, a timeout, a cut body.
    Network,
    /// An answer that is not the usage (another status, or a body without `five_hour` and `seven_day`).
    Unexpected,
}

/// What the worker waits for after a try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wait {
    Normal,
    Busy,
    Login,
}

impl Failure {
    fn wait(self) -> Wait {
        match self {
            Failure::NoLogin | Failure::Expired | Failure::Refused => Wait::Login,
            Failure::Busy | Failure::Unexpected => Wait::Busy,
            Failure::Network => Wait::Normal,
        }
    }
}

/// Claude Code's access token, held only for one request. Its `Debug` never shows it; it has no `Display`.
pub struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(hidden)")
    }
}

/// The token in Claude Code's credentials JSON (`claudeAiOauth.accessToken`), unless `expiresAt` (Unix ms) is at or
/// before `now_ms`. The JSON (which also holds the refresh token) is dropped before this returns; a parse error is
/// never formatted, since serde's messages can quote the text.
pub fn token_from(creds: &str, now_ms: i64) -> Result<Token, Failure> {
    let v: Value = serde_json::from_str(creds).map_err(|_| Failure::NoLogin)?;
    let o = v.get("claudeAiOauth").ok_or(Failure::NoLogin)?;
    let token = o
        .get("accessToken")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .ok_or(Failure::NoLogin)?;
    if let Some(exp) = o.get("expiresAt").and_then(Value::as_f64)
        && exp <= now_ms as f64
    {
        return Err(Failure::Expired);
    }
    Ok(Token(token.to_string()))
}

/// The plan in Claude Code's credentials JSON, as the card and the accounts read it (rules 1529 and 1555): `claudeAiOauth`'s
/// `subscriptionType` with its `rateLimitTier` ("max" with "default_claude_max_20x" reads "Max 20x"). Neither is
/// secret; the token is never read here. `None` when there is no plan.
pub fn plan_from(creds: &str) -> Option<String> {
    let v: Value = serde_json::from_str(creds).ok()?;
    let o = v.get("claudeAiOauth")?;
    let sub = o.get("subscriptionType")?.as_str()?.trim();
    let tier = o
        .get("rateLimitTier")
        .and_then(Value::as_str)
        .unwrap_or_default();
    plan_text(sub, tier)
}

/// "max" + "default_claude_max_20x" reads "Max 20x"; "pro" reads "Pro"; anything else with its first letter in
/// capitals. Empty reads `None`.
pub fn plan_text(sub: &str, tier: &str) -> Option<String> {
    let sub = sub.trim();
    if sub.is_empty() || sub.len() > 40 {
        return None;
    }
    let mut out = capital(sub);
    if let Some(x) = tier.rsplit('_').next().filter(|x| {
        x.len() > 1 && x.ends_with('x') && x[..x.len() - 1].bytes().all(|b| b.is_ascii_digit())
    }) && tier.contains(sub)
    {
        out = format!("{out} {x}");
    }
    Some(out)
}

/// The text with its first letter in capitals ("plus" reads "Plus").
pub fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// Claude's Credits as the card reads them (`ai.credits`), from the usage answer: `extra_usage.is_enabled` false
/// reads "Off"; enabled, the used credits of the monthly limit in its currency ("$12 of $50"), and "On" when a field
/// does not read (only the disabled shape has been seen, assumption A3). `None` when the answer has no
/// `extra_usage`.
pub fn parse_credits(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let e = v.get("extra_usage")?;
    if !e.is_object() {
        return None;
    }
    if e.get("is_enabled").and_then(Value::as_bool) != Some(true) {
        return Some("Off".into());
    }
    let places = e
        .get("decimal_places")
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .min(4) as usize;
    let money = |key: &str| -> Option<String> {
        let n = e
            .get(key)?
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0)?;
        let n = n / 10f64.powi(places as i32);
        let cur = e.get("currency").and_then(Value::as_str).unwrap_or("");
        let sym = match cur {
            "USD" | "usd" => "$",
            "EUR" | "eur" => "\u{20ac}",
            "GBP" | "gbp" => "\u{a3}",
            _ => "",
        };
        let num = if n.fract() == 0.0 {
            format!("{n:.0}")
        } else {
            format!("{n:.2}")
        };
        Some(if sym.is_empty() && !cur.is_empty() {
            format!("{num} {cur}")
        } else {
            format!("{sym}{num}")
        })
    };
    Some(match (money("used_credits"), money("monthly_limit")) {
        (Some(u), Some(l)) => format!("{u} of {l}"),
        _ => "On".into(),
    })
}

/// `<CLAUDE_CONFIG_DIR or ~/.claude>/.credentials.json`, where Claude Code keeps its login on Windows and Linux (and on
/// macOS when the keychain is not used).
pub fn creds_file() -> Option<PathBuf> {
    // The account in use, when it is an extra one (rule 1536): the quick view reads its login only.
    if let Some(dir) = crate::accounts::active_dir("claude") {
        return Some(dir.join(".credentials.json"));
    }
    let home = flare_agent::resume::claude_home()?;
    let dir =
        flare_agent::resume::store_root(&home, std::env::var_os("CLAUDE_CONFIG_DIR").as_deref());
    Some(dir.join(".credentials.json"))
}

/// The keychain item of the Claude account in use (macOS, rule 1922): an extra account's own, else the default
/// account's (named after the person's own `CLAUDE_CONFIG_DIR`, if any). Never another account's. None off macOS.
pub fn active_service() -> Option<String> {
    if !crate::claude_keychain::USED {
        return None;
    }
    Some(match crate::accounts::active_dir("claude") {
        Some(d) => crate::claude_keychain::service_for(Some(d.as_os_str())),
        None => {
            crate::claude_keychain::service_for(std::env::var_os("CLAUDE_CONFIG_DIR").as_deref())
        }
    })
}

/// When the login last changed: the keychain item's mark on macOS (rule 1924), else the credentials file's time. None
/// without either.
pub fn creds_stamp() -> Option<SystemTime> {
    stamp_with(
        crate::claude_keychain::system(),
        active_service().as_deref(),
        creds_file(),
    )
}

/// [`creds_stamp`] over `kc`: `service`'s item's mark when it is there, else `file`'s time. The mark is made a
/// [`SystemTime`] (whole seconds, on every system the same) only to be compared for a change; it is no time.
pub fn stamp_with(
    kc: &dyn crate::claude_keychain::Keychain,
    service: Option<&str>,
    file: Option<PathBuf>,
) -> Option<SystemTime> {
    if let Some(s) = service
        && let Ok(Some(mark)) = kc.mark(s)
    {
        // Whole seconds (the mark's low 32 bits): a `SystemTime` keeps only 100 ns steps on Windows, so nanoseconds
        // would make nearby marks one stamp.
        return Some(SystemTime::UNIX_EPOCH + Duration::from_secs(mark & u64::from(u32::MAX)));
    }
    // sync-ok: the account source's worker, never the UI thread
    std::fs::metadata(file?).and_then(|m| m.modified()).ok()
}

/// The credentials JSON: on macOS the keychain item of the account in use first, then its file.
fn read_creds() -> Option<String> {
    read_creds_with(
        crate::claude_keychain::system(),
        active_service().as_deref(),
        creds_file(),
    )
}

/// [`read_creds`] over `kc`: `service`'s item, else `file`. Only that one item is ever asked (rule 1922).
pub fn read_creds_with(
    kc: &dyn crate::claude_keychain::Keychain,
    service: Option<&str>,
    file: Option<PathBuf>,
) -> Option<String> {
    if let Some(s) = service
        && let Some(t) = kc.secret(s)
    {
        return Some(t);
    }
    // sync-ok: the account source's worker, never the UI thread
    std::fs::read_to_string(file?).ok()
}

/// The login of the account in use is kept somewhere: its file, or on macOS its keychain item.
fn creds_there() -> bool {
    // sync-ok: the account source's worker, never the UI thread
    creds_file().is_some_and(|p| p.exists())
        || active_service()
            .is_some_and(|s| crate::claude_keychain::present(crate::claude_keychain::system(), &s))
}

/// The limits in a 200 answer as of `now_unix`: `five_hour` and `seven_day` (as weekly), each checked like a status
/// line's (percent clamped to 0 to 100, a reset time outside the window dropped). A null or bad field is `None`.
/// A body that is not an object with at least one of the two keys is [`Failure::Unexpected`] (the endpoint changed).
pub fn parse_usage(body: &str, now_unix: i64) -> Result<Report, Failure> {
    let v: Value = serde_json::from_str(body).map_err(|_| Failure::Unexpected)?;
    let o = v.as_object().ok_or(Failure::Unexpected)?;
    if !o.contains_key("five_hour") && !o.contains_key("seven_day") {
        return Err(Failure::Unexpected);
    }
    Ok(Report {
        five_hour: o.get("five_hour").and_then(|l| account_limit(l, now_unix)),
        weekly: o.get("seven_day").and_then(|l| account_limit(l, now_unix)),
        models: o
            .get("limits")
            .and_then(Value::as_array)
            .map(|all| model_limits(all, now_unix)),
    })
}

/// The model limits in `limits` (rule 1419), in the answer's order: at most [`MODELS_MAX`] besides Fable, which always
/// has a place. A model named twice (in any case) is one entry, with its first usable numbers.
fn model_limits(all: &[Value], now_unix: i64) -> Vec<ModelLimit> {
    let mut out: Vec<ModelLimit> = Vec::new();
    for new in all.iter().filter_map(|v| model_limit(v, now_unix)) {
        let id = new.id();
        if let Some(had) = out.iter_mut().find(|m| m.id() == id) {
            had.limit = had.limit.or(new.limit);
        } else if id == FABLE || out.iter().filter(|m| m.id() != FABLE).count() < MODELS_MAX {
            out.push(new);
        }
    }
    out
}

/// One entry of `limits` with `kind` "weekly_scoped" and a `scope.model.display_name`, as `{percent, resets_at}`; with
/// bad numbers it still names its model. Its `is_active` is not read: it was false on an account whose Fable use
/// counted (2026-12-01), and its meaning is not known.
fn model_limit(v: &Value, now_unix: i64) -> Option<ModelLimit> {
    if v.get("kind")?.as_str()? != "weekly_scoped" {
        return None;
    }
    let name = v.pointer("/scope/model/display_name")?.as_str()?;
    let name = flare_ctl::text::clean_text(name, MODEL_NAME_MAX);
    if name.is_empty() {
        return None;
    }
    let limit = limit_at(v, "percent", now_unix);
    Some(ModelLimit { name, limit })
}

/// Whether a 200 answer proves that the 5-hour and the weekly limit both have room: each is there, and null (not started
/// again) or under 100%, whatever its reset time. [`parse_usage`] drops a limit it cannot read, so a limit missing from
/// its report proves nothing.
pub fn shows_room(body: &str) -> bool {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    ["five_hour", "seven_day"].iter().all(|key| {
        v.get(key).is_some_and(|l| {
            l.is_null()
                || l.get("utilization")
                    .and_then(pct)
                    .is_some_and(|used| used.round() < f32::from(crate::auto_switch::LIMIT_PCT))
        })
    })
}

fn account_limit(v: &Value, now_unix: i64) -> Option<Limit> {
    limit_at(v, "utilization", now_unix)
}

/// The limit in `v`, its percent under `key`, checked.
fn limit_at(v: &Value, key: &str, now_unix: i64) -> Option<Limit> {
    let used = pct(v.get(key)?)?;
    let resets_at = iso_unix(v.get("resets_at")?.as_str()?)?;
    in_window(resets_at, now_unix).then_some(Limit { used, resets_at })
}

/// An ISO-8601 time with a zone (`2026-12-06T01:00:00.290247+00:00`, `...Z`) as Unix seconds; fractions dropped.
pub fn iso_unix(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let num = |from: usize, to: usize| -> Option<i64> {
        let part = s.get(from..to)?;
        if part.is_empty() || !part.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, se) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    let mut rest = &s[19..];
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        rest = &frac[digits..];
    }
    let offset = match rest {
        "Z" | "z" => 0,
        _ => {
            let rb = rest.as_bytes();
            if rb.len() != 6 || rb[3] != b':' {
                return None;
            }
            let sign = match rb[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let oh: i64 = rest.get(1..3)?.parse().ok()?;
            let om: i64 = rest.get(4..6)?.parse().ok()?;
            if oh > 23 || om > 59 {
                return None;
            }
            sign * (oh * 3600 + om * 60)
        }
    };
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se - offset)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// One try: the token from `creds` (none read is [`Failure::NoLogin`]; an expired one is never handed to `get`), the
/// request through `get`, then the answer. The credentials text is dropped before the request, the token right after.
pub fn fetch_with(
    creds: Option<String>,
    now_unix: i64,
    get: impl FnOnce(&Token) -> Result<(u16, String), Failure>,
) -> Result<Report, Failure> {
    let token = {
        let text = creds.ok_or(Failure::NoLogin)?;
        token_from(&text, now_unix.saturating_mul(1000))?
    };
    let got = get(&token);
    drop(token);
    let (status, body) = got?;
    answer(status, &body, now_unix)
}

/// What a status and a body mean.
pub fn answer(status: u16, body: &str, now_unix: i64) -> Result<Report, Failure> {
    match status {
        200 => parse_usage(body, now_unix),
        401 | 403 => Err(Failure::Refused),
        429 | 500..=599 => Err(Failure::Busy),
        _ => Err(Failure::Unexpected),
    }
}

/// The real try: Claude Code's login, one GET to [`URL`] (the ignored live test; the window uses
/// [`fetch_live_full`]).
#[cfg(test)]
pub fn fetch_live(now_unix: i64) -> Result<Report, Failure> {
    fetch_with(read_creds(), now_unix, |t| http_get(URL, t))
}

/// One Claude reading: the limits, plus the plan (from the login) and the credits (from the same answer). `failed`
/// set means the try failed but the plan was still read from the login (rule 1529): the limits and credits are empty
/// then, and the pacer waits as for that failure ([`Reading::wait_as`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClaudeReading {
    pub report: Report,
    /// The answer proves room in both limits ([`shows_room`]).
    pub room: bool,
    pub plan: Option<String>,
    pub credits: Option<String>,
    pub failed: Option<Failure>,
}

impl Reading for ClaudeReading {
    fn wait_as(&self) -> Option<Failure> {
        self.failed
    }
}

/// [`fetch_with`], also reading the plan from the credentials and the credits from the answer. The plan is read even
/// when the try fails (an expired token, a refusal, a busy or unreachable endpoint): a failure with a plan comes back
/// as a reading with `failed` set, so the plan never waits on the limits (rule 1529). A failure with no plan in the
/// login stays an error.
pub fn fetch_full_with(
    creds: Option<String>,
    now_unix: i64,
    get: impl FnOnce(&Token) -> Result<(u16, String), Failure>,
) -> Result<ClaudeReading, Failure> {
    let plan = creds.as_deref().and_then(plan_from);
    let mut credits = None;
    let mut room = false;
    let got = fetch_with(creds, now_unix, |t| {
        let got = get(t)?;
        if got.0 == 200 {
            credits = parse_credits(&got.1);
            room = shows_room(&got.1);
        }
        Ok(got)
    });
    match got {
        Ok(report) => Ok(ClaudeReading {
            report,
            room,
            plan,
            credits,
            failed: None,
        }),
        Err(f) if plan.is_some() => Ok(ClaudeReading {
            plan,
            failed: Some(f),
            ..ClaudeReading::default()
        }),
        Err(f) => Err(f),
    }
}

/// Renews the login of the Claude account in use when it has ended (rule 2216); the credentials as they are after it.
fn renewed(creds: Option<String>) -> Option<String> {
    use crate::claude_renew::{Job, Life, hold, life, renew};
    let now_ms = || unix_now() * 1000;
    let ended = (creds.as_deref()).is_some_and(|t| life(t, now_ms()) == Life::Ended);
    if !ended || crate::claude_keychain::USED {
        return creds;
    }
    // A switch moves the login: which folder it is in is looked up under the hold.
    let _one = hold();
    let home = flare_agent::resume::claude_home();
    if let Some(folder) = creds_file().and_then(|f| f.parent().map(PathBuf::from)) {
        let program = crate::accounts::program_here("claude", home.as_deref());
        let job = Job {
            program: program.as_deref(),
            folder: &folder,
            named: home.is_none_or(|h| h.join(".claude") != folder),
            work_dir: &crate::claude_renew::work_dir(),
            read: &read_creds,
        };
        renew(&job, &now_ms);
    }
    read_creds()
}

/// The real try with the plan and credits (the window's poller).
pub fn fetch_live_full(now_unix: i64) -> Result<ClaudeReading, Failure> {
    let creds = renewed(read_creds());
    let gone = login_gone(creds.as_deref(), creds_there);
    let got =
        only_a_gone_login_signs_out(fetch_full_with(creds, now_unix, |t| http_get(URL, t)), gone);
    with_display_plan(got, display_plan())
}

/// The plan's name as Claude Code shows it (`oauthAccount.planDisplayName` in the account's `.claude.json`), which
/// wins over the one made from the credentials (rule 1534).
pub fn display_plan() -> Option<String> {
    let home = flare_agent::resume::claude_home()?;
    let dir = crate::accounts::active_dir("claude");
    let env = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let (_, json) = crate::accounts::claude_paths(&home, dir.as_deref(), env.as_deref());
    // sync-ok: the account source's worker, never the UI thread
    let text = std::fs::read_to_string(json).ok()?;
    crate::accounts::claude_account_from(&text).plan
}

/// A reading with its plan named as Claude Code names it, when it says.
pub fn with_display_plan(
    got: Result<ClaudeReading, Failure>,
    display: Option<String>,
) -> Result<ClaudeReading, Failure> {
    match (got, display) {
        (Ok(mut r), Some(p)) if r.plan.is_some() => {
            r.plan = Some(p);
            Ok(r)
        }
        (got, _) => got,
    }
}

/// Whether the login is truly gone: no credentials text and no file (`file_there`), or a whole JSON with no token in
/// it. A file that could not be read or is half-written (Claude Code rewrites it on every token refresh) is not.
pub fn login_gone(creds: Option<&str>, file_there: impl FnOnce() -> bool) -> bool {
    match creds {
        None => !file_there(),
        Some(t) => serde_json::from_str::<Value>(t).is_ok(),
    }
}

/// A [`Failure::NoLogin`] while the login is not truly gone ([`login_gone`]) comes back as a failed reading with no
/// plan, so the foot still says why but the kept plan is not forgotten (rule 1529). Every other answer is as it is.
pub fn only_a_gone_login_signs_out(
    got: Result<ClaudeReading, Failure>,
    gone: bool,
) -> Result<ClaudeReading, Failure> {
    match got {
        Err(Failure::NoLogin) if !gone => Ok(ClaudeReading {
            failed: Some(Failure::NoLogin),
            ..ClaudeReading::default()
        }),
        got => got,
    }
}

/// Where a login's owner is asked (rule 1665): the same host, the profile of the token's account.
pub const PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";

/// The email in a profile answer (`account.email`), lower case.
pub fn profile_email_from(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let e = v.pointer("/account/email")?.as_str()?.trim();
    (!e.is_empty()).then(|| e.to_ascii_lowercase())
}

/// Whose a login is (rule 1665): one GET to [`PROFILE_URL`] with its access token, as [`http_get`] sends it. None when
/// the token is expired, refused or the call fails: the watch then touches nothing.
pub fn profile_email(creds: &str) -> Option<String> {
    let token = token_from(creds, unix_now().saturating_mul(1000)).ok()?;
    let got = http_get(PROFILE_URL, &token);
    drop(token);
    match got {
        Ok((200, body)) => profile_email_from(&body),
        _ => None,
    }
}

/// One usage reading with the login `creds` (rule 1666: an account not in use, read with its own parked login).
pub fn fetch_once(creds: String) -> Result<Report, Failure> {
    let now = unix_now();
    fetch_with(Some(creds), now, |t| http_get(URL, t))
}

/// One GET to `url` with the token in the Authorization header and nowhere else: no redirect is followed (the header
/// never goes to another host), 10 s for the whole request, at most 256 KiB read. An error is never formatted (ureq's
/// own logs leave the Authorization header out; `main` keeps `ureq_proto`, which can trace raw bytes, at info).
fn http_get(url: &str, token: &Token) -> Result<(u16, String), Failure> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .into();
    let mut resp = agent
        .get(url)
        .header("authorization", format!("Bearer {}", token.0))
        .header("anthropic-beta", BETA)
        .header("accept", "application/json")
        .call()
        .map_err(|_| Failure::Network)?;
    let status = resp.status().as_u16(); // sync-ok: reads the answer's status code, no process
    if status != 200 {
        return Ok((status, String::new()));
    }
    let body = resp
        .body_mut()
        .with_config()
        .limit(BODY_MAX)
        .read_to_string() // sync-ok: a worker thread, bounded by TIMEOUT and BODY_MAX
        .map_err(|_| Failure::Network)?;
    Ok((status, body))
}

/// Whether a log record is one of `ureq_proto`'s below info: its traces dump the raw request bytes, the Authorization
/// header included. A prefix match, so no `RUST_LOG` directive (`ureq_proto::util=trace`, `ureq_proto::u=trace`) gets
/// one through.
pub fn raw_http_record(target: &str, level: log::Level) -> bool {
    target.starts_with("ureq_proto") && level > log::Level::Info
}

/// The app's logger with [`raw_http_record`]s dropped (rule 1409); `main` installs it around `env_logger`.
pub struct NoRawHttpLog<L>(pub L);

impl<L: log::Log> log::Log for NoRawHttpLog<L> {
    fn enabled(&self, m: &log::Metadata<'_>) -> bool {
        !raw_http_record(m.target(), m.level()) && self.0.enabled(m)
    }

    fn log(&self, r: &log::Record<'_>) {
        if !raw_http_record(r.target(), r.level()) {
            self.0.log(r);
        }
    }

    fn flush(&self) {
        self.0.flush();
    }
}

/// When to try next, on a monotonic clock in seconds. Kept by the owner and shared with each worker it starts, so a
/// stop and a start never break the floor or a backoff (rule 1410).
#[derive(Debug)]
pub struct Pacer {
    last_try: Option<i64>,
    next: i64,
    wait: Wait,
    stamp: Option<SystemTime>,
    /// The normal pace (Claude and Codex 2 minutes, agy 5).
    every: i64,
}

impl Default for Pacer {
    fn default() -> Self {
        Self::every(EVERY_S)
    }
}

impl Pacer {
    /// A pacer with its own normal pace (the floor and the backoffs are the same for every AI).
    pub fn every(every: i64) -> Self {
        Self {
            last_try: None,
            next: 0,
            wait: Wait::Normal,
            stamp: None,
            every,
        }
    }

    /// The switch went on, the card appeared or the popover asked: try at once, unless a backoff holds. The floor
    /// always holds.
    pub fn now_please(&mut self, now: i64) {
        if self.wait == Wait::Normal {
            self.next = self.next.min(now);
        }
    }

    /// Whether a try may go at `now`; `stamp` is the credentials file's time now. While waiting for a new login, a
    /// change of that time makes it due (after the floor).
    pub fn due(&self, now: i64, stamp: Option<SystemTime>) -> bool {
        let floor = self.last_try.is_none_or(|t| now - t >= FLOOR_S);
        let login_changed = self.wait == Wait::Login && stamp.is_some() && stamp != self.stamp;
        floor && (now >= self.next || login_changed)
    }

    /// A try starts at `now` (claimed before the request, so another worker waits out the floor).
    pub fn claim(&mut self, now: i64, stamp: Option<SystemTime>) {
        self.last_try = Some(now);
        self.stamp = stamp;
    }

    /// A try ended at `now`: the next one per the outcome.
    pub fn tried(&mut self, now: i64, outcome: Result<(), Failure>) {
        let wait = outcome.err().map_or(Wait::Normal, Failure::wait);
        self.wait = wait;
        self.next = now
            + match wait {
                // No connection: also at the slow pace it is tried again soon.
                Wait::Normal if outcome.is_err() => self.every.min(EVERY_S),
                Wait::Normal => self.every,
                Wait::Busy => BUSY_S,
                Wait::Login => LOGIN_S,
            };
    }

    /// The normal pace is `every` from now on. A faster one never puts off a try that was already sooner; a back-off
    /// stands.
    pub fn set_every(&mut self, every: i64) {
        if every == self.every {
            return;
        }
        let faster = every < self.every;
        self.every = every;
        if self.wait == Wait::Normal
            && let Some(t) = self.last_try
        {
            let next = t + every;
            self.next = if faster { self.next.min(next) } else { next };
        }
    }

    /// The last try began `secs` ago or longer, or there was none.
    pub fn quiet_for(&self, now: i64, secs: i64) -> bool {
        self.last_try.is_none_or(|t| now - t >= secs)
    }

    /// The earliest the next try can go (the floor included).
    pub fn next_at(&self) -> i64 {
        self.last_try
            .map_or(self.next, |t| self.next.max(t + FLOOR_S))
    }

    /// The pace as of `now`, to go on with on another clock ([`Pacer::from_held`]).
    pub fn held(&self, now: i64) -> Held {
        Held {
            asked_ago: self.last_try.map(|t| (now - t).max(0)),
            next_in: (self.next - now).max(0),
            wait: self.wait,
        }
    }

    /// A pacer that goes on where `h` was, `now` on its own clock. The login's time at the last try is not known here,
    /// so a wait for a new login ends after the floor once its file's time is seen.
    pub fn from_held(h: Held, now: i64, every: i64) -> Self {
        Self {
            last_try: h.asked_ago.map(|ago| now - ago),
            next: now + h.next_in,
            wait: h.wait,
            stamp: None,
            every,
        }
    }
}

/// One account's pace (rule 1410), free of any clock: a switch of the account in use hands it from the source that
/// asked the account to the one that asks it from then on.
#[derive(Clone, Copy, Debug)]
pub struct Held {
    asked_ago: Option<i64>,
    next_in: i64,
    wait: Wait,
}

impl Held {
    /// How many seconds ago the last try began.
    pub fn asked_ago(&self) -> Option<i64> {
        self.asked_ago
    }
}

#[cfg(test)]
impl<R: Reading> ApiPoller<R> {
    /// The normal pace now, in seconds.
    pub fn pace(&self) -> i64 {
        lock(&self.pacer).every
    }
}

#[cfg(test)]
impl Held {
    /// A try that worked `ago` seconds ago.
    pub fn asked(ago: i64) -> Held {
        let mut p = Pacer::default();
        p.claim(0, None);
        p.tried(0, Ok(()));
        p.held(ago)
    }

    /// The seconds until the next try.
    pub fn next_in(&self) -> i64 {
        self.next_in
    }
}

/// What a try gives: Claude's [`Report`], or a Codex or agy reading. A reading may still ask the pacer to wait like a
/// failure (Codex's jsonl fallback after an expired login waits for a new login).
pub trait Reading: Clone + Send + 'static {
    fn wait_as(&self) -> Option<Failure> {
        None
    }
}

impl Reading for Report {}

/// One try's result for the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ApiAnswer<R = Report> {
    /// The poller's account number when its worker started ([`ApiPoller::account`]): another one is an old account's.
    pub account: u64,
    /// When it came (Unix seconds).
    pub at_unix: i64,
    pub result: Result<R, Failure>,
    /// The earliest next try (Unix seconds), for "trying again at 14:20".
    pub retry_unix: i64,
}

/// A try: the Unix time in, the reading or why not out.
pub type Fetch<R = Report> = Arc<dyn Fn(i64) -> Result<R, Failure> + Send + Sync>;
/// The credentials file's time now.
pub type Stamp = Arc<dyn Fn() -> Option<SystemTime> + Send + Sync>;
/// Where answers go (the window's message queue).
pub type PostAnswer<R = Report> = Arc<dyn Fn(ApiAnswer<R>) + Send + Sync>;

fn lock(p: &Mutex<Pacer>) -> MutexGuard<'_, Pacer> {
    p.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The worker, started and stopped by the window like the PC sampler. Under `cfg(test)` no thread is started unless a
/// test asks for one with its own fetcher ([`ApiPoller::with`]); no test ever reaches the network.
pub struct ApiPoller<R: Reading = Report> {
    post: PostAnswer<R>,
    fetch: Fetch<R>,
    stamp: Stamp,
    pacer: Arc<Mutex<Pacer>>,
    /// Counts the changes of the account in use, so an answer that was under way at one is told from the new account's.
    account: u64,
    epoch: Instant,
    wake: Option<mpsc::Sender<()>>,
    running: bool,
    threads: bool,
}

impl ApiPoller<ClaudeReading> {
    /// The real poller for Claude (no thread under `cfg(test)`).
    pub fn new(post: PostAnswer<ClaudeReading>) -> Self {
        Self::with(
            post,
            Arc::new(fetch_live_full),
            Arc::new(creds_stamp),
            !cfg!(test),
        )
    }
}

impl<R: Reading> ApiPoller<R> {
    /// A poller over `fetch` and `stamp`; `threads` false starts no thread at all.
    pub fn with(post: PostAnswer<R>, fetch: Fetch<R>, stamp: Stamp, threads: bool) -> Self {
        Self::paced(post, fetch, stamp, threads, EVERY_S)
    }

    /// [`ApiPoller::with`] at its own normal pace.
    pub fn paced(
        post: PostAnswer<R>,
        fetch: Fetch<R>,
        stamp: Stamp,
        threads: bool,
        every: i64,
    ) -> Self {
        Self {
            post,
            fetch,
            stamp,
            pacer: Arc::new(Mutex::new(Pacer::every(every))),
            account: 0,
            epoch: Instant::now(),
            wake: None,
            running: false,
            threads,
        }
    }

    /// Whether the window wants readings now.
    pub fn running(&self) -> bool {
        self.running
    }

    /// The number answers for the account in use carry (rule 1536).
    pub fn account(&self) -> u64 {
        self.account
    }

    fn now(&self) -> i64 {
        self.epoch.elapsed().as_secs() as i64
    }

    /// Starts the worker (it tries at once, unless the floor or a backoff says wait) or stops it. A second call with
    /// the same value is a no-op.
    pub fn set_running(&mut self, on: bool) {
        self.set_running_then(on, true);
    }

    /// [`ApiPoller::set_running`]; `at_once` false keeps the pace already planned (agy: a fresh reading is not asked
    /// again when its tab is selected).
    pub fn set_running_then(&mut self, on: bool, at_once: bool) {
        if on == self.running {
            return;
        }
        self.running = on;
        if !on {
            // Dropping the sender wakes the worker out of its wait: it ends (one in a request ends after it).
            self.wake = None;
            return;
        }
        if at_once {
            lock(&self.pacer).now_please(self.now());
        }
        if !self.threads {
            return;
        }
        let (tx, rx) = mpsc::channel::<()>();
        self.wake = Some(tx);
        let pacer = Arc::clone(&self.pacer);
        let fetch = Arc::clone(&self.fetch);
        let stamp = Arc::clone(&self.stamp);
        let post = Arc::clone(&self.post);
        let (epoch, account) = (self.epoch, self.account);
        let spawned = std::thread::Builder::new()
            .name("flare-usage-api".into())
            .spawn(move || work(&rx, &pacer, epoch, &fetch, &stamp, &post, account));
        if let Err(e) = spawned {
            log::warn!("the quick view's account source did not start: {e}");
            self.wake = None;
        }
    }

    /// The normal pace from now on ([`Pacer::set_every`]).
    pub fn set_every(&mut self, every: i64) {
        {
            let mut p = lock(&self.pacer);
            if p.every == every {
                return;
            }
            p.set_every(every);
        }
        if let Some(tx) = &self.wake {
            let _ = tx.send(());
        }
    }

    /// The pace of the account in use now.
    pub fn held(&self) -> Held {
        lock(&self.pacer).held(self.now())
    }

    /// In how many seconds the next try can go; None when it does not run.
    pub fn next_in(&self) -> Option<i64> {
        self.running
            .then(|| (lock(&self.pacer).next_at() - self.now()).max(0))
    }

    /// [`ApiPoller::fresh_account_held`] for an account nothing is known of.
    #[cfg(test)]
    pub fn fresh_account(&mut self) {
        self.fresh_account_held(None);
    }

    /// The account in use changed (rule 1536): the backoff and the floor of the old account hold no more, and a
    /// running worker tries the new one at once, or when `held`, the new account's own pace so far, allows. A try
    /// still under way keeps the old pacer and answers under the old number.
    pub fn fresh_account_held(&mut self, held: Option<Held>) {
        self.account += 1;
        let every = lock(&self.pacer).every;
        let now = self.now();
        let pacer = held.map_or_else(|| Pacer::every(every), |h| Pacer::from_held(h, now, every));
        self.pacer = Arc::new(Mutex::new(pacer));
        if self.running {
            self.set_running(false);
            self.set_running(true);
        }
    }

    /// Another source's try of the account in use, under way when the account came into use, has ended: its pace `h`
    /// holds here too (rule 1410). False, and nothing changes, when this source has tried since.
    pub fn take_held(&self, h: Held) -> bool {
        let now = self.now();
        let mut p = lock(&self.pacer);
        // Two tries are at least the floor apart; the two clocks' whole seconds may differ by one.
        let since = p
            .held(now)
            .asked_ago
            .is_some_and(|own| h.asked_ago.is_none_or(|ago| own + FLOOR_S / 2 < ago));
        if !since {
            *p = Pacer::from_held(h, now, p.every);
        }
        !since
    }

    /// The popover opened on an old reading: try now if the floor and any backoff allow.
    pub fn poke(&mut self) {
        if !self.running {
            return;
        }
        lock(&self.pacer).now_please(self.now());
        if let Some(tx) = &self.wake {
            let _ = tx.send(());
        }
    }
}

impl<R: Reading> Drop for ApiPoller<R> {
    fn drop(&mut self) {
        self.wake = None;
    }
}

fn work<R: Reading>(
    rx: &mpsc::Receiver<()>,
    pacer: &Mutex<Pacer>,
    epoch: Instant,
    fetch: &Fetch<R>,
    stamp: &Stamp,
    post: &PostAnswer<R>,
    account: u64,
) {
    let secs = || epoch.elapsed().as_secs() as i64;
    loop {
        let now = secs();
        let st = stamp();
        let go = {
            let mut p = lock(pacer);
            let due = p.due(now, st);
            if due {
                p.claim(now, st);
            }
            due
        };
        if go {
            let result = fetch(unix_now());
            let after = {
                let mut p = lock(pacer);
                let end = secs();
                let outcome = match &result {
                    Ok(r) => r.wait_as().map_or(Ok(()), Err),
                    Err(f) => Err(*f),
                };
                p.tried(end, outcome);
                p.next_at() - end
            };
            let at = unix_now();
            post(ApiAnswer {
                account,
                at_unix: at,
                result,
                retry_unix: at + after,
            });
        }
        let wait = (lock(pacer).next_at() - secs()).clamp(1, LOOK_EVERY_S);
        // sync-ok: the usage worker's own wait
        match rx.recv_timeout(Duration::from_secs(wait as u64)) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// 2026-11-30 12:00 UTC, the day the fixture was taken.
    const NOW: i64 = 1_796_040_000;
    /// The fixture's `seven_day.resets_at`, 2026-12-06T01:00:00.290247+00:00 (`date -u -d ... +%s`).
    const WEEKLY_RESET: i64 = 1_796_518_800;
    const SAMPLE: &str = include_str!("../tests/fixtures/usage_api_sample.json");
    const SECRET: &str = "sk-ant-oat01-SECRET-never-shown";

    fn creds(expires_ms: i64) -> String {
        format!(
            r#"{{"claudeAiOauth":{{"accessToken":"{SECRET}","refreshToken":"sk-ant-ort01-REFRESH","expiresAt":{expires_ms},"scopes":["user:inference"]}}}}"#
        )
    }

    #[test]
    fn the_fixture_reads_weekly_5_and_its_reset_in_unix_seconds() {
        let r = parse_usage(SAMPLE, NOW).expect("the fixture parses");
        assert_eq!(
            r.weekly,
            Some(Limit {
                used: 5.0,
                resets_at: WEEKLY_RESET
            })
        );
        assert_eq!(r.five_hour, None, "null in the fixture");
    }

    /// Rule 1419: the Fable limit is the `weekly_scoped` entry named Fable in `limits` (a raw body taken
    /// 2026-12-01; its resets are 2026-12-06T01:00:00Z, so the same `WEEKLY_RESET`).
    #[test]
    fn the_fable_fixture_reads_the_fable_limit_from_limits() {
        let r = parse_usage(include_str!("../tests/fixtures/usage_api_fable.json"), NOW).unwrap();
        assert_eq!(
            r.models,
            Some(vec![ModelLimit {
                name: "Fable".into(),
                limit: Some(Limit {
                    used: 16.0,
                    resets_at: WEEKLY_RESET
                })
            }])
        );
        assert_eq!(r.weekly.map(|l| l.used), Some(24.0));
        assert_eq!(
            parse_usage(SAMPLE, NOW).unwrap().models,
            Some(Vec::new()),
            "no model entry reads as none"
        );
    }

    /// The models an answer with these `limits` names, each with its percent.
    fn models_of(limits: Value) -> Option<Vec<(String, Option<f32>)>> {
        let body = serde_json::json!({"seven_day": null, "limits": limits}).to_string();
        let models = parse_usage(&body, NOW).unwrap().models?;
        Some(
            models
                .into_iter()
                .map(|m| (m.name, m.limit.map(|l| l.used)))
                .collect(),
        )
    }

    /// One `weekly_scoped` entry of `limits` for the model `name`.
    fn scoped(name: &str, percent: Value) -> Value {
        serde_json::json!({"kind": "weekly_scoped", "percent": percent, "resets_at": "2026-12-06T01:00:00Z",
            "scope": {"model": {"display_name": name}}, "is_active": false})
    }

    #[test]
    fn only_weekly_scoped_entries_with_a_model_are_model_limits() {
        use serde_json::json;
        let one = |name: &str, used: Option<f32>| Some(vec![(name.to_string(), used)]);
        assert_eq!(
            models_of(json!([scoped("Opus", json!(40))])),
            one("Opus", Some(40.0))
        );
        let mut all = scoped("Opus", json!(40));
        all["kind"] = json!("weekly_all");
        let mut no_model = scoped("Opus", json!(40));
        no_model["scope"]["model"] = Value::Null;
        let nothing = json!([
            all,
            no_model,
            scoped("", json!(40)),
            scoped("\u{200b} ", json!(40)),
            7
        ]);
        assert_eq!(models_of(nothing), Some(Vec::new()));
        // Bad numbers still name the model; its last reading is kept by the window (rule 1411).
        let mut far = scoped("Opus", json!(40));
        far["resets_at"] = json!("2027-01-30T14:00:00Z");
        for bad in [
            scoped("Opus", json!("40")),
            scoped("Opus", Value::Null),
            far,
        ] {
            assert_eq!(models_of(json!([bad])), one("Opus", None), "{bad}");
        }
        assert_eq!(models_of(json!("no")), None, "not a list: not said");
        assert_eq!(models_of(Value::Null), None);
    }

    /// Rule 1419: every model is read, in the answer's order, under a clean name; one named twice is one; a long list
    /// is cut, but never Fable.
    #[test]
    fn every_model_in_the_answer_is_read_and_fable_survives_the_cap() {
        use serde_json::json;
        let t = |n: &str, used: Option<f32>| (n.to_string(), used);
        assert_eq!(
            models_of(json!([
                scoped("Op\u{200b}us\n5", Value::Null),
                scoped("Fable", json!(16)),
                scoped("OPUS 5", json!(30)),
                scoped("opus 5", json!(99)),
            ])),
            Some(vec![t("Opus 5", Some(30.0)), t("Fable", Some(16.0))])
        );
        let mut many: Vec<Value> = (0..20)
            .map(|i| scoped(&format!("Model {i}"), json!(i)))
            .collect();
        many.push(scoped("Fable", json!(16)));
        let got = models_of(Value::Array(many)).unwrap();
        assert_eq!(got.len(), MODELS_MAX + 1);
        assert_eq!(got[0], t("Model 0", Some(0.0)));
        assert_eq!(got[MODELS_MAX - 1], t("Model 7", Some(7.0)));
        assert_eq!(got[MODELS_MAX], t("Fable", Some(16.0)));
        let long = models_of(json!([scoped(&"x".repeat(500), json!(1))])).unwrap();
        assert_eq!(long[0].0, format!("{}...", "x".repeat(MODEL_NAME_MAX)));
    }

    #[test]
    fn nulls_bad_fields_and_far_resets_read_as_none() {
        let r = parse_usage(r#"{"five_hour":null,"seven_day":null}"#, NOW).unwrap();
        assert_eq!(r, Report::default());
        let at = "2026-11-30T14:00:00Z";
        for bad in [
            format!(r#"{{"five_hour":{{"utilization":"5","resets_at":"{at}"}}}}"#),
            r#"{"five_hour":{"utilization":5}}"#.to_string(),
            r#"{"five_hour":{"utilization":5,"resets_at":"tomorrow"}}"#.to_string(),
            r#"{"five_hour":{"utilization":5,"resets_at":1796047200}}"#.to_string(),
            r#"{"five_hour":{"utilization":5,"resets_at":"2027-01-30T14:00:00Z"}}"#.to_string(),
            r#"{"five_hour":[],"seven_day":7}"#.to_string(),
        ] {
            assert_eq!(parse_usage(&bad, NOW), Ok(Report::default()), "{bad}");
        }
        let r = parse_usage(
            &format!(r#"{{"five_hour":{{"utilization":130.5,"resets_at":"{at}"}}}}"#),
            NOW,
        )
        .unwrap();
        assert_eq!(r.five_hour.map(|l| l.used), Some(100.0), "clamped");
        assert_eq!(r.five_hour.map(|l| l.resets_at), Some(NOW + 7200));
    }

    #[test]
    fn garbage_is_an_unexpected_answer() {
        for bad in [
            "",
            "not json",
            "[]",
            "null",
            "{}",
            r#"{"limits":[]}"#,
            "<html>",
        ] {
            assert_eq!(parse_usage(bad, NOW), Err(Failure::Unexpected), "{bad}");
        }
    }

    #[test]
    fn iso_times_read_with_their_zone() {
        assert_eq!(iso_unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            iso_unix("2026-12-06T01:00:00.290247+00:00"),
            Some(WEEKLY_RESET)
        );
        assert_eq!(iso_unix("2026-12-06T03:00:00+02:00"), Some(WEEKLY_RESET));
        assert_eq!(iso_unix("2026-12-05T20:30:00-04:30"), Some(WEEKLY_RESET));
        assert_eq!(iso_unix("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        for bad in [
            "",
            "2026-12-06",
            "2026-12-06T01:00:00",
            "2026-13-06T01:00:00Z",
            "2026-12-06T01:00:00.+00:00",
            "2026-12-06T01:00:00+0000",
            "2026/12/06T01:00:00Z",
            "2026-12-06T01:00:00Zjunk",
            "２026-12-06T01:00:00Z",
        ] {
            assert_eq!(iso_unix(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_token_is_read_unless_missing_or_expired() {
        let t = token_from(&creds((NOW + 3600) * 1000), NOW * 1000).expect("a live token");
        assert_eq!(t.0, SECRET);
        assert_eq!(
            token_from(&creds(NOW * 1000), NOW * 1000).err(),
            Some(Failure::Expired)
        );
        for bad in [
            "",
            "{",
            "{}",
            r#"{"claudeAiOauth":{}}"#,
            r#"{"claudeAiOauth":{"accessToken":""}}"#,
            r#"{"claudeAiOauth":{"accessToken":5}}"#,
        ] {
            assert_eq!(
                token_from(bad, NOW * 1000).err(),
                Some(Failure::NoLogin),
                "{bad}"
            );
        }
        // No expiresAt: the token is sent and the answer decides.
        assert!(
            token_from(
                &format!(r#"{{"claudeAiOauth":{{"accessToken":"{SECRET}"}}}}"#),
                0
            )
            .is_ok()
        );
    }

    #[test]
    fn an_expired_or_missing_login_makes_no_call() {
        let called = std::cell::Cell::new(false);
        let get = |_: &Token| -> Result<(u16, String), Failure> {
            called.set(true);
            Ok((200, SAMPLE.to_string()))
        };
        assert_eq!(
            fetch_with(Some(creds(NOW * 1000 - 1)), NOW, get),
            Err(Failure::Expired)
        );
        assert_eq!(fetch_with(None, NOW, get), Err(Failure::NoLogin));
        assert!(!called.get(), "no request without a live token");
        assert!(fetch_with(Some(creds((NOW + 60) * 1000)), NOW, get).is_ok());
        assert!(called.get());
    }

    #[test]
    fn each_status_means_its_failure() {
        assert!(answer(200, SAMPLE, NOW).is_ok());
        assert_eq!(answer(200, "oops", NOW), Err(Failure::Unexpected));
        assert_eq!(answer(401, "", NOW), Err(Failure::Refused));
        assert_eq!(answer(403, "", NOW), Err(Failure::Refused));
        assert_eq!(answer(429, "", NOW), Err(Failure::Busy));
        assert_eq!(answer(503, "", NOW), Err(Failure::Busy));
        assert_eq!(answer(404, "", NOW), Err(Failure::Unexpected));
        assert_eq!(answer(302, "", NOW), Err(Failure::Unexpected));
    }

    /// Rule 1409: the token shows in no `Debug`, no failure, no answer and no error string.
    #[test]
    fn the_token_never_appears_in_any_debug_or_error() {
        let t = token_from(&creds((NOW + 3600) * 1000), NOW * 1000).unwrap();
        let mut seen = vec![format!("{t:?}")];
        for status in [200, 401, 403, 429, 500, 404] {
            let r = fetch_with(Some(creds((NOW + 3600) * 1000)), NOW, |_| {
                Ok((status, format!("{{\"echo\":\"{SECRET}\"}}")))
            });
            seen.push(format!("{r:?}"));
            seen.push(format!(
                "{:?}",
                ApiAnswer {
                    account: 0,
                    at_unix: NOW,
                    result: r,
                    retry_unix: NOW
                }
            ));
        }
        for creds_text in [creds(0), "{\"claudeAiOauth\":".to_string() + SECRET] {
            seen.push(format!(
                "{:?}",
                fetch_with(Some(creds_text), NOW, |_| Err(Failure::Network))
            ));
        }
        seen.push(format!("{:?}", Pacer::default()));
        for s in &seen {
            assert!(!s.contains("SECRET") && !s.contains("REFRESH"), "{s}");
        }
    }

    /// Rule 1409: `ureq_proto`'s debug and trace records never reach the app's logger, whatever its filter, and the
    /// app installs the wrapper.
    #[test]
    fn raw_http_traces_never_reach_the_log() {
        use log::Log;
        struct Keep(Mutex<Vec<String>>);
        impl log::Log for Keep {
            fn enabled(&self, _: &log::Metadata<'_>) -> bool {
                true
            }
            fn log(&self, r: &log::Record<'_>) {
                self.0
                    .lock()
                    .unwrap()
                    .push(format!("{} {}", r.target(), r.args()));
            }
            fn flush(&self) {}
        }
        let l = NoRawHttpLog(Keep(Mutex::new(Vec::new())));
        for (target, level) in [
            ("ureq_proto::util", log::Level::Trace),
            ("ureq_proto::client", log::Level::Debug),
            ("ureq_proto", log::Level::Trace),
            ("ureq::run", log::Level::Debug),
            ("ureq_proto::client", log::Level::Warn),
            ("flare::usage_api", log::Level::Trace),
        ] {
            let meta = log::Metadata::builder().target(target).level(level).build();
            assert_eq!(
                l.enabled(&meta),
                !raw_http_record(target, level),
                "{target}"
            );
            l.log(
                &log::Record::builder()
                    .target(target)
                    .level(level)
                    .args(format_args!("{SECRET}"))
                    .build(),
            );
        }
        let kept = l.0.0.lock().unwrap().clone();
        assert_eq!(kept.len(), 3, "{kept:?}");
        assert!(
            kept.iter()
                .all(|k| !k.starts_with("ureq_proto ") && !k.starts_with("ureq_proto::util"))
        );
        let main = include_str!("main.rs");
        assert!(
            main.contains("usage_api::NoRawHttpLog(logger)"),
            "main installs the wrapper"
        );
    }

    /// The request a loopback server sees: the token only in the Authorization header, the beta header, no redirect
    /// followed, and a 429 read as a status (not an error).
    #[test]
    fn the_request_carries_the_token_only_in_its_header() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let serve = |reply: &'static str| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let h = std::thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut buf = vec![0u8; 8192];
                let mut got = Vec::new();
                while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = s.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&buf[..n]);
                }
                s.write_all(reply.as_bytes()).unwrap();
                String::from_utf8_lossy(&got).to_string()
            });
            (format!("http://127.0.0.1:{port}/api/oauth/usage"), h)
        };
        let token = Token(SECRET.to_string());
        let body = SAMPLE.trim();
        let ok: &'static str = Box::leak(
            format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .into_boxed_str(),
        );
        let (url, h) = serve(ok);
        let (status, got) = http_get(&url, &token).expect("an answer");
        assert_eq!(status, 200);
        assert_eq!(
            answer(status, &got, NOW).unwrap().weekly.map(|l| l.used),
            Some(5.0)
        );
        let req = h.join().unwrap().to_ascii_lowercase();
        let first = req.lines().next().unwrap().to_string();
        assert_eq!(first, "get /api/oauth/usage http/1.1");
        assert!(req.contains(&format!(
            "authorization: bearer {}",
            SECRET.to_ascii_lowercase()
        )));
        assert!(req.contains("anthropic-beta: oauth-2025-04-20"));
        assert_eq!(
            req.matches(&SECRET.to_ascii_lowercase()).count(),
            1,
            "once, in the header"
        );

        let (url, h) = serve(
            "HTTP/1.1 429 Too Many Requests\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
        );
        assert_eq!(http_get(&url, &token).map(|(s, _)| s), Ok(429));
        h.join().unwrap();
        let (url, h) = serve(
            "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:9/steal\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
        );
        let r = http_get(&url, &token).map(|(s, _)| s);
        assert!(
            matches!(r, Ok(302) | Err(Failure::Network)),
            "not followed: {r:?}"
        );
        h.join().unwrap();
    }

    /// Rule 1410: the pace after each outcome, the 60 s floor, and a new login cutting the wait short.
    /// Rule 2217.
    #[test]
    fn a_pace_can_change_and_a_faster_one_never_waits_longer() {
        let mut p = Pacer::default();
        p.set_every(BACKGROUND_S);
        assert!(p.due(0, None), "at once the first time, whatever the pace");
        p.claim(0, None);
        p.tried(1, Ok(()));
        assert_eq!(p.next_at(), 1 + BACKGROUND_S);
        assert!(!p.quiet_for(BACKGROUND_S - 1, BACKGROUND_S));
        assert!(p.quiet_for(BACKGROUND_S, BACKGROUND_S));
        p.set_every(EVERY_S);
        assert_eq!(p.next_at(), EVERY_S);
        p.set_every(BACKGROUND_S);
        assert_eq!(p.next_at(), BACKGROUND_S);
        // Asked for by hand, then on screen: it stays as soon as the floor allows.
        p.now_please(5);
        p.set_every(EVERY_S);
        assert_eq!(p.next_at(), FLOOR_S);
        // No connection (a PC that just woke): tried again soon, whatever the pace.
        p.set_every(BACKGROUND_S);
        p.claim(100, None);
        p.tried(100, Err(Failure::Network));
        assert_eq!(p.next_at(), 100 + EVERY_S);
        p.set_every(EVERY_S);
        // A back-off is the account's own wish: no pace shortens it.
        p.claim(200, None);
        p.tried(200, Err(Failure::Busy));
        p.set_every(BACKGROUND_S);
        p.set_every(EVERY_S);
        assert_eq!(p.next_at(), 200 + BUSY_S);
    }

    #[test]
    fn the_backoff_timings() {
        let mut p = Pacer::default();
        assert!(p.due(0, None), "at once the first time");
        p.claim(0, None);
        p.tried(1, Ok(()));
        assert_eq!(p.next_at(), 1 + EVERY_S);
        assert!(!p.due(100, None) && p.due(121, None));
        // The popover asks: the floor holds.
        p.now_please(30);
        assert!(!p.due(59, None), "never within 60 s");
        assert!(p.due(60, None));
        p.claim(60, None);
        p.tried(61, Err(Failure::Busy));
        assert_eq!(p.next_at(), 61 + BUSY_S);
        p.now_please(200);
        assert!(!p.due(200, None), "a backoff holds against the popover");
        assert!(p.due(661, None));
        p.claim(661, None);
        p.tried(661, Err(Failure::Network));
        assert_eq!(
            p.next_at(),
            661 + EVERY_S,
            "a network error waits a normal tick"
        );
        p.claim(781, None);
        p.tried(781, Err(Failure::Unexpected));
        assert_eq!(p.next_at(), 781 + BUSY_S);
        // A login problem: 5 minutes, or the credentials changing (after the floor).
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        let t1 = t0 + Duration::from_secs(1);
        for f in [Failure::NoLogin, Failure::Expired, Failure::Refused] {
            let mut p = Pacer::default();
            p.claim(0, Some(t0));
            p.tried(0, Err(f));
            assert_eq!(p.next_at(), LOGIN_S, "{f:?}");
            assert!(!p.due(100, Some(t0)), "{f:?}: the same login");
            assert!(
                !p.due(30, Some(t1)),
                "{f:?}: a new login, but within the floor"
            );
            assert!(p.due(61, Some(t1)), "{f:?}: a new login");
            assert!(p.due(LOGIN_S, Some(t0)), "{f:?}: 5 minutes");
        }
        // No credentials file at the try, one later: that is a change too.
        let mut p = Pacer::default();
        p.claim(0, None);
        p.tried(0, Err(Failure::NoLogin));
        assert!(!p.due(90, None));
        assert!(p.due(90, Some(t0)));
    }

    /// Rule 1410: an account's floor and back-off go with it to another source, whatever that source's clock reads.
    #[test]
    fn a_held_pace_keeps_its_floor_and_back_off_on_another_clock() {
        // Asked at 1000, handed over at 1020 to a clock that reads 5.
        let mut p = Pacer::default();
        p.claim(1_000, None);
        p.tried(1_001, Ok(()));
        let mut q = Pacer::from_held(p.held(1_020), 5, EVERY_S);
        q.now_please(5);
        assert!(!q.due(44, None), "39 more seconds of the floor");
        assert!(q.due(45, None));
        // A busy account stays left alone, even when asked for.
        p.claim(1_100, None);
        p.tried(1_100, Err(Failure::Busy));
        let mut q = Pacer::from_held(p.held(1_200), 5, EVERY_S);
        q.now_please(5);
        assert!(!q.due(5 + BUSY_S - 101, None));
        assert!(q.due(5 + BUSY_S - 100, None));
        // A login problem: 5 minutes, or the floor once its file is seen.
        let mut p = Pacer::default();
        p.claim(0, None);
        p.tried(0, Err(Failure::Expired));
        let q = Pacer::from_held(p.held(10), 0, EVERY_S);
        let file = Some(SystemTime::UNIX_EPOCH);
        assert!(!q.due(49, file) && q.due(50, file));
        assert!(!q.due(50, None) && q.due(LOGIN_S - 10, None));
        // Never asked: at once.
        assert!(Pacer::from_held(Pacer::default().held(500), 5, EVERY_S).due(5, None));
        // A source takes the pace over and gives it back.
        let (mut api, _, _) = counting(false);
        let mut p = Pacer::default();
        p.claim(0, None);
        p.tried(0, Err(Failure::Busy));
        api.set_running(true);
        api.fresh_account_held(Some(p.held(0)));
        assert!(api.held().asked_ago.is_some() && api.held().wait == Wait::Busy);
        api.fresh_account_held(None);
        assert_eq!((api.held().asked_ago, api.held().next_in), (None, 0));
    }

    /// Rule 1410: the pace of a try that ended after the switch holds for the source, unless it tried since.
    #[test]
    fn a_pace_that_comes_late_holds_unless_the_source_tried_since() {
        let (mut api, _, _) = counting(false);
        let mut p = Pacer::default();
        p.claim(100, None);
        api.fresh_account_held(Some(p.held(101)));
        assert!(api.held().wait == Wait::Normal);
        let account = api.account();
        p.tried(102, Err(Failure::Busy));
        assert!(api.take_held(p.held(102)));
        let h = api.held();
        assert!(h.wait == Wait::Busy && h.next_in > BUSY_S - 5);
        assert_eq!(api.account(), account, "the same account goes on");
        let mut old = Pacer::default();
        old.claim(0, None);
        old.tried(0, Ok(()));
        assert!(!api.take_held(old.held(90)));
        assert!(api.held().wait == Wait::Busy);
    }

    fn counting(threads: bool) -> (ApiPoller, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let answers = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        let a = Arc::clone(&answers);
        let poller = ApiPoller::with(
            Arc::new(move |_| {
                a.fetch_add(1, Ordering::SeqCst);
            }),
            Arc::new(move |_| {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(Report::default())
            }),
            Arc::new(|| None),
            threads,
        );
        (poller, calls, answers)
    }

    fn wait_for(n: &AtomicUsize, want: usize) {
        let until = Instant::now() + Duration::from_secs(5);
        while n.load(Ordering::SeqCst) < want && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Rule 1408: off means no worker and no try; on tries at once; a stop and a start within the floor make no
    /// second try (rule 1410).
    #[test]
    fn off_means_no_worker_and_a_restart_keeps_the_floor() {
        let (mut p, calls, answers) = counting(true);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(calls.load(Ordering::SeqCst), 0, "never switched on: no try");
        assert!(!p.running() && p.wake.is_none(), "no worker");
        p.set_running(true);
        wait_for(&answers, 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "at once when switched on");
        for _ in 0..2 {
            p.set_running(false);
            assert!(p.wake.is_none());
            p.set_running(true);
            p.poke();
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "hidden and shown twice: still one try"
        );
        p.set_running(false);
        // The default poller under test starts no thread at all.
        let (mut q, calls, _) = counting(false);
        q.set_running(true);
        q.poke();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(q.running());
    }

    /// Rule 1536: a try under way when the account in use changes answers under the old number, and how it ended never
    /// holds the new account's tries back.
    #[test]
    fn a_try_under_way_at_a_switch_answers_for_the_old_account() {
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let go_rx = Mutex::new(go_rx);
        let (tx, rx) = mpsc::channel::<ApiAnswer>();
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        let mut p: ApiPoller = ApiPoller::with(
            Arc::new(move |a: ApiAnswer| {
                let _ = tx.send(a);
            }),
            Arc::new(move |_| {
                if c.fetch_add(1, Ordering::SeqCst) == 0 {
                    // The old account's try, held until the new account has answered.
                    let _ = go_rx.lock().unwrap().recv_timeout(Duration::from_secs(20));
                    return Err(Failure::Busy);
                }
                Ok(Report::default())
            }),
            Arc::new(|| None),
            true,
        );
        p.set_running(true);
        wait_for(&calls, 1);
        p.fresh_account();
        let new = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!((new.account, new.result), (1, Ok(Report::default())));
        assert_eq!(new.account, p.account());
        go_tx.send(()).unwrap();
        let old = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!((old.account, old.result), (0, Err(Failure::Busy)));
        assert!(
            lock(&p.pacer).wait == Wait::Normal,
            "the old account's backoff"
        );
    }

    /// Provider tabs: Claude's plan from its login, never the token.
    #[test]
    fn the_plan_reads_from_the_login() {
        let c = |sub: &str, tier: &str| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"{SECRET}","subscriptionType":"{sub}","rateLimitTier":"{tier}"}}}}"#
            )
        };
        assert_eq!(
            plan_from(&c("max", "default_claude_max_20x")).as_deref(),
            Some("Max 20x")
        );
        assert_eq!(
            plan_from(&c("max", "default_claude_max_5x")).as_deref(),
            Some("Max 5x")
        );
        assert_eq!(
            plan_from(&c("pro", "default_claude_pro")).as_deref(),
            Some("Pro")
        );
        assert_eq!(plan_from(&c("team", "")).as_deref(), Some("Team"));
        assert_eq!(plan_from(&c("", "x")), None);
        for junk in ["", "{", "{}", r#"{"claudeAiOauth":{"subscriptionType":5}}"#] {
            assert_eq!(plan_from(junk), None, "{junk}");
        }
        let r = fetch_full_with(Some(c("max", "default_claude_max_20x")), NOW, |_| {
            Ok((
                200,
                include_str!("../tests/fixtures/usage_api_fable.json").into(),
            ))
        })
        .unwrap();
        assert_eq!(r.plan.as_deref(), Some("Max 20x"));
        assert_eq!(r.credits.as_deref(), Some("Off"));
        assert!(r.room);
        assert_eq!(r.failed, None);
        assert!(!format!("{r:?}").contains("SECRET"));
    }

    /// Rule 1529: a failed try still gives the plan from the login (Max, 2026-12-12: "it's not telling me what plan
    /// I'm on"), with no limits or credits, and the pacer waits as for the failure. No plan in the login: an error.
    #[test]
    fn only_a_gone_login_forgets_the_plan() {
        // Truly gone: no text and no file, or a whole JSON with no token in it.
        assert!(login_gone(None, || false));
        assert!(login_gone(Some("{}"), || panic!("not asked")));
        // Not gone: a file that could not be read, or one half-written during a token refresh.
        assert!(!login_gone(None, || true));
        assert!(!login_gone(Some(r#"{"claudeAiOauth":{"accessTo"#), || true));
        let soft = only_a_gone_login_signs_out(Err(Failure::NoLogin), false).unwrap();
        assert_eq!(
            (soft.failed, soft.plan.as_deref()),
            (Some(Failure::NoLogin), None)
        );
        assert_eq!(soft.wait_as(), Some(Failure::NoLogin));
        assert_eq!(
            only_a_gone_login_signs_out(Err(Failure::NoLogin), true),
            Err(Failure::NoLogin)
        );
        assert_eq!(
            only_a_gone_login_signs_out(Err(Failure::Busy), false),
            Err(Failure::Busy)
        );
    }

    #[test]
    fn a_failed_try_still_gives_the_plan() {
        let c = |sub: &str, tier: &str, exp: i64| {
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"SECRET","expiresAt":{exp},"subscriptionType":"{sub}","rateLimitTier":"{tier}"}}}}"#
            )
        };
        let later = (NOW + 3600) * 1000;
        for (status, want) in [
            (429, Failure::Busy),
            (401, Failure::Refused),
            (500, Failure::Busy),
            (418, Failure::Unexpected),
        ] {
            let r = fetch_full_with(Some(c("max", "default_claude_max_20x", later)), NOW, |_| {
                Ok((status, String::new()))
            })
            .unwrap();
            assert_eq!(r.plan.as_deref(), Some("Max 20x"), "{status}");
            assert_eq!(r.failed, Some(want), "{status}");
            assert_eq!(r.wait_as(), Some(want));
            assert_eq!(r.report, Report::default());
            assert_eq!(r.credits, None);
            assert!(!format!("{r:?}").contains("SECRET"));
        }
        let r = fetch_full_with(Some(c("pro", "default_claude_pro", later)), NOW, |_| {
            Err(Failure::Network)
        })
        .unwrap();
        assert_eq!(
            (r.plan.as_deref(), r.failed),
            (Some("Pro"), Some(Failure::Network))
        );
        // An expired token: no request at all, and still the plan.
        let r = fetch_full_with(
            Some(c("max", "default_claude_max_5x", (NOW - 60) * 1000)),
            NOW,
            |_| panic!("an expired token is never sent"),
        )
        .unwrap();
        assert_eq!(
            (r.plan.as_deref(), r.failed),
            (Some("Max 5x"), Some(Failure::Expired))
        );
        // No plan in the login: the failure as before.
        assert_eq!(
            fetch_full_with(Some(c("", "", later)), NOW, |_| Ok((429, String::new()))),
            Err(Failure::Busy)
        );
        assert_eq!(
            fetch_full_with(None, NOW, |_| Ok((200, String::new()))),
            Err(Failure::NoLogin)
        );
    }

    /// Provider tabs: Claude's credits: disabled "Off", enabled "used of limit", unreadable "On", junk none (A3).
    #[test]
    fn claude_credits_read_off_on_and_amounts() {
        assert_eq!(parse_credits(SAMPLE).as_deref(), Some("Off"));
        assert_eq!(
            parse_credits(r#"{"extra_usage":{"is_enabled":true,"monthly_limit":5000,"used_credits":1250,"currency":"USD","decimal_places":2}}"#).as_deref(),
            Some("$12.50 of $50")
        );
        assert_eq!(
            parse_credits(r#"{"extra_usage":{"is_enabled":true,"monthly_limit":null}}"#).as_deref(),
            Some("On")
        );
        for junk in [
            "",
            "[]",
            "{}",
            r#"{"extra_usage":null}"#,
            r#"{"extra_usage":5}"#,
        ] {
            assert_eq!(parse_credits(junk), None, "{junk}");
        }
    }

    /// The continued limit: only an answer that shows both limits under 100% is room; one that cannot be read is not.
    #[test]
    fn only_two_readable_limits_under_100_are_room() {
        let body = |five: &str| format!(r#"{{"five_hour":{five},"seven_day":null}}"#);
        for five in [
            "null",
            r#"{"utilization":0,"resets_at":null}"#,
            r#"{"utilization":99.4,"resets_at":"2026-12-06T01:00:00Z"}"#,
        ] {
            assert!(shows_room(&body(five)), "{five}");
        }
        for five in [
            "{}",
            "7",
            r#"{"resets_at":"2026-12-06T01:00:00Z"}"#,
            r#"{"utilization":null}"#,
            r#"{"utilization":"5"}"#,
            r#"{"utilization":99.5}"#,
            r#"{"utilization":100,"resets_at":null}"#,
            r#"{"utilization":100,"resets_at":"2020-01-01T00:00:00Z"}"#,
            r#"{"utilization":100,"resets_at":"tomorrow"}"#,
        ] {
            assert!(!shows_room(&body(five)), "{five}");
        }
        for junk in [
            "",
            "[]",
            "{}",
            r#"{"five_hour":null}"#,
            r#"{"seven_day":null}"#,
        ] {
            assert!(!shows_room(junk), "{junk}");
        }
    }

    /// The one manual check against the real endpoint (`cargo test -p flare --bin flare usage_api -- --ignored
    /// --nocapture`): prints only the parsed percentages and reset times, never the token.
    #[test]
    #[ignore = "calls api.anthropic.com with this PC's Claude Code login"]
    fn the_real_endpoint_answers() {
        match fetch_live(unix_now()) {
            Ok(r) => eprintln!(
                "five_hour {:?} weekly {:?} models {:?}",
                r.five_hour.map(|l| (l.used, l.resets_at)),
                r.weekly.map(|l| (l.used, l.resets_at)),
                r.models
            ),
            Err(f) => panic!("no reading: {f:?}"),
        }
    }

    /// Rule 1922: on macOS the quick view reads the account in use's own keychain item only, never the default
    /// account's, then its file.
    #[test]
    fn the_quick_view_reads_the_active_accounts_own_item() {
        use crate::claude_keychain::{FakeKeychain, SERVICE};
        let mine = "Claude Code-credentials-d2658428";
        let kc = FakeKeychain::with(&[(SERVICE, 1, "DEFAULT")]);
        assert_eq!(read_creds_with(&kc, Some(mine), None), None);
        assert_eq!(*kc.secret_reads.lock().unwrap(), [mine]);
        let kc = FakeKeychain::with(&[(SERVICE, 1, "DEFAULT"), (mine, 2, "MINE")]);
        assert_eq!(
            read_creds_with(&kc, Some(mine), None).as_deref(),
            Some("MINE")
        );
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join(".credentials.json");
        std::fs::write(&file, "FILE").unwrap();
        let kc = FakeKeychain::with(&[(SERVICE, 1, "DEFAULT")]);
        assert_eq!(
            read_creds_with(&kc, Some(mine), Some(file.clone())).as_deref(),
            Some("FILE")
        );
        assert_eq!(
            read_creds_with(&kc, None, Some(file)).as_deref(),
            Some("FILE")
        );
    }

    /// Rule 1924: on macOS a renewed login is seen by the keychain item's mark, with no file at all.
    #[test]
    fn a_renewed_keychain_login_changes_the_stamp() {
        use crate::claude_keychain::FakeKeychain;
        let mine = "Claude Code-credentials-d2658428";
        let kc = FakeKeychain::with(&[(mine, 7, "{}")]);
        let a = stamp_with(&kc, Some(mine), None);
        assert!(a.is_some(), "an item with no file still stamps");
        assert_eq!(
            stamp_with(&kc, Some(mine), None),
            a,
            "the same item, the same stamp"
        );
        kc.items.lock().unwrap()[0].1 = 8;
        let b = stamp_with(&kc, Some(mine), None);
        assert!(b.is_some() && b != a, "a renewed item is a change");
        assert_eq!(
            stamp_with(&kc, Some("Claude Code-credentials-00000000"), None),
            None
        );
        let mut p = Pacer::default();
        p.claim(0, a);
        p.tried(0, Err(Failure::Expired));
        assert!(!p.due(90, a));
        assert!(p.due(90, b));
    }
}
