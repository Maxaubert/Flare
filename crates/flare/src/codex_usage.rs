//! The quick view's Codex tab (provider tabs, issue #354, rules 1463 and 1464): Codex's 5-hour and weekly limits, its
//! extra model limits, plan and credits, with no setup.
//!
//! Home: `$CODEX_HOME`, else `~/.codex`. Source A: one GET to `https://chatgpt.com/backend-api/wham/usage` with the
//! ChatGPT login Codex keeps in `<home>/auth.json` (read-only: `tokens.access_token` and `tokens.account_id`). The
//! token's expiry is its own `exp` claim, decoded here with no signature check; an expired token is never sent. Source B
//! (no network): the newest `token_count` record in `<home>/sessions/**/*.jsonl`, used when the token has expired, is
//! missing, or is refused. Flare never refreshes, writes or logs Codex's login.
//!
//! That is the account in use. Another account is read by source A alone, with the login in its own folder
//! ([`fetch_account`]): every Codex account shares the session files, so source B could give another account's numbers.
//!
//! The endpoint is undocumented. The shape comes from Codex's own OpenAPI models (read 2026-12-10); the fixture
//! `tests/fixtures/codex_wham_usage.json` is synthetic (assumption A1 is unverified, see the spec).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::Value;

use crate::usage_api::{Failure, Reading, capital, iso_unix};
use crate::usage_feed::{AiUsage, NamedLimit, Window, pct};

/// The one address the token is ever sent to.
pub const URL: &str = "https://chatgpt.com/backend-api/wham/usage";
/// The most of an answer that is read.
const BODY_MAX: u64 = 256 * 1024;
/// The most of a session file that is read, from its end.
pub const JSONL_TAIL: u64 = 2 * 1024 * 1024;
/// The newest session files looked at.
const JSONL_FILES: usize = 12;

/// Codex's access token, held only for one request. Its `Debug` never shows it; it has no `Display`.
pub struct CodexToken(String);

impl std::fmt::Debug for CodexToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CodexToken(hidden)")
    }
}

/// The login's account id (sent as `ChatGPT-Account-Id`); not secret, but kept out of `Debug` too.
pub struct Account(String);

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Account(hidden)")
    }
}

/// Codex's home: `$CODEX_HOME` when set, else `<home>/.codex`. Nothing else is searched.
pub fn codex_home_of(codex_home: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    match codex_home {
        Some(h) if !h.is_empty() => Some(PathBuf::from(h)),
        _ => home.map(|h| h.join(".codex")),
    }
}

/// This process's Codex home.
pub fn codex_home() -> Option<PathBuf> {
    // The account in use, when it is an extra one (rule 1536).
    if let Some(dir) = crate::accounts::active_dir("codex") {
        return Some(dir);
    }
    codex_home_of(
        std::env::var_os("CODEX_HOME").as_deref(),
        flare_agent::resume::claude_home().as_deref(),
    )
}

/// What kind of Codex login this computer has, for the tab (rule 1469).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodexLogin {
    /// `auth.json` holds a ChatGPT login (a non-empty `tokens.access_token`, whatever `auth_mode` says).
    ChatGpt,
    /// No usable login in the file (a keyring login), but a session record with limits exists.
    JsonlOnly,
}

/// Whether Codex is found under `home`: a ChatGPT login, else a session record with limits. An API-key-only file with
/// no such record hides the tab (API keys have no plan windows).
pub fn codex_found(home: &Path) -> Option<CodexLogin> {
    // sync-ok: the quick view's worker or the start's look, never the UI thread
    if let Ok(text) = std::fs::read_to_string(home.join("auth.json"))
        && has_chatgpt_login(&text)
    {
        return Some(CodexLogin::ChatGpt);
    }
    jsonl_reading(home, 0)
        .is_some()
        .then_some(CodexLogin::JsonlOnly)
}

fn has_chatgpt_login(auth: &str) -> bool {
    serde_json::from_str::<Value>(auth).ok().is_some_and(|v| {
        v.pointer("/tokens/access_token")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.is_empty())
    })
}

/// When `auth.json` last changed (a new login cuts a login wait short).
pub fn auth_stamp(home: &Path) -> Option<SystemTime> {
    // sync-ok: the quick view's worker or the start's look, never the UI thread
    std::fs::metadata(home.join("auth.json"))
        .and_then(|m| m.modified())
        .ok()
}

/// The token and account in `auth.json`, unless the token's own `exp` (Unix seconds) is at or before `now_unix`. A
/// token whose `exp` cannot be read is sent, and a 401 decides. The JSON (which also holds the refresh token and
/// maybe an API key) is dropped before this returns; a parse error is never formatted.
pub fn login_from(auth: &str, now_unix: i64) -> Result<(CodexToken, Option<Account>), Failure> {
    let v: Value = serde_json::from_str(auth).map_err(|_| Failure::NoLogin)?;
    let t = v.get("tokens").ok_or(Failure::NoLogin)?;
    let token = t
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(Failure::NoLogin)?;
    if let Some(exp) = jwt_exp(token)
        && exp <= now_unix
    {
        return Err(Failure::Expired);
    }
    let account = t
        .get("account_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(|s| Account(s.to_string()));
    Ok((CodexToken(token.to_string()), account))
}

/// The `exp` claim of a JWT, decoded locally (no signature check).
fn jwt_exp(token: &str) -> Option<i64> {
    let mid = token.split('.').nth(1)?;
    let bytes = b64url(mid)?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    v.get("exp")?.as_i64()
}

/// The claims of a JWT (its middle part), decoded locally with no signature check: the accounts read the email and plan
/// of Codex's `id_token` this way (rule 1534).
pub(crate) fn jwt_claims(token: &str) -> Option<Value> {
    let mid = token.split('.').nth(1)?;
    serde_json::from_slice(&b64url(mid)?).ok()
}

/// Base64url with no padding (padding tolerated).
fn b64url(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => u32::from(c - b'A'),
            b'a'..=b'z' => u32::from(c - b'a') + 26,
            b'0'..=b'9' => u32::from(c - b'0') + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        })
    };
    let s = s.trim_end_matches('=');
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// A reset time given as Unix seconds or as ISO-8601.
fn when(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
        .or_else(|| v.as_str().and_then(iso_unix))
}

/// The window a limit counts over, from its length in seconds; `fallback` when the length is not one of the two.
fn window_of(secs: Option<i64>, fallback: Window) -> Window {
    match secs {
        Some(18_000) => Window::FiveHour,
        Some(604_800) => Window::Weekly,
        Some(_) => Window::Other,
        None => fallback,
    }
}

fn window_name(w: Window, secs: Option<i64>) -> String {
    match w {
        Window::FiveHour => "5-hour".into(),
        Window::Weekly => "Weekly".into(),
        Window::Other => secs.map_or("Limit".into(), |s| {
            if s % 86_400 == 0 {
                format!("{} d", s / 86_400)
            } else {
                format!("{} h", s.saturating_add(1799) / 3600)
            }
        }),
    }
}

/// One `{used_percent, reset_at | resets_at | resets_in_seconds, limit_window_seconds | window_minutes}` as a limit.
/// `base` is a session record's own time (Unix seconds): `resets_in_seconds` counts from it, and a record with no reset
/// at all expires one window after it (an old record never stays on the card).
fn one_window(
    v: &Value,
    group: Option<&str>,
    fallback: Window,
    gname: &str,
    base: Option<i64>,
) -> Option<NamedLimit> {
    if !v.is_object() {
        return None;
    }
    let used = pct(v.get("used_percent")?)?;
    let secs = v
        .get("limit_window_seconds")
        .and_then(Value::as_i64)
        .or_else(|| {
            v.get("window_minutes")
                .and_then(Value::as_i64)
                .and_then(|m| m.checked_mul(60))
        });
    let resets_at = v
        .get("reset_at")
        .or_else(|| v.get("resets_at"))
        .and_then(when)
        .or_else(|| {
            let after = v.get("resets_in_seconds").and_then(when)?;
            Some(base?.saturating_add(after.max(0)))
        });
    let window = window_of(secs, fallback);
    let mut l = NamedLimit::pct(group, window, &window_name(window, secs), used, resets_at);
    // Only a length Codex gave: a guessed one would make the pace a guess.
    l.span = secs.filter(|s| *s > 0);
    if resets_at.is_none() {
        let span = secs.filter(|s| *s > 0).unwrap_or(match window {
            Window::FiveHour => 18_000,
            _ => 604_800,
        });
        l.expires_at = base.map(|b| b.saturating_add(span));
    }
    // A model limit's rows read "5-hour" and "Weekly" under a heading with the limit's name.
    l.group_name = gname.to_string();
    Some(l)
}

/// Codex's credits as the card reads them: "Unlimited", "None", or the balance ("120 left").
fn credits_text(c: &Value) -> Option<String> {
    if !c.is_object() {
        return None;
    }
    if c.get("unlimited").and_then(Value::as_bool) == Some(true) {
        return Some("Unlimited".into());
    }
    if c.get("has_credits").and_then(Value::as_bool) == Some(false) {
        return Some("None".into());
    }
    let bal = c.get("balance")?;
    let n = bal
        .as_f64()
        .or_else(|| bal.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|n| n.is_finite())?;
    Some(format!("{} left", n.trunc() as i64))
}

fn plan_text(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?.trim();
    (!s.is_empty() && s.len() <= 40).then(|| plan_name(s))
}

/// The plan's name as OpenAI sells it, from its code (rule 1803). `prolite` is the smaller Pro plan, sold as "Pro";
/// any other code reads with its first letter in capitals.
pub fn plan_name(code: &str) -> String {
    match code.trim().to_ascii_lowercase().as_str() {
        "prolite" | "pro_lite" => "Pro".into(),
        _ => capital(code.trim()),
    }
}

/// A 200 answer of `wham/usage`: `plan_type`, `rate_limit.{primary_window, secondary_window}`, `credits` and
/// `additional_rate_limits[]` (each `{limit_name, metered_feature, rate_limit}`). A body that is not an object with
/// `rate_limit` or `plan_type` is [`Failure::Unexpected`].
pub fn parse_wham(body: &str) -> Result<AiUsage, Failure> {
    let v: Value = serde_json::from_str(body).map_err(|_| Failure::Unexpected)?;
    let o = v.as_object().ok_or(Failure::Unexpected)?;
    if !o.contains_key("rate_limit") && !o.contains_key("plan_type") {
        return Err(Failure::Unexpected);
    }
    let mut limits = Vec::new();
    if let Some(rl) = o.get("rate_limit") {
        limits.extend(
            rl.get("primary_window")
                .and_then(|w| one_window(w, None, Window::FiveHour, "", None)),
        );
        limits.extend(
            rl.get("secondary_window")
                .and_then(|w| one_window(w, None, Window::Weekly, "", None)),
        );
    }
    for extra in o
        .get("additional_rate_limits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(16)
    {
        let name = extra
            .get("limit_name")
            .or_else(|| extra.get("metered_feature"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 64);
        let (Some(name), Some(rl)) = (name, extra.get("rate_limit")) else {
            continue;
        };
        for (key, fb) in [
            ("primary_window", Window::FiveHour),
            ("secondary_window", Window::Weekly),
        ] {
            limits.extend(
                rl.get(key)
                    .and_then(|w| one_window(w, Some(name), fb, name, None)),
            );
        }
    }
    // A primary window that is a week long (a plan with no 5-hour limit) still draws after any 5-hour (rule 1462).
    crate::usage_feed::order(&mut limits);
    Ok(AiUsage {
        limits,
        plan: plan_text(o.get("plan_type")),
        credits: o.get("credits").and_then(credits_text),
        at: None,
    })
}

/// One session record's `rate_limits` as a reading: `primary` and `secondary` are the main limits when its
/// `limit_id` is `codex` (or missing), and Model limits under the `limit_name` otherwise. `at` is the record's own
/// time, which the reading carries as its age.
fn jsonl_limits(rl: &Value, at: Option<i64>) -> Option<(String, AiUsage)> {
    if !rl.is_object() {
        return None;
    }
    let id = rl
        .get("limit_id")
        .and_then(Value::as_str)
        .unwrap_or("codex")
        .to_string();
    let main = id == "codex";
    let name = rl
        .get("limit_name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .unwrap_or(&id)
        .to_string();
    let group = (!main).then_some(id.as_str());
    let gname = if main { "" } else { name.as_str() };
    let mut limits = Vec::new();
    limits.extend(
        rl.get("primary")
            .and_then(|w| one_window(w, group, Window::FiveHour, gname, at)),
    );
    limits.extend(
        rl.get("secondary")
            .and_then(|w| one_window(w, group, Window::Weekly, gname, at)),
    );
    crate::usage_feed::order(&mut limits);
    Some((
        id,
        AiUsage {
            limits,
            plan: plan_text(rl.get("plan_type")),
            credits: rl.get("credits").and_then(credits_text),
            at,
        },
    ))
}

/// The session files under `<home>/sessions`, newest first (at most [`JSONL_FILES`]).
fn session_files(home: &Path) -> Vec<PathBuf> {
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut dirs = vec![home.join("sessions")];
    let mut seen = 0;
    while let Some(d) = dirs.pop() {
        // sync-ok: the quick view's worker or the start's look, never the UI thread
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            seen += 1;
            if seen > 20_000 {
                break;
            }
            let p = e.path();
            let Ok(ft) = e.file_type() else {
                continue;
            };
            if ft.is_dir() {
                dirs.push(p);
            } else if p.extension().is_some_and(|x| x == "jsonl")
                && let Ok(m) = e.metadata().and_then(|m| m.modified())
            {
                found.push((m, p));
            }
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found
        .into_iter()
        .take(JSONL_FILES)
        .map(|(_, p)| p)
        .collect()
}

/// The last [`JSONL_TAIL`] bytes of a file, from the first whole line.
fn tail(p: &Path) -> Option<String> {
    // sync-ok: the quick view's worker or the start's look, never the UI thread
    let mut f = std::fs::File::open(p).ok()?;
    let len = f.metadata().ok()?.len();
    let from = len.saturating_sub(JSONL_TAIL);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::new();
    f.take(JSONL_TAIL).read_to_end(&mut buf).ok()?;
    let mut s = String::from_utf8_lossy(&buf).into_owned();
    if from > 0
        && let Some(nl) = s.find('\n')
    {
        s.drain(..=nl);
    }
    Some(s)
}

/// The newest `token_count` reading in a file's text: the main record (`limit_id` codex) and, newest per id, the
/// others as Model limits. A cut last line is skipped.
#[cfg(test)]
pub fn jsonl_from_text(text: &str) -> Option<AiUsage> {
    jsonl_from_text_at(text, None)
}

/// [`jsonl_from_text`], with `file_at` (the file's time) standing in for a record with no readable `timestamp`.
pub fn jsonl_from_text_at(text: &str, file_at: Option<i64>) -> Option<AiUsage> {
    let mut main: Option<AiUsage> = None;
    let mut others: Vec<(String, AiUsage)> = Vec::new();
    for line in text.lines().rev() {
        if !line.contains("token_count") || !line.contains("rate_limits") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("type").and_then(Value::as_str) != Some("event_msg")
            || v.pointer("/payload/type").and_then(Value::as_str) != Some("token_count")
        {
            continue;
        }
        let at = v.get("timestamp").and_then(when).or(file_at);
        let Some((id, u)) = v
            .pointer("/payload/rate_limits")
            .and_then(|rl| jsonl_limits(rl, at))
        else {
            continue;
        };
        if id == "codex" {
            if main.is_none() {
                main = Some(u);
            }
        } else if !others.iter().any(|(o, _)| *o == id) {
            others.push((id, u));
        }
        if main.is_some() && others.len() >= 8 {
            break;
        }
    }
    let mut out = main?;
    for (_, u) in others {
        out.limits.extend(u.limits);
    }
    Some(out)
}

/// The newest jsonl reading under `home`, if any, as old as its record (or, with no record time, its file). `now_unix`
/// 0 skips nothing (detection).
pub fn jsonl_reading(home: &Path, _now_unix: i64) -> Option<AiUsage> {
    session_files(home).iter().find_map(|p| {
        // sync-ok: the quick view's worker or the start's look, never the UI thread
        let file_at = std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);
        jsonl_from_text_at(&tail(p)?, file_at)
    })
}

/// One Codex reading, and whether it came from the jsonl fallback because of the login.
#[derive(Clone, Debug, PartialEq)]
pub struct CodexReading {
    pub usage: AiUsage,
    /// The login could not be used (expired, missing, refused): the numbers are from the session files and the
    /// popover says "Open Codex to refresh its login."
    pub login: Option<Failure>,
}

impl Reading for CodexReading {
    fn wait_as(&self) -> Option<Failure> {
        self.login
    }
}

/// What a status and a body mean.
pub fn answer(status: u16, body: &str) -> Result<AiUsage, Failure> {
    match status {
        200 => parse_wham(body),
        401 | 403 => Err(Failure::Refused),
        429 | 500..=599 => Err(Failure::Busy),
        _ => Err(Failure::Unexpected),
    }
}

/// One try: the login from `auth` (an expired one is never handed to `get`), the request through `get`, then the
/// answer; on a login problem the jsonl reading from `jsonl` instead. The auth text is dropped before the request.
pub fn fetch_with(
    auth: Option<String>,
    now_unix: i64,
    get: impl FnOnce(&CodexToken, Option<&Account>) -> Result<(u16, String), Failure>,
    jsonl: impl FnOnce() -> Option<AiUsage>,
) -> Result<CodexReading, Failure> {
    let login = {
        let text = auth.ok_or(Failure::NoLogin);
        text.and_then(|t| login_from(&t, now_unix))
    };
    let got = match login {
        Ok((token, account)) => {
            let r = get(&token, account.as_ref());
            drop(token);
            r.and_then(|(s, b)| answer(s, &b))
        }
        Err(f) => Err(f),
    };
    match got {
        Ok(usage) => Ok(CodexReading { usage, login: None }),
        Err(f @ (Failure::NoLogin | Failure::Expired | Failure::Refused)) => match jsonl() {
            Some(usage) => Ok(CodexReading {
                usage,
                login: Some(f),
            }),
            None => Err(f),
        },
        Err(f) => Err(f),
    }
}

/// The real try under `home`.
pub fn fetch_live(home: &Path, now_unix: i64) -> Result<CodexReading, Failure> {
    // sync-ok: the quick view's worker or the start's look, never the UI thread
    let auth = std::fs::read_to_string(home.join("auth.json")).ok();
    fetch_with(
        auth,
        now_unix,
        |t, a| http_get(URL, t, a),
        || jsonl_reading(home, now_unix),
    )
}

/// One reading for an account not in use, from its own login text `auth` alone. Never the session files: every Codex
/// account shares them, so their numbers can be another account's.
pub fn fetch_account(auth: Option<String>, now_unix: i64) -> Result<AiUsage, Failure> {
    fetch_with(auth, now_unix, |t, a| http_get(URL, t, a), || None).map(|r| r.usage)
}

/// One GET with the token in the Authorization header and the account id in `ChatGPT-Account-Id`, and nowhere else: no
/// redirect is followed, 10 s for the whole request, at most 256 KiB read. An error is never formatted.
fn http_get(
    url: &str,
    token: &CodexToken,
    account: Option<&Account>,
) -> Result<(u16, String), Failure> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .max_redirects(0)
        .user_agent("flare")
        .build()
        .into();
    let mut req = agent
        .get(url)
        .header("authorization", format!("Bearer {}", token.0));
    if let Some(a) = account {
        req = req.header("chatgpt-account-id", a.0.as_str());
    }
    let mut resp = req.call().map_err(|_| Failure::Network)?;
    // sync-ok: the quick view's worker or the start's look, never the UI thread
    let status = resp.status().as_u16();
    if status != 200 {
        return Ok((status, String::new()));
    }
    let body = resp
        .body_mut()
        .with_config()
        .limit(BODY_MAX)
        .read_to_string() // sync-ok: the quick view's worker or the start's look, never the UI thread
        .map_err(|_| Failure::Network)?;
    Ok((status, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_000_000;
    const SECRET: &str = "codex-access-SECRET";
    const FIXTURE: &str = include_str!("../tests/fixtures/codex_wham_usage.json");

    /// A JWT-shaped token whose payload has `exp`.
    fn jwt(exp: i64) -> String {
        let payload = format!("{{\"exp\":{exp},\"sub\":\"SECRET\"}}");
        let mut b = String::new();
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        for chunk in payload.as_bytes().chunks(3) {
            let n =
                chunk.iter().fold(0u32, |a, c| (a << 8) | u32::from(*c)) << (8 * (3 - chunk.len()));
            for k in 0..=chunk.len() {
                b.push(A[((n >> (18 - 6 * k)) & 63) as usize] as char);
            }
        }
        format!("eyJhbGciOiJub25lIn0.{b}.{SECRET}")
    }

    fn auth(token: &str) -> String {
        format!(
            r#"{{"auth_mode":"chatgpt","OPENAI_API_KEY":null,"tokens":{{"id_token":"x","access_token":"{token}","refresh_token":"REFRESH","account_id":"acc-1"}},"last_refresh":"2026-12-01T00:00:00Z"}}"#
        )
    }

    #[test]
    fn the_fixture_reads_every_shared_item() {
        let u = parse_wham(FIXTURE).unwrap();
        assert_eq!(u.plan.as_deref(), Some("Plus"));
        assert_eq!(u.main(Window::FiveHour).and_then(|l| l.used), Some(18.0));
        assert_eq!(u.main(Window::Weekly).and_then(|l| l.used), Some(33.0));
        assert_eq!(
            u.main(Window::Weekly).and_then(|l| l.resets_at),
            Some(1_796_500_000)
        );
        assert_eq!(u.credits.as_deref(), Some("120 left"));
        let m: Vec<(&str, &str, Option<f32>)> = u
            .models()
            .map(|l| (l.group_name.as_str(), l.name.as_str(), l.used))
            .collect();
        assert_eq!(
            m,
            vec![
                ("GPT-5.3 Codex Spark", "5-hour", Some(4.0)),
                ("GPT-5.3 Codex Spark", "Weekly", Some(2.0))
            ]
        );
    }

    /// A window length no plan has never overflows: minutes that do not fit read as no length, seconds as hours.
    #[test]
    fn an_absurd_window_length_never_overflows() {
        let read = |key: &str| {
            let v = serde_json::json!({"used_percent": 5, key: i64::MAX});
            one_window(&v, None, Window::Weekly, "", None).unwrap()
        };
        let l = read("window_minutes");
        assert_eq!((l.window, l.name.as_str()), (Window::Weekly, "Weekly"));
        let l = read("limit_window_seconds");
        assert_eq!(l.window, Window::Other);
        assert_eq!(l.name, format!("{} h", i64::MAX / 3600));
    }

    /// The length of a window is what Codex gave, never one taken from the row it fell back to.
    #[test]
    fn a_window_with_no_stated_length_has_no_span() {
        let read = |v: Value| {
            let l = one_window(&v, None, Window::Weekly, "", None).unwrap();
            (l.window, l.span)
        };
        let given = |s: i64| serde_json::json!({"used_percent": 5, "reset_at": NOW, "limit_window_seconds": s});
        assert_eq!(
            read(serde_json::json!({"used_percent": 5, "reset_at": NOW})),
            (Window::Weekly, None)
        );
        assert_eq!(read(given(0)).1, None);
        assert_eq!(read(given(18_000)), (Window::FiveHour, Some(18_000)));
        assert_eq!(read(given(86_400)), (Window::Other, Some(86_400)));
        assert_eq!(
            read(serde_json::json!({"used_percent": 5, "window_minutes": 10_080})),
            (Window::Weekly, Some(604_800))
        );
    }

    #[test]
    fn nulls_unlimited_and_junk() {
        let u = parse_wham(r#"{"plan_type":"prolite","rate_limit":{"primary_window":null,"secondary_window":null},"credits":{"has_credits":true,"unlimited":true,"balance":null},"additional_rate_limits":null}"#).unwrap();
        assert_eq!(u.plan.as_deref(), Some("Pro"));
        assert_eq!(u.credits.as_deref(), Some("Unlimited"));
        assert!(u.limits.is_empty());
        let u = parse_wham(r#"{"plan_type":"plus","credits":{"has_credits":false,"unlimited":false,"balance":"0"}}"#).unwrap();
        assert_eq!(u.credits.as_deref(), Some("None"));
        for junk in ["", "[]", "{}", "null", "<html>", r#"{"other":1}"#] {
            assert_eq!(parse_wham(junk), Err(Failure::Unexpected), "{junk}");
        }
    }

    /// Rule 1464: an expired token makes no call; a missing one neither; the fallback answers then.
    #[test]
    fn an_expired_token_is_never_sent() {
        let called = std::cell::Cell::new(false);
        let get = |_: &CodexToken, _: Option<&Account>| {
            called.set(true);
            Ok((200, FIXTURE.to_string()))
        };
        let r = fetch_with(Some(auth(&jwt(NOW))), NOW, get, || None);
        assert_eq!(r, Err(Failure::Expired));
        assert_eq!(fetch_with(None, NOW, get, || None), Err(Failure::NoLogin));
        assert!(!called.get());
        let fallback = AiUsage {
            plan: Some("Plus".into()),
            ..AiUsage::default()
        };
        let r = fetch_with(Some(auth(&jwt(NOW - 1))), NOW, get, || {
            Some(fallback.clone())
        })
        .unwrap();
        assert_eq!((r.usage, r.login), (fallback, Some(Failure::Expired)));
        assert!(!called.get());
        let r = fetch_with(Some(auth(&jwt(NOW + 60))), NOW, get, || None).unwrap();
        assert!(called.get() && r.login.is_none());
        // No exp at all: sent, and a 401 falls back.
        let r = fetch_with(
            Some(auth("opaque")),
            NOW,
            |_, _| Ok((401, String::new())),
            || None,
        );
        assert_eq!(r, Err(Failure::Refused));
        assert_eq!(
            fetch_with(
                Some(auth("opaque")),
                NOW,
                |_, _| Ok((429, String::new())),
                || None
            ),
            Err(Failure::Busy)
        );
    }

    /// Rule 1464: the token shows in no `Debug` and no error.
    #[test]
    fn the_token_never_appears_in_any_debug_or_error() {
        let (t, a) = login_from(&auth(&jwt(NOW + 60)), NOW).unwrap();
        let mut seen = vec![format!("{t:?} {a:?}")];
        for s in [200, 401, 500, 404] {
            seen.push(format!(
                "{:?}",
                fetch_with(
                    Some(auth(&jwt(NOW + 60))),
                    NOW,
                    |_, _| Ok((s, format!("{{\"e\":\"{SECRET}\"}}"))),
                    || None
                )
            ));
        }
        seen.push(format!(
            "{:?}",
            login_from(&format!("{{\"tokens\":{SECRET}"), NOW)
        ));
        for s in &seen {
            assert!(
                !s.contains("SECRET") && !s.contains("REFRESH") && !s.contains("acc-1"),
                "{s}"
            );
        }
    }

    /// Rule 1464: a loopback request carries the token and the account only in their two headers.
    #[test]
    fn a_request_carries_only_the_two_headers() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&buf[..n]);
            }
            s.write_all(
                b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            )
            .unwrap();
            String::from_utf8_lossy(&got).to_ascii_lowercase()
        });
        let (t, a) = login_from(&auth(&jwt(NOW + 60)), NOW).unwrap();
        let r = http_get(
            &format!("http://127.0.0.1:{port}/backend-api/wham/usage"),
            &t,
            a.as_ref(),
        );
        assert_eq!(r.map(|x| x.0), Ok(401));
        let req = h.join().unwrap();
        assert!(req.starts_with("get /backend-api/wham/usage http/1.1"));
        assert_eq!(req.matches("secret").count(), 1, "the token, once");
        assert!(req.contains("chatgpt-account-id: acc-1"));
        assert!(!req.contains("refresh") && !req.contains("cookie"));
    }

    #[test]
    fn codex_home_follows_the_variable() {
        let home = Path::new("C:/u");
        assert_eq!(codex_home_of(None, Some(home)), Some(home.join(".codex")));
        assert_eq!(
            codex_home_of(Some(std::ffi::OsStr::new("D:/codex")), Some(home)),
            Some(PathBuf::from("D:/codex"))
        );
        assert_eq!(
            codex_home_of(Some(std::ffi::OsStr::new("")), Some(home)),
            Some(home.join(".codex"))
        );
    }

    fn rec(id: &str, p: f64, s: f64) -> String {
        format!(
            r#"{{"timestamp":"t","type":"event_msg","payload":{{"type":"token_count","info":null,"rate_limits":{{"limit_id":"{id}","limit_name":"{id} name","primary":{{"used_percent":{p},"window_minutes":300,"resets_at":{}}},"secondary":{{"used_percent":{s},"window_minutes":10080,"resets_at":{}}},"credits":{{"has_credits":true,"unlimited":false,"balance":"7.9"}},"plan_type":"plus"}}}}}}"#,
            NOW + 100,
            NOW + 9000
        )
    }

    /// An older record gives `resets_in_seconds` (counted from its own `timestamp`), or no reset at all: it still ends,
    /// one window after the record, and the reading is as old as the record.
    #[test]
    fn a_relative_reset_and_a_record_with_none() {
        // Codex writes fractions of a second; they are dropped.
        const ISO: &str = "2026-12-01T10:00:00.123Z";
        let ts = crate::usage_api::iso_unix(ISO).unwrap();
        let line = format!(
            r#"{{"timestamp":"{}","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"primary":{{"used_percent":30,"window_minutes":300,"resets_in_seconds":600}},"secondary":{{"used_percent":40,"window_minutes":10080}}}}}}}}"#,
            ISO
        );
        let u = jsonl_from_text(&line).unwrap();
        assert_eq!(u.at, Some(ts));
        let five = u.main(Window::FiveHour).unwrap();
        assert_eq!((five.resets_at, five.expires_at), (Some(ts + 600), None));
        let week = u.main(Window::Weekly).unwrap();
        assert_eq!(
            (week.resets_at, week.expires_at),
            (None, Some(ts + 604_800))
        );
        assert_eq!(
            u.live(ts + 604_799)
                .main(Window::Weekly)
                .and_then(|l| l.used),
            Some(40.0)
        );
        assert_eq!(
            u.live(ts + 604_800)
                .main(Window::Weekly)
                .and_then(|l| l.used),
            None
        );
        // A record with no readable time takes its file's time.
        let no_time = line.replace(ISO, "t");
        let u = jsonl_from_text_at(&no_time, Some(ts + 5)).unwrap();
        assert_eq!(u.at, Some(ts + 5));
        assert_eq!(u.main(Window::FiveHour).unwrap().resets_at, Some(ts + 605));
    }

    /// The jsonl fallback: the newest record wins, a cut last line is skipped, other ids are Model limits.
    #[test]
    fn the_jsonl_reads_the_newest_record() {
        let text = format!(
            "{}\n{}\n{}\n{}\n{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"rate_lim",
            rec("codex", 1.0, 2.0),
            rec("spark", 40.0, 50.0),
            r#"{"type":"response_item","payload":{}}"#,
            rec("codex", 11.0, 22.0),
        );
        let u = jsonl_from_text(&text).unwrap();
        assert_eq!(u.main(Window::FiveHour).and_then(|l| l.used), Some(11.0));
        assert_eq!(u.main(Window::Weekly).and_then(|l| l.used), Some(22.0));
        assert_eq!(u.plan.as_deref(), Some("Plus"));
        assert_eq!(u.credits.as_deref(), Some("7 left"));
        let m: Vec<_> = u.models().map(|l| (l.group.clone(), l.used)).collect();
        assert_eq!(
            m,
            vec![
                (Some("spark".into()), Some(40.0)),
                (Some("spark".into()), Some(50.0))
            ]
        );
        // A passed reset reads as no reading.
        let live = u.live(NOW + 200);
        assert_eq!(live.main(Window::FiveHour).and_then(|l| l.used), None);
        assert_eq!(jsonl_from_text("nothing here\n"), None);
    }

    /// Every Codex account shares one `sessions` folder: an account whose own login cannot be used gives the failure,
    /// never the numbers in those files. No login here is one that is sent.
    #[test]
    fn a_codex_account_not_in_use_never_reads_the_session_files() {
        use crate::account_limits::Unread;
        use crate::accounts::{AccountsIo as _, RealIo, account_dir};
        let t = tempfile::tempdir().unwrap();
        let io = RealIo {
            profile: t.path().join("profile"),
            home: Some(t.path().join("home")),
        };
        let dir = account_dir(&io.profile, "codex", "3fa9c2d1").unwrap();
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        std::fs::write(
            dir.join("sessions").join("rollout.jsonl"),
            rec("codex", 5.0, 6.0),
        )
        .unwrap();
        assert!(jsonl_reading(&dir, 0).is_some(), "the files have numbers");
        let unread = |failure| {
            Err(Unread {
                failure,
                gone: false,
            })
        };
        // No file: the login can be in the system's keyring, so it is not called gone.
        assert_eq!(io.usage_of("codex", "3fa9c2d1"), unread(Failure::NoLogin));
        for (text, failure) in [
            (auth(&jwt(1)), Failure::Expired),
            (r#"{"tokens":null}"#.to_string(), Failure::NoLogin),
            ("{".to_string(), Failure::NoLogin),
        ] {
            std::fs::write(dir.join("auth.json"), text).unwrap();
            assert_eq!(io.usage_of("codex", "3fa9c2d1"), unread(failure));
        }
    }

    /// Detection and the 2 MiB tail, on a temp home.
    #[test]
    fn detection_on_a_temp_home() {
        let dir = std::env::temp_dir().join(format!("flare-codex-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions/2026/12/10")).unwrap();
        assert_eq!(codex_found(&dir), None, "nothing");
        std::fs::write(
            dir.join("auth.json"),
            r#"{"OPENAI_API_KEY":"sk-x","tokens":null}"#,
        )
        .unwrap();
        assert_eq!(codex_found(&dir), None, "an API key only hides the tab");
        // A big file: the record is in its last 2 MiB.
        let mut big = "x".repeat(3 * 1024 * 1024);
        big.push('\n');
        big.push_str(&rec("codex", 5.0, 6.0));
        big.push('\n');
        std::fs::write(dir.join("sessions/2026/12/10/rollout.jsonl"), big).unwrap();
        assert_eq!(codex_found(&dir), Some(CodexLogin::JsonlOnly));
        assert_eq!(
            jsonl_reading(&dir, NOW).and_then(|u| u.main(Window::FiveHour).and_then(|l| l.used)),
            Some(5.0)
        );
        std::fs::write(dir.join("auth.json"), auth("t")).unwrap();
        assert_eq!(codex_found(&dir), Some(CodexLogin::ChatGpt));
        std::fs::write(dir.join("auth.json"), r#"{"tokens":{"access_token":"t"}}"#).unwrap();
        assert_eq!(
            codex_found(&dir),
            Some(CodexLogin::ChatGpt),
            "no auth_mode: still a login"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The one manual check against the real endpoint (`--ignored`, with Max's yes; assumption A1): prints only the
    /// parsed numbers, never the token.
    #[test]
    #[ignore = "calls chatgpt.com with this PC's Codex login"]
    fn the_real_endpoint_answers() {
        let home = codex_home().expect("a home");
        match fetch_live(&home, crate::usage_feed::unix_now()) {
            Ok(r) => eprintln!(
                "plan {:?} credits {:?} limits {:?} login {:?}",
                r.usage.plan,
                r.usage.credits,
                r.usage
                    .limits
                    .iter()
                    .map(|l| (&l.name, l.used))
                    .collect::<Vec<_>>(),
                r.login
            ),
            Err(f) => panic!("no reading: {f:?}"),
        }
    }
}
