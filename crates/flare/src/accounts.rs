//! Several logins per AI (rules 1533 to 1541, spec `docs/superpowers/specs/2026-12-13-accounts-design.md`): what is read
//! of an account (email, plan), its status, its folder and the links back to the user's own setup, the environment a
//! new tab gets, and the door to all of it ([`AccountsIo`]): the real one for the app, a fake for the tests, `--e2e`
//! and the scenes, so none of them reads the real `~/.claude`, `~/.codex` or agy's login or starts a program.
//!
//! The store is `flare_settings::accounts` (`<profile>/accounts.json`). An extra account lives in
//! `<profile>/accounts/<ai>/<id>/`: Claude runs with `CLAUDE_CONFIG_DIR` there, Codex with `CODEX_HOME`. The default
//! account adds no variable at all.
//!
//! Emails never leave this PC and are never logged ([`Email`]'s `Debug` hides them). Tokens are not read here: only
//! `loggedIn`, the email and the plan. With the live switch on (rules 1660 to 1666 and 1730, `live_switch`), a switch copies a login
//! file whole between the live place and the accounts' parked folders; its bytes are never parsed, logged or shown,
//! except the access token one profile call reads in memory to tell whose a refreshed login is (rule 1665). An
//! account's usage call reads its access token the same way, and never refreshes or writes it (rule 1666).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use serde_json::Value;

use crate::account_limits::{AccountUse, Unread};
use crate::account_settings::{SETTINGS, is_kept, keep_unshared, link_plain, share_settings};

pub(crate) type JsonMap = serde_json::Map<String, Value>;

pub use flare_settings::accounts::{
    AIS, Accounts, DEFAULT_ID, Email, avatar_rel, dir_rel, initial, multi,
};
pub use flare_settings::page::accounts::Status;

/// The variable that moves Claude Code's folder.
pub const CLAUDE_VAR: &str = "CLAUDE_CONFIG_DIR";
/// The variable that moves Codex's folder.
pub const CODEX_VAR: &str = "CODEX_HOME";
/// Variables a Claude status check never inherits: any of them would make `claude auth status` speak of a key, not
/// the account's login.
pub const CLAUDE_TOKEN_VARS: [&str; 3] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
];
/// One status check's budget.
pub const CHECK_MAX: Duration = Duration::from_secs(20);
/// The default avatar's size when a picture is copied in (px, square).
pub const AVATAR_PX: u32 = 128;
/// The biggest picture read (bytes).
pub const AVATAR_MAX_BYTES: u64 = 20 * 1024 * 1024;

/// The setup a new Claude account shares with the user's own `~/.claude` (rule 1539): folders as junctions, files as
/// hard links made again before each session start. The login stays per account; the conversations are shared through
/// [`link_history`] (rule 1543).
pub const CLAUDE_SHARED_DIRS: [&str; 7] = [
    "hooks",
    "skills",
    "plugins",
    "agents",
    "commands",
    "output-styles",
    "themes",
];
pub const CLAUDE_SHARED_FILES: [&str; 4] = [
    "settings.json",
    "settings.local.json",
    "CLAUDE.md",
    "keybindings.json",
];
/// What a new Codex account shares with `~/.codex`.
pub const CODEX_SHARED_DIRS: [&str; 3] = ["prompts", "rules", "skills"];
pub const CODEX_SHARED_FILES: [&str; 2] = ["config.toml", "AGENTS.md"];

/// The conversations every Claude account of this PC shares with `~/.claude` (rule 1543; Max, 2026-12-13: "i want old
/// tabs to update to the new account"): the transcripts a resume reads (`projects`), the to-do lists and the file
/// checkpoints of each session, as junctions. A tab moved to another account finds its session there.
pub const CLAUDE_HISTORY_DIRS: [&str; 3] = ["projects", "todos", "file-history"];
/// The prompt history (the Up key's list), a hard link made once: Claude adds lines to it in place.
pub const CLAUDE_HISTORY_FILES: [&str; 1] = ["history.jsonl"];
/// Codex's shared conversations: its session files (`codex resume` reads them) and the archived ones.
pub const CODEX_HISTORY_DIRS: [&str; 2] = ["sessions", "archived_sessions"];
/// Codex's prompt history and its session names, hard links made once.
pub const CODEX_HISTORY_FILES: [&str; 2] = ["history.jsonl", "session_index.jsonl"];
/// The name a history folder an account had of its own before the sharing is kept under, inside the account's folder:
/// `projects.own`, then `projects.own-2` and so on.
pub const OWN_SUFFIX: &str = ".own";

/// A new extra account's id: 32 bits from the time and the process's random hasher keys.
pub fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    flare_settings::accounts::id_from(h.finish() as u32)
}

/// The variable an AI's account folder goes in.
pub fn var_of(ai: &str) -> Option<&'static str> {
    match ai {
        "claude" => Some(CLAUDE_VAR),
        "codex" => Some(CODEX_VAR),
        _ => None,
    }
}

/// An extra account's folder: `<profile>/accounts/<ai>/<id>`; `None` for the default account.
pub fn account_dir(profile: &Path, ai: &str, id: &str) -> Option<PathBuf> {
    dir_rel(ai, id).map(|rel| rel.split('/').fold(profile.to_path_buf(), |p, s| p.join(s)))
}

/// An account's own picture's file.
pub fn avatar_file(profile: &Path, ai: &str, id: &str) -> Option<PathBuf> {
    avatar_rel(ai, id).map(|rel| rel.split('/').fold(profile.to_path_buf(), |p, s| p.join(s)))
}

/// The accounts a new tab runs under: each AI's account in use that is not its default, as (ai, id).
pub fn tab_accounts(a: &Accounts) -> Vec<(String, String)> {
    AIS.iter()
        .filter(|ai| multi(ai))
        .filter(|ai| a.active_id(ai) != DEFAULT_ID)
        .map(|ai| ((*ai).to_string(), a.active_id(ai).to_string()))
        .collect()
}

/// The environment a tab's shell gets for `picks` (rule 1535): `CLAUDE_CONFIG_DIR` and `CODEX_HOME` for an extra
/// account; nothing for a default one, and nothing for an id `known` says is gone (it falls back to the default).
pub fn tab_env(
    profile: &Path,
    picks: &[(String, String)],
    known: &dyn Fn(&str, &str) -> bool,
) -> Vec<(String, String)> {
    picks
        .iter()
        .filter(|(ai, id)| known(ai, id))
        .filter_map(|(ai, id)| {
            let var = var_of(ai)?;
            let dir = account_dir(profile, ai, id)?;
            Some((var.to_string(), dir.to_string_lossy().into_owned()))
        })
        .collect()
}

/// The variables a new tab gets with the live switch on (`live`, rule 1730): no `CLAUDE_CONFIG_DIR` (every Claude tab
/// reads the one live login in `~/.claude`) and nothing else, so Claude talks to api.anthropic.com and Remote Control
/// works. Only with the hidden relay fallback (`relay`, rules 1662 and 1731) the relay's three variables are added.
/// Codex's are kept. With neither, `env` is as it was.
pub fn live_env(
    env: Vec<(String, String)>,
    live: bool,
    relay: Option<&[(String, String)]>,
) -> Vec<(String, String)> {
    if !live && relay.is_none() {
        return env;
    }
    env.into_iter()
        .filter(|(k, _)| k != CLAUDE_VAR)
        .chain(relay.unwrap_or_default().iter().cloned())
        .collect()
}

/// Where a Claude account's login and identity are read from (rule 1660): `None` for the user's own home, else a
/// folder. With no live account noted (`live_switch::read_live_id`) it is as before: the default's is the home, an extra
/// one's its folder. With one live, the live account's is the home and the default's (when not live) its parked folder.
pub fn claude_read_dir(profile: &Path, id: &str, live: Option<&str>) -> Option<PathBuf> {
    match live {
        Some(l) if l == id => None,
        Some(_) if id == DEFAULT_ID => Some(crate::live_switch::parked_dir(profile, DEFAULT_ID)),
        _ => account_dir(profile, "claude", id),
    }
}

/// The accounts a tab runs under (rule 1609): its own pick of each AI, the account in use where that one is not listed
/// any more. A sign-in tab keeps the account it is for (rule 1617). Only the extra ones are named, as everywhere; a tab with no pick has the default account.
pub fn settled_picks(a: &Accounts, picks: &[(String, String)]) -> Vec<(String, String)> {
    AIS.into_iter()
        .filter(|ai| multi(ai))
        .filter_map(|ai| {
            let own = picks
                .iter()
                .find(|(p, _)| p == ai)
                .map_or(DEFAULT_ID, |(_, id)| id.as_str());
            let listed = a.of(ai).is_some_and(|x| x.knows(own));
            let id = if listed { own } else { a.active_id(ai) };
            (id != DEFAULT_ID).then(|| (ai.to_string(), id.to_string()))
        })
        .collect()
}

/// The picks of extra accounts that are not listed any more (rule 1609).
pub fn gone_picks(a: &Accounts, picks: &[(String, String)]) -> Vec<(String, String)> {
    picks
        .iter()
        .filter(|(ai, id)| multi(ai) && id != DEFAULT_ID && a.of(ai).is_some_and(|x| !x.knows(id)))
        .cloned()
        .collect()
}

/// The accounts a tab's variables name (rule 1542), as (ai, id): each variable of [`tab_env`] whose folder is an extra
/// account's (`.../accounts/<ai>/<id>`). What `tabs.json` keeps, so a restored tab runs under them again.
pub fn picks_of_env(env: &[(String, String)]) -> Vec<(String, String)> {
    env.iter()
        .filter_map(|(var, dir)| {
            let ai = AIS
                .into_iter()
                .find(|ai| var_of(ai) == Some(var.as_str()))?;
            let p = Path::new(dir);
            let id = p.file_name()?.to_str()?;
            let parent = p.parent()?;
            let ok = parent.file_name()?.to_str()? == ai
                && parent.parent()?.file_name()?.to_str()? == "accounts"
                && dir_rel(ai, id).is_some();
            ok.then(|| (ai.to_string(), id.to_string()))
        })
        .collect()
}

/// The account variables this process inherited that name an extra account's folder (rule 1607): a Flare started from a
/// Flare tab has them, and they are that tab's, never the user's own home. `get` reads a variable.
pub fn inherited_account_vars(get: &dyn Fn(&str) -> Option<String>) -> Vec<&'static str> {
    AIS.into_iter()
        .filter_map(var_of)
        .filter(|var| {
            get(var).is_some_and(|v| !picks_of_env(&[((*var).to_string(), v)]).is_empty())
        })
        .collect()
}

/// Drops them, so the default accounts are the user's own home: without this "Remove and sign out" on the default
/// account would sign the extra one out. `main` calls it right after the bootstrap, before Flare starts a thread.
pub fn forget_inherited_accounts() {
    for var in inherited_account_vars(&|k| std::env::var(k).ok()) {
        // SAFETY: called once, right after the bootstrap in `main`; Flare has started no other thread yet.
        unsafe { std::env::remove_var(var) };
    }
}

// ---- the active folders the usage sources read ----

static ACTIVE: RwLock<[Option<PathBuf>; 2]> = RwLock::new([None, None]);

fn slot(ai: &str) -> Option<usize> {
    match ai {
        "claude" => Some(0),
        "codex" => Some(1),
        _ => None,
    }
}

/// The window sets the folder of the account in use (`None` for the default account): the quick view's sources read
/// that account's login only (rule 1536), never another.
pub fn set_active_dir(ai: &str, dir: Option<PathBuf>) {
    if let Some(i) = slot(ai) {
        ACTIVE.write().unwrap_or_else(PoisonError::into_inner)[i] = dir;
    }
}

/// The folder of `ai`'s account in use, when it is an extra account.
pub fn active_dir(ai: &str) -> Option<PathBuf> {
    slot(ai).and_then(|i| ACTIVE.read().unwrap_or_else(PoisonError::into_inner)[i].clone())
}

// ---- reading an account ----

/// What was read of an account.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountRead {
    pub email: Option<Email>,
    pub plan: Option<String>,
    /// The account's login file is there (Claude's `.credentials.json`, Codex's `auth.json`; agy: it named an email).
    /// Open tabs are moved to an extra account only once it is (rule 1544): a session started with no login would
    /// stop at the sign-in.
    pub login: bool,
}

/// Claude's folder and its `.claude.json` for an account: the default account's are `~/.claude` and `~/.claude.json`
/// (or the folder `CLAUDE_CONFIG_DIR` names, with its own `.claude.json`); an extra account's are its folder and
/// `<folder>/.claude.json`.
pub fn claude_paths(home: &Path, dir: Option<&Path>, env_dir: Option<&Path>) -> (PathBuf, PathBuf) {
    match dir.or(env_dir) {
        Some(d) => (d.to_path_buf(), d.join(".claude.json")),
        None => (home.join(".claude"), home.join(".claude.json")),
    }
}

/// The keychain item Claude Code keeps an account's login in on macOS (rule 1921): an extra account's is named after its
/// folder, the `CLAUDE_CONFIG_DIR` its tabs get ([`tab_env`]); the default account's after the person's own
/// `CLAUDE_CONFIG_DIR` (`env_dir`), if any.
pub fn claude_service(profile: &Path, id: &str, env_dir: Option<&std::ffi::OsStr>) -> String {
    match account_dir(profile, "claude", id) {
        Some(d) => crate::claude_keychain::service_for(Some(d.as_os_str())),
        None => crate::claude_keychain::service_for(env_dir),
    }
}

/// The keychain item an account's login is in now (macOS, rule 1936), `live` being the account the live switch made live
/// (None before any switch): the live account's is the live item "Claude Code-credentials" (live mode runs tabs without
/// `CLAUDE_CONFIG_DIR`), every other account's is its parked folder's, the default account's included; before any switch,
/// [`claude_service`].
pub fn claude_service_now(
    profile: &Path,
    id: &str,
    live: Option<&str>,
    env_dir: Option<&std::ffi::OsStr>,
) -> String {
    match live {
        Some(l) if l == id => crate::claude_keychain::service_for(None),
        Some(_) => crate::claude_keychain::service_for(Some(
            crate::live_switch::parked_dir(profile, id).as_os_str(),
        )),
        None => claude_service(profile, id, env_dir),
    }
}

/// Whether a Claude account's status runs with no `CLAUDE_CONFIG_DIR` at all (rule 1937): the live account's on a Mac
/// (`keychain`), where setting the variable to any folder, `~/.claude` too, makes Claude Code read a suffixed item and
/// not the live one. Windows reads the same file either way and keeps the variable as before.
pub fn claude_status_unset(id: &str, live: Option<&str>, keychain: bool) -> bool {
    keychain && live == Some(id)
}

/// Whether a Claude account has a login, and the plan its credentials name (rules 1536 and 1921): its
/// `.credentials.json` (`creds`: Windows, Linux, a Mac's plain-file fallback), else on macOS its own keychain item
/// (`service`), whose attributes alone tell it is there. The item's secret is read for the plan only when `want_plan`
/// and the item is there, through the program Claude Code writes it with (no prompt); only the plan is kept.
/// BLOCKING (a file read; macOS: a keychain query and maybe a program run).
pub fn claude_login(
    creds: &Path,
    kc: &dyn crate::claude_keychain::Keychain,
    service: Option<&str>,
    want_plan: bool,
) -> (bool, Option<String>) {
    // sync-ok: the accounts worker, never the UI thread
    if creds.is_file() {
        let plan = want_plan
            // sync-ok: the accounts worker, never the UI thread
            .then(|| std::fs::read_to_string(creds).ok())
            .flatten()
            .and_then(|t| crate::usage_api::plan_from(&t));
        return (true, plan);
    }
    let Some(service) = service else {
        return (false, None);
    };
    if !crate::claude_keychain::present(kc, service) {
        return (false, None);
    }
    let plan = want_plan
        .then(|| kc.secret(service))
        .flatten()
        .and_then(|t| crate::usage_api::plan_from(&t));
    (true, plan)
}

/// Deletes a removed Claude account's keychain item (macOS, rule 1923): the one named after its folder `acct`, never
/// the default account's. A failure is logged (no secret is in it) and the folder still goes.
pub fn forget_claude_login(
    kc: &dyn crate::claude_keychain::Keychain,
    acct: &Path,
) -> Result<usize, String> {
    let service = crate::claude_keychain::service_for(Some(acct.as_os_str()));
    match crate::claude_keychain::delete_extra(kc, &service) {
        Ok(n) => {
            log::info!("accounts: a removed Claude account's keychain login deleted ({n} item(s))");
            Ok(n)
        }
        Err(e) => {
            log::warn!(
                "accounts: a removed Claude account's keychain login could not be deleted: {e}"
            );
            Err(e)
        }
    }
}

/// The email and plan in a `.claude.json`'s `oauthAccount` (`emailAddress`, `planDisplayName`). Nothing else of the
/// file is kept.
pub fn claude_account_from(json: &str) -> AccountRead {
    let Ok(v) = serde_json::from_str::<Value>(json) else {
        return AccountRead::default();
    };
    let o = v.get("oauthAccount");
    AccountRead {
        email: o
            .and_then(|o| o.get("emailAddress"))
            .and_then(Value::as_str)
            .and_then(Email::new),
        plan: o
            .and_then(|o| o.get("planDisplayName"))
            .and_then(Value::as_str)
            .and_then(flare_settings::accounts::clean_plan),
        login: false,
    }
}

/// The email and plan in Codex's `auth.json`: its `tokens.id_token`'s claims, read locally (`email`, and the ChatGPT
/// plan under `https://api.openai.com/auth`). The tokens themselves are dropped unread.
pub fn codex_account_from(auth: &str) -> AccountRead {
    let Ok(v) = serde_json::from_str::<Value>(auth) else {
        return AccountRead::default();
    };
    let Some(c) = v
        .pointer("/tokens/id_token")
        .and_then(Value::as_str)
        .and_then(crate::codex_usage::jwt_claims)
    else {
        return AccountRead::default();
    };
    AccountRead {
        email: c.get("email").and_then(Value::as_str).and_then(Email::new),
        plan: c
            .pointer("/https:~1~1api.openai.com~1auth/chatgpt_plan_type")
            .and_then(Value::as_str)
            .map(crate::codex_usage::plan_name)
            .and_then(|p| flare_settings::accounts::clean_plan(&p)),
        login: false,
    }
}

/// The email in `agy login --status`'s words: "Signed in as <email> (Google OAuth).".
pub fn agy_email_from(out: &str) -> Option<Email> {
    let rest = out.split("Signed in as ").nth(1)?;
    let end = rest
        .find(" (")
        .or_else(|| rest.find('\n'))
        .unwrap_or(rest.len());
    Email::new(rest[..end].trim_end_matches('.'))
}

// ---- the status ----

/// Claude's status from `claude auth status`'s JSON (rule 1536): `loggedIn` true is Signed in; false with a
/// credentials file is Login expired (it was signed in and the login no longer works); false with none is Signed out.
/// Words that are not its JSON read as Signed out only with no credentials file, else Login expired.
pub fn claude_status_from(out: &str, creds_there: bool) -> Status {
    let logged = serde_json::from_str::<Value>(out.trim())
        .ok()
        .and_then(|v| v.get("loggedIn").and_then(Value::as_bool));
    match logged {
        Some(true) => Status::SignedIn,
        _ if creds_there => Status::Expired,
        _ => Status::SignedOut,
    }
}

/// [`claude_status_from`] with the account's keychain item (`service`, macOS only) counted as a credentials file, the
/// same item [`claude_login`] reads (rule 1921), the default account's included. BLOCKING (a keychain query,
/// attributes only, made only when the file is not there).
pub fn claude_status_with(
    out: &str,
    file_there: bool,
    kc: &dyn crate::claude_keychain::Keychain,
    service: Option<&str>,
) -> Status {
    let creds = file_there || service.is_some_and(|s| crate::claude_keychain::present(kc, s));
    claude_status_from(out, creds)
}

/// Codex's status from `codex login status` (rule 1536): "Logged in" is Signed in; otherwise Login expired with an
/// `auth.json`, Signed out without one.
pub fn codex_status_from(out: &str, auth_there: bool) -> Status {
    let lower = out.to_ascii_lowercase();
    if lower.contains("logged in") && !lower.contains("not logged in") {
        Status::SignedIn
    } else if auth_there {
        Status::Expired
    } else {
        Status::SignedOut
    }
}

/// What the AI's own program says of a login (rule 1617): signed in, signed out, or None for anything else it prints.
/// Stricter than the statuses above, which read an error as signed out.
pub fn login_word(ai: &str, out: &str) -> Option<bool> {
    if ai == "claude" {
        let v = serde_json::from_str::<Value>(out.trim()).ok()?;
        return v.get("loggedIn").and_then(Value::as_bool);
    }
    let lower = out.to_ascii_lowercase();
    if lower.contains("not logged in") {
        Some(false)
    } else {
        lower.contains("logged in").then_some(true)
    }
}

/// agy's status from `agy login --status`: "Signed in as" is Signed in; anything else Signed out.
pub fn agy_status_from(out: &str) -> Status {
    if out.contains("Signed in as") {
        Status::SignedIn
    } else {
        Status::SignedOut
    }
}

/// The arguments of the AI's own sign-out (rule 1600; `claude auth logout --help` and `codex logout --help`, read
/// 2026-12-14). None for agy: its login is in Windows' Credential Manager, which Flare never touches.
pub fn sign_out_args(ai: &str) -> Option<&'static [&'static str]> {
    match ai {
        "claude" => Some(&["auth", "logout"]),
        "codex" => Some(&["logout"]),
        _ => None,
    }
}

/// How a sign-out runs: in the user's own home (no account variable is set), and for Claude with the key and token
/// variables taken out, as its status check does.
pub fn sign_out_opts(ai: &str) -> crate::agy_usage::RunOpts {
    crate::agy_usage::RunOpts {
        remove: if ai == "claude" {
            CLAUDE_TOKEN_VARS.to_vec()
        } else {
            Vec::new()
        },
        ..Default::default()
    }
}

/// Signs the default account out with the AI's own command (rule 1600). `read` and `check` look at the same home: an
/// account they both find no login for is out already, and the program's own word, good or bad, never counts against
/// them. The files alone do not say it: Codex can keep its login in the system's keyring. The error is a line for the
/// row, in Flare's words: the program's output is never shown or logged.
pub fn sign_out_with(
    ai: &str,
    program: Option<&Path>,
    read: &dyn Fn() -> AccountRead,
    check: &dyn Fn() -> Status,
    max: Duration,
) -> Result<(), String> {
    let name = crate::settings_ctl::ai_name(ai);
    let not = |why: &str| Err(format!("{name} was not signed out: {why}."));
    let Some(args) = sign_out_args(ai) else {
        return not("Flare does not sign it out");
    };
    let there = || {
        let r = read();
        r.login || r.email.is_some()
    };
    let files = there();
    if !files && check() == Status::SignedOut {
        return Ok(());
    }
    let Some(program) = program else {
        return not(&format!(
            "its program was not found on {}",
            flare_settings::accounts::THIS_COMPUTER
        ));
    };
    match crate::agy_usage::run_with(program, args, &sign_out_opts(ai), max) {
        // Its files went with the login (for Claude they always tell: what is left then is a key the user set up).
        Ok((Some(0), _)) if (files || ai == "claude") && !there() => Ok(()),
        _ if check() == Status::SignedOut => Ok(()),
        Ok((Some(0), _)) => not("its login is still there"),
        Ok(_) => not("its sign-out failed"),
        Err(crate::usage_api::Failure::Network) => not("it did not answer in time"),
        Err(_) => not("its program did not start"),
    }
}

/// A program on PATH (each of `names` in each folder), else `fallback` when it is a file.
pub fn program_on(
    path_var: Option<&std::ffi::OsStr>,
    names: &[&str],
    fallback: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(pv) = path_var {
        for dir in std::env::split_paths(pv) {
            for n in names {
                let p = dir.join(n);
                // sync-ok: the accounts worker, never the UI thread
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    // sync-ok: the accounts worker, never the UI thread
    fallback.filter(|p| p.is_file())
}

/// This PC's program for `ai` (`claude`, `codex`; agy through `agy_usage`).
pub(crate) fn program_here(ai: &str, home: Option<&Path>) -> Option<PathBuf> {
    let path = std::env::var_os("PATH");
    match ai {
        "claude" => program_on(
            path.as_deref(),
            if cfg!(windows) {
                &["claude.exe", "claude.cmd"]
            } else {
                &["claude"]
            },
            home.map(|h| {
                h.join(".local").join("bin").join(if cfg!(windows) {
                    "claude.exe"
                } else {
                    "claude"
                })
            }),
        ),
        "codex" => program_on(
            path.as_deref(),
            if cfg!(windows) {
                &["codex.exe", "codex.cmd"]
            } else {
                &["codex"]
            },
            None,
        ),
        "agy" => crate::agy_usage::agy_program_here(),
        _ => None,
    }
}

/// The chat's `claude`. A worker's: it reads the disk.
#[cfg(any(test, feature = "chat"))]
#[cfg_attr(not(feature = "chat"), allow(dead_code))] // the tests give a stand-in
pub(crate) fn claude_here(home: &Path) -> Option<PathBuf> {
    program_here("claude", Some(home))
}

/// The chat's `codex`, the same way.
#[cfg(any(test, feature = "chat"))]
#[cfg_attr(not(feature = "chat"), allow(dead_code))] // the tests give a stand-in
pub(crate) fn codex_here() -> Option<PathBuf> {
    program_here("codex", None)
}

/// The person said yes to this very folder in Claude Code itself, whose settings are in `config` (an extra account's
/// `CLAUDE_CONFIG_DIR`) or in the home folder. A worker's: it reads the disk.
#[cfg(any(test, feature = "chat"))]
pub(crate) fn claude_trusts(config: Option<&Path>, home: &Path, folder: &str) -> bool {
    use flare_settings::chat_prefs::folder_key;
    let file = config.unwrap_or(home).join(".claude.json");
    let Ok(Some(text)) = text_at(&file) else {
        return false;
    };
    let Ok(all) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    let key = folder_key(folder);
    let projects = all["projects"].as_object().into_iter().flatten();
    !key.is_empty()
        && projects
            .filter(|(f, _)| folder_key(f) == key)
            .any(|(_, p)| p["hasTrustDialogAccepted"] == true)
}

// ---- the shared setup ----

/// What an AI's account shares with the user's own folder: (folders, files).
pub fn shared_of(ai: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match ai {
        "claude" => (&CLAUDE_SHARED_DIRS, &CLAUDE_SHARED_FILES),
        "codex" => (&CODEX_SHARED_DIRS, &CODEX_SHARED_FILES),
        _ => (&[], &[]),
    }
}

/// What an AI's accounts share of their conversations with the user's own folder (rule 1543): (folders, files).
pub fn history_of(ai: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match ai {
        "claude" => (&CLAUDE_HISTORY_DIRS, &CLAUDE_HISTORY_FILES),
        "codex" => (&CODEX_HISTORY_DIRS, &CODEX_HISTORY_FILES),
        _ => (&[], &[]),
    }
}

/// A free name for `name` kept aside in `acct` (`<name>.own`, `<name>.own-2`, ...).
pub(crate) fn aside_name(acct: &Path, name: &str) -> PathBuf {
    let first = acct.join(format!("{name}{OWN_SUFFIX}"));
    // sync-ok: the accounts worker or a tab's start worker
    if !first.exists() && !is_link(&first) {
        return first;
    }
    (2..)
        .map(|n| acct.join(format!("{name}{OWN_SUFFIX}-{n}")))
        // sync-ok: the accounts worker or a tab's start worker
        .find(|p| !p.exists() && !is_link(p))
        .unwrap_or_else(|| acct.join(format!("{name}{OWN_SUFFIX}-x")))
}

/// Links an account's conversations back to the user's own folder `main` (rule 1543), so every account of the AI sees
/// the same sessions: each history folder that exists in `main` becomes a junction (a symbolic link on macOS). A real
/// folder the account made before the sharing is first renamed aside inside the account's folder
/// (`projects.own`), never merged and never moved into `main`. Each history file is hard linked once, when the
/// account has none (another drive: not shared); one it has is left as it is, so no line is ever lost. Nothing in
/// `main` is ever written, moved or removed.
pub fn link_history(ai: &str, main: &Path, acct: &Path) -> std::io::Result<()> {
    let (dirs, files) = history_of(ai);
    // sync-ok: the accounts worker or a tab's start worker
    std::fs::create_dir_all(acct)?;
    for d in dirs {
        let from = main.join(d);
        let to = acct.join(d);
        // sync-ok: the accounts worker or a tab's start worker
        if !from.is_dir() {
            continue;
        }
        if is_link(&to) {
            // sync-ok: the accounts worker or a tab's start worker
            if to.is_dir() {
                continue;
            }
            remove_link(&to)?;
        // sync-ok: the accounts worker or a tab's start worker
        } else if to.exists() {
            // sync-ok: the account folder's own names only
            std::fs::rename(&to, aside_name(acct, d))?;
        }
        dir_link(&from, &to)?;
    }
    for f in files {
        let from = main.join(f);
        let to = acct.join(f);
        // sync-ok: the accounts worker or a tab's start worker
        if !from.is_file() || to.exists() || is_link(&to) {
            continue;
        }
        // sync-ok: the accounts worker or a tab's start worker; another drive: not shared
        let _ = std::fs::hard_link(&from, &to);
    }
    Ok(())
}

/// One linking, relinking or removal of an account folder at a time in this process (rule 1545): two workers linking
/// the same folder at once could set aside a junction the other is making.
static LINKING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Whether `p` is a link of any kind (a symbolic link or a junction), never followed.
pub fn is_link(p: &Path) -> bool {
    // sync-ok: the accounts worker, never the UI thread
    let Ok(m) = std::fs::symlink_metadata(p) else {
        return false;
    };
    if m.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    false
}

/// Links `acct` back to the user's own folder `main` (rule 1539): each shared folder that exists in `main` and is not
/// in `acct` yet becomes a junction (a symbolic link on macOS); each shared file of `main` is linked again (a hard link,
/// else a copy), so the user's own file wins. Nothing in `main` is written, moved or removed here. A shared
/// name in `acct` that is a real folder (not a link) is left as it is. Claude's settings are not linked here but by
/// [`share_settings`], which can carry a change into `main` (rule 1625), and a `CLAUDE.md` or `keybindings.json` the
/// account changed is kept aside.
pub fn link_shared(ai: &str, main: &Path, acct: &Path) -> std::io::Result<()> {
    let (dirs, files) = shared_of(ai);
    // sync-ok: the accounts worker or a tab's start worker
    std::fs::create_dir_all(acct)?;
    for d in dirs {
        let from = main.join(d);
        let to = acct.join(d);
        // sync-ok: the accounts worker or a tab's start worker
        if !from.is_dir() {
            continue;
        }
        if is_link(&to) {
            // sync-ok: the accounts worker or a tab's start worker
            if to.is_dir() {
                continue;
            }
            // A link whose folder is gone: made again.
            remove_link(&to)?;
        } else if to.exists() {
            continue;
        }
        dir_link(&from, &to)?;
    }
    for f in files {
        if ai == "claude" {
            // One bad file (a link to nothing) never stops the others or a new account.
            if !SETTINGS.contains(f)
                && let Err(e) = link_plain(main, acct, f)
            {
                log::warn!(
                    "accounts: {f} of a Claude account is not linked: {}",
                    e.kind()
                );
            }
            continue;
        }
        let from = main.join(f);
        let to = acct.join(f);
        // sync-ok: the accounts worker or a tab's start worker
        if !from.is_file() {
            continue;
        }
        if is_link(&to) {
            remove_link(&to)?;
        // sync-ok: the accounts worker or a tab's start worker
        } else if to.is_file() {
            // sync-ok: the account folder's own name only; the user's file is never touched
            std::fs::remove_file(&to)?;
        }
        // sync-ok: the accounts worker or a tab's start worker
        if std::fs::hard_link(&from, &to).is_err() {
            // sync-ok: another drive: a copy, made again before the next session
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// How long a seed waits for a Claude that is saving its `.claude.json` (a save takes a few ms), in steps of 25 ms.
const SEED_WAIT_STEPS: u32 = 20;

/// Whether `v` is what Claude writes by itself where nothing was chosen: nothing, false or empty.
fn no_choice(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null | Value::Bool(false)) => true,
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::Object(o)) => o.is_empty(),
        Some(_) => false,
    }
}

/// Adds the MCP servers of `from` that `to` has no server of the same name for.
fn fill_servers(from: &JsonMap, to: &mut JsonMap) {
    let Some(servers) = from.get("mcpServers").and_then(Value::as_object) else {
        return;
    };
    if servers.is_empty() {
        return;
    }
    let own = to
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(JsonMap::new()));
    if let Some(own) = own.as_object_mut() {
        for (name, server) in servers {
            own.entry(name.as_str()).or_insert_with(|| server.clone());
        }
    }
}

/// Adds the rejected API keys of `from` that `to` neither approved nor rejected (rule 1623).
fn fill_rejected_keys(from: &JsonMap, to: &mut JsonMap) {
    let words = |v: Option<&Value>| -> Vec<String> {
        v.and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    };
    const KEY: &str = "customApiKeyResponses";
    let own = |list: &str| words(to.get(KEY).and_then(|r| r.get(list)));
    let (approved, rejected) = (own("approved"), own("rejected"));
    let new: Vec<_> = words(from.get(KEY).and_then(|r| r.get("rejected")))
        .into_iter()
        .filter(|k| !approved.contains(k) && !rejected.contains(k))
        .map(Value::String)
        .collect();
    if new.is_empty() {
        return;
    }
    let own = to
        .entry(KEY)
        .or_insert_with(|| serde_json::json!({"approved": [], "rejected": []}));
    if let Some(own) = own.as_object_mut() {
        let list = own
            .entry("rejected")
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(list) = list.as_array_mut() {
            list.extend(new);
        }
    }
}

/// Fills one folder's entry (`projects.<path>`) from the default account's.
fn fill_folder(from: &JsonMap, to: &mut JsonMap) {
    let yes = |m: &JsonMap, k: &str| m.get(k).and_then(Value::as_bool) == Some(true);
    const TRUST: &str = "hasTrustDialogAccepted";
    if yes(from, TRUST) && no_choice(to.get(TRUST)) {
        to.insert(TRUST.to_string(), Value::Bool(true));
    }
    const TOOLS: &str = "allowedTools";
    if let Some(tools) = from.get(TOOLS)
        && !no_choice(Some(tools))
        && no_choice(to.get(TOOLS))
    {
        to.insert(TOOLS.to_string(), tools.clone());
    }
    fill_servers(from, to);
    // Claude never writes this one by itself: an empty list is a server turned on again.
    const OFF: &str = "disabledMcpServers";
    if let Some(off) = from.get(OFF)
        && !no_choice(Some(off))
        && !to.contains_key(OFF)
    {
        to.insert(OFF.to_string(), off.clone());
    }
    // One question with two flags: an answer of either kind is the account's own.
    const INCLUDES: [&str; 2] = [
        "hasClaudeMdExternalIncludesApproved",
        "hasClaudeMdExternalIncludesWarningShown",
    ];
    if INCLUDES.iter().any(|k| yes(from, k)) && INCLUDES.iter().all(|k| no_choice(to.get(*k))) {
        for k in INCLUDES {
            to.insert(k.to_string(), Value::Bool(yes(from, k)));
        }
    }
}

/// The user's own choices about Claude's screen (rule 1633), only where the account has no answer of its own: here a
/// `false` is an answer, so a key that is there is never replaced.
fn fill_ui_choices(from: &JsonMap, to: &mut JsonMap) {
    // Claude opens its diff panel ("files changed") by itself at the first edit in a wide terminal unless this is false
    // (seen with 2.1.347). Only the closed state is carried: open is Claude's own default.
    const DIFF: &str = "diffSidebarOpen";
    if from.get(DIFF) == Some(&Value::Bool(false)) && !to.contains_key(DIFF) {
        to.insert(DIFF.to_string(), Value::Bool(false));
    }
    // "Auto-connect to IDE" in `/config`: either answer.
    const IDE: &str = "autoConnectIde";
    if let Some(v @ Value::Bool(_)) = from.get(IDE)
        && !to.contains_key(IDE)
    {
        to.insert(IDE.to_string(), v.clone());
    }
}

/// Fills an extra account's `.claude.json` (`to`) with the setup of the default account's (`from`), rule 1624: only what
/// `to` lacks, and only the names written here. Anything tied to a login, an id or a cache is not one of them.
fn fill_claude_setup(from: &JsonMap, to: &mut JsonMap) {
    fill_rejected_keys(from, to);
    fill_ui_choices(from, to);
    const DONE: &str = "hasCompletedOnboarding";
    if from.get(DONE) == Some(&Value::Bool(true)) && no_choice(to.get(DONE)) {
        to.insert(DONE.to_string(), Value::Bool(true));
    }
    fill_servers(from, to);
    let Some(folders) = from.get("projects").and_then(Value::as_object) else {
        return;
    };
    let mut own = match to.get("projects") {
        None => JsonMap::new(),
        Some(Value::Object(o)) => o.clone(),
        Some(_) => return,
    };
    for (path, folder) in folders {
        let Some(folder) = folder.as_object() else {
            continue;
        };
        let mut entry = match own.get(path) {
            None => JsonMap::new(),
            Some(Value::Object(o)) => o.clone(),
            Some(_) => continue,
        };
        fill_folder(folder, &mut entry);
        if !entry.is_empty() {
            own.insert(path.clone(), Value::Object(entry));
        }
    }
    if !own.is_empty() {
        to.insert("projects".to_string(), Value::Object(own));
    }
}

/// Claude Code's own lock on a `.claude.json`: the folder `.claude.json.lock` beside it, made before a save and removed
/// after it (seen with 2.1.347). Claude waits about 1.3 s for one that is held, and takes over one left behind.
struct ClaudeLock(PathBuf);

impl ClaudeLock {
    /// None while another program holds it. One that is there is never taken away.
    fn take(file: &Path) -> std::io::Result<Option<ClaudeLock>> {
        let mut name = file.as_os_str().to_os_string();
        name.push(".lock");
        let lock = PathBuf::from(name);
        for step in 0..SEED_WAIT_STEPS {
            if step > 0 {
                // sync-ok: the accounts worker or a tab's start worker
                std::thread::sleep(Duration::from_millis(25));
            }
            // sync-ok: the accounts worker or a tab's start worker
            match std::fs::create_dir(&lock) {
                Ok(()) => return Ok(Some(ClaudeLock(lock))),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    }
}

impl Drop for ClaudeLock {
    fn drop(&mut self) {
        // sync-ok: the accounts worker or a tab's start worker
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// The text of `file`, or None when there is no such file.
pub(crate) fn text_at(file: &Path) -> std::io::Result<Option<String>> {
    // sync-ok: the accounts worker or a tab's start worker
    match std::fs::read_to_string(file) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Gives an extra Claude account the setup of the default one (rule 1624): the first-run screens count as done, a
/// folder trusted there is trusted here, the user's MCP servers and rejected API keys (rule 1623) are here too, and so
/// are the user's choices about Claude's screen (rule 1633).
/// `main_json`, the default account's `.claude.json`, is only read. True when the account's file was written.
///
/// The account's file can belong to a running Claude, so it is read and written under Claude's own lock, and not at all
/// when that stays held: the next relink does it. A file that is not JSON, or that is a link, is left alone.
pub fn seed_claude_setup(main_json: &Path, acct: &Path) -> std::io::Result<bool> {
    seed_claude_setup_with(main_json, acct, &mut || {})
}

/// [`seed_claude_setup`], with `before_save` run just before the account's file is looked at for the last time (a test
/// seam).
fn seed_claude_setup_with(
    main_json: &Path,
    acct: &Path,
    before_save: &mut dyn FnMut(),
) -> std::io::Result<bool> {
    let Some(Ok(Value::Object(main))) = text_at(main_json)?.map(|t| serde_json::from_str(&t))
    else {
        return Ok(false);
    };
    let dest = acct.join(".claude.json");
    // sync-ok: the accounts worker or a tab's start worker
    if !acct.is_dir() || is_link(&dest) {
        return Ok(false);
    }
    let Some(_lock) = ClaudeLock::take(&dest)? else {
        log::info!("accounts: a Claude account's setup waits, its file is in use");
        return Ok(false);
    };
    let tmp = acct.join(".claude.json.flare.tmp");
    // Claude saves without its lock when it ends: a file that changed since it was read is read again.
    for _ in 0..3 {
        let old = text_at(&dest)?;
        let own = match old.as_deref().map(serde_json::from_str::<Value>) {
            None => JsonMap::new(),
            Some(Ok(Value::Object(own))) => own,
            Some(_) => return Ok(false),
        };
        let mut new = own.clone();
        fill_claude_setup(&main, &mut new);
        if new == own {
            return Ok(false);
        }
        let text = serde_json::to_string_pretty(&new).map_err(std::io::Error::other)?;
        write_owner_only(&tmp, &text)?;
        before_save();
        let saved = match old {
            // A link never replaces a file that came meanwhile, a rename would.
            // sync-ok: the accounts worker or a tab's start worker
            None => match std::fs::hard_link(&tmp, &dest) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                r => r.map(|()| true),
            },
            Some(old) => match text_at(&dest) {
                // sync-ok: the accounts worker or a tab's start worker
                Ok(Some(now)) if now == old => std::fs::rename(&tmp, &dest).map(|()| true),
                Ok(_) => Ok(false),
                Err(e) => Err(e),
            },
        };
        // sync-ok: the accounts worker or a tab's start worker; Flare's own temp file
        let _ = std::fs::remove_file(&tmp);
        if saved? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Writes a new file only its owner may read: a `.claude.json` can hold an MCP server's keys, settings an `env`.
pub(crate) fn write_owner_only(path: &Path, text: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write as _;
    // sync-ok: the accounts worker or a tab's start worker; one a crash left behind
    let _ = std::fs::remove_file(path);
    // sync-ok: the accounts worker or a tab's start worker
    let mut f = flare_win::private_file::create_private_new(path)?;
    // sync-ok: the accounts worker or a tab's start worker
    f.write_all(text.as_ref()).and_then(|()| f.sync_all())
}

/// Removes a link itself, never what it points at.
pub(crate) fn remove_link(p: &Path) -> std::io::Result<()> {
    // A junction or a folder link goes with `remove_dir` (it removes the link only), a file link with `remove_file`.
    // sync-ok: the accounts worker
    std::fs::remove_dir(p).or_else(|_| std::fs::remove_file(p)) // sync-ok: the accounts worker
}

/// A folder link: a junction on Windows (no admin needed), a symbolic link elsewhere.
pub fn dir_link(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        junction::make(target, link)
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, link)
    }
}

/// Whether any link is left anywhere under `dir` (links are never followed).
fn any_link_under(dir: &Path) -> bool {
    // sync-ok: the accounts worker
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    rd.flatten().any(|e| {
        let p = e.path();
        // sync-ok: the accounts worker
        is_link(&p) || (p.is_dir() && any_link_under(&p))
    })
}

/// Deletes an extra account's folder (rule 1538): every link at its top level is unlinked on its own first (never
/// followed), Flare checks that no link is left anywhere under it, and only then deletes the folder. A file held open
/// (a session still running under the account) makes it fail, and what is left stays.
pub fn remove_account_dir(acct: &Path) -> std::io::Result<()> {
    // A folder that is a link itself is somebody else's: its content is never listed, unlinked or deleted.
    if is_link(acct) {
        return Err(std::io::Error::other("the account folder is a link"));
    }
    // sync-ok: the accounts worker
    if !acct.exists() {
        return Ok(());
    }
    // sync-ok: the accounts worker
    for e in std::fs::read_dir(acct)?.flatten() {
        let p = e.path();
        if is_link(&p) {
            remove_link(&p)?;
        }
    }
    if any_link_under(acct) {
        return Err(std::io::Error::other(
            "a link is left in the account folder",
        ));
    }
    // sync-ok: the accounts worker, after every link is gone
    std::fs::remove_dir_all(acct)
}

/// `accounts.json` is there and names the accounts of `ai`: a lost or broken list proves no removal (rule 1609).
fn list_reads(profile: &Path, ai: &str) -> bool {
    // sync-ok: the accounts worker
    std::fs::read_to_string(profile.join(flare_settings::accounts::FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v.get(ai).is_some_and(Value::is_object))
}

/// The extra-account folders of `ai` in the profile, by name only (rule 1609). None while `accounts.json` cannot be read:
/// every account's folder would look like a removed one.
fn account_folders(profile: &Path, ai: &str) -> Vec<String> {
    if !multi(ai) || !list_reads(profile, ai) {
        return Vec::new();
    }
    // sync-ok: the accounts worker
    let Ok(rd) = std::fs::read_dir(profile.join("accounts").join(ai)) else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|id| dir_rel(ai, id).is_some())
        .collect()
}

/// Whether any file is under `dir` (links are never followed, and count as one). A folder that cannot be read counts.
fn any_file_under(dir: &Path) -> bool {
    // sync-ok: the accounts worker
    let Ok(rd) = std::fs::read_dir(dir) else {
        return true;
    };
    rd.into_iter().any(|e| {
        let Ok(e) = e else { return true };
        let p = e.path();
        // sync-ok: the accounts worker
        is_link(&p) || !p.is_dir() || any_file_under(&p)
    })
}

/// Whether an account's folder holds conversations of its own (rule 1609): a file in a history folder that is no link
/// to the user's (`projects`; Codex's `sessions` and `archived_sessions`) or in one kept aside (`projects.own`).
fn own_conversations(ai: &str, acct: &Path) -> bool {
    // sync-ok: the accounts worker
    let Ok(rd) = std::fs::read_dir(acct) else {
        return true;
    };
    rd.into_iter()
        .any(|e| e.map_or(true, |e| is_own_history(ai, &e.path())))
}

/// Whether `p`, a name at the top of an account's folder, is a history folder of its own with a file in it.
fn is_own_history(ai: &str, p: &Path) -> bool {
    let names: &[&str] = if ai == "claude" {
        &["projects"]
    } else {
        &CODEX_HISTORY_DIRS
    };
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let history = names
        .iter()
        .any(|n| name == *n || name.starts_with(&format!("{n}{OWN_SUFFIX}")));
    history && !is_link(p) && any_file_under(p)
}

/// Takes a removed account's folder away (rule 1602): its login, its links and all the rest. Conversations that are only
/// there (`projects.own`, or a history folder that could not be linked) stay: nothing else has them. So does a shared
/// file kept aside (`settings.json.own`, rule 1625).
pub fn remove_account(ai: &str, acct: &Path) -> std::io::Result<()> {
    // sync-ok: the accounts worker
    if is_link(acct) || !acct.exists() {
        return remove_account_dir(acct);
    }
    // sync-ok: the accounts worker
    let kept = std::fs::read_dir(acct)?.any(|e| e.is_ok_and(|e| is_kept(&e.path())));
    if !kept && !own_conversations(ai, acct) {
        return remove_account_dir(acct);
    }
    // sync-ok: the accounts worker
    for e in std::fs::read_dir(acct)? {
        let p = e?.path();
        if is_link(&p) {
            remove_link(&p)?;
        // sync-ok: the accounts worker
        } else if !p.is_dir() {
            if !is_kept(&p) {
                std::fs::remove_file(&p)?; // sync-ok: the accounts worker
            }
        } else if !is_own_history(ai, &p) {
            remove_account_dir(&p)?;
        }
    }
    log::info!("accounts: what only a removed {ai} account had stays in its folder");
    Ok(())
}

/// Whether an account's folder holds a login, or may: a file that cannot be read counts as one (rule 1609). Nothing of
/// the files is kept.
fn may_hold_login(ai: &str, acct: &Path) -> bool {
    // sync-ok: the accounts worker
    let there = |n: &str| std::fs::symlink_metadata(acct.join(n)).is_ok();
    if ai != "claude" {
        return there("auth.json");
    }
    if there(".credentials.json") {
        return true;
    }
    if !there(".claude.json") {
        return false;
    }
    // Where the login itself is in the system's keychain (macOS), this file still names its account.
    // sync-ok: the accounts worker
    std::fs::read_to_string(acct.join(".claude.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_none_or(|v| {
            !v.is_object()
                || ["oauthAccount", "primaryApiKey"]
                    .iter()
                    .any(|k| v.get(k).is_some_and(|x| !x.is_null()))
        })
}

/// Deletes the folder a program made again for a removed account (rule 1609), links first. False, and nothing is
/// touched, when it holds conversations or a login, or may: `signed_out` is asked last, for a login no file shows.
pub fn remove_ghost_dir(
    ai: &str,
    acct: &Path,
    signed_out: &dyn Fn() -> bool,
) -> std::io::Result<bool> {
    // sync-ok: the accounts worker
    if !is_link(acct) && !acct.exists() {
        return Ok(true);
    }
    if is_link(acct) || may_hold_login(ai, acct) || own_conversations(ai, acct) || !signed_out() {
        return Ok(false);
    }
    // A settings copy kept aside when the account was removed stays (rule 1625).
    remove_account(ai, acct).map(|()| true)
}

#[cfg(windows)]
mod junction {
    //! A directory junction (a mount point reparse point), which any user may make: `FSCTL_SET_REPARSE_POINT` on a new
    //! empty folder.
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_WRITE,
        OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().collect()
    }

    pub fn make(target: &Path, link: &Path) -> std::io::Result<()> {
        let target = std::path::absolute(target)?;
        let mut t = target.as_os_str().to_string_lossy().into_owned();
        if let Some(rest) = t.strip_prefix(r"\\?\") {
            t = rest.to_string();
        }
        let print: Vec<u16> = t.encode_utf16().collect();
        let sub: Vec<u16> = format!(r"\??\{t}").encode_utf16().collect();
        // sync-ok: the accounts worker or a tab's start worker
        std::fs::create_dir(link)?;
        let done = set_point(link, &sub, &print);
        if done.is_err() {
            // sync-ok: the empty folder just made, nothing else
            let _ = std::fs::remove_dir(link);
        }
        done
    }

    fn set_point(link: &Path, sub: &[u16], print: &[u16]) -> std::io::Result<()> {
        let sub_b = sub.len() * 2;
        let print_b = print.len() * 2;
        // The path buffer: the substitute name, a NUL, the print name, a NUL.
        let path_len = sub_b + 2 + print_b + 2;
        let data_len = 8 + path_len;
        let mut buf: Vec<u8> = Vec::with_capacity(8 + data_len);
        buf.extend_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
        buf.extend_from_slice(&(data_len as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&(sub_b as u16).to_le_bytes());
        buf.extend_from_slice(&((sub_b + 2) as u16).to_le_bytes());
        buf.extend_from_slice(&(print_b as u16).to_le_bytes());
        for u in sub.iter().chain(&[0u16]).chain(print).chain(&[0u16]) {
            buf.extend_from_slice(&u.to_le_bytes());
        }
        let mut name = wide(link.as_os_str());
        name.push(0);
        // SAFETY: `name` is a NUL-terminated wide string that lives across the call; the other arguments are plain
        // flags and null pointers the API allows.
        let h = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        let mut got = 0u32;
        // SAFETY: `h` is the live handle just opened; `buf` is the whole reparse buffer and outlives the call; no
        // output buffer is asked for.
        let ok = unsafe {
            DeviceIoControl(
                h,
                FSCTL_SET_REPARSE_POINT,
                buf.as_ptr().cast(),
                buf.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut got,
                std::ptr::null_mut(),
            )
        };
        let err = std::io::Error::last_os_error();
        // SAFETY: the handle is owned here and closed once.
        unsafe {
            CloseHandle(h);
        }
        if ok == 0 { Err(err) } else { Ok(()) }
    }
}

// ---- the avatar ----

/// Copies a picture into Flare's data as the account's avatar (rule 1541): read (PNG or JPG, at most
/// [`AVATAR_MAX_BYTES`]), cropped to its centre square, scaled to [`AVATAR_PX`] and written as PNG at `dest`. The
/// picked file itself is never changed.
pub fn import_avatar(src: &Path, dest: &Path) -> Result<(), String> {
    // sync-ok: the accounts worker, never the UI thread
    let size = std::fs::metadata(src)
        .map_err(|_| "The picture could not be read.".to_string())?
        .len();
    if size > AVATAR_MAX_BYTES {
        return Err("The picture is too large.".into());
    }
    // sync-ok: the accounts worker, never the UI thread
    let bytes = std::fs::read(src).map_err(|_| "The picture could not be read.".to_string())?;
    let img = image::load_from_memory(&bytes)
        .map_err(|_| "That file is not a PNG or JPG picture.".to_string())?;
    let side = img.width().min(img.height());
    if side == 0 {
        return Err("That file is not a PNG or JPG picture.".into());
    }
    let x = (img.width() - side) / 2;
    let y = (img.height() - side) / 2;
    let square = img.crop_imm(x, y, side, side);
    let out = square.resize_exact(AVATAR_PX, AVATAR_PX, image::imageops::FilterType::Lanczos3);
    if let Some(parent) = dest.parent() {
        // sync-ok: the accounts worker, never the UI thread
        std::fs::create_dir_all(parent)
            .map_err(|_| "The picture could not be saved.".to_string())?;
    }
    let mut png = Vec::new();
    out.to_rgba8()
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|_| "The picture could not be saved.".to_string())?;
    // A whole file or none: a temp file renamed over the old picture.
    let tmp = dest.with_extension("png.tmp");
    // sync-ok: the accounts worker, never the UI thread
    std::fs::write(&tmp, &png)
        // sync-ok: the accounts worker, never the UI thread
        .and_then(|()| std::fs::rename(&tmp, dest))
        .map_err(|_| {
            // sync-ok: the accounts worker; Flare's own temp file
            let _ = std::fs::remove_file(&tmp);
            "The picture could not be saved.".to_string()
        })
}

// ---- an account whose sign-in never finished ----

/// Whether an account's folder has a login (rule 1617).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Login {
    /// None, for sure: no file shows one, and the AI's own program says signed out.
    No,
    /// One is there, or was: a file of it, a conversation of the account's own, or the program's word.
    Yes,
    /// The program is missing, did not answer or said something else.
    Unsure,
}

/// Looks for a login in an account's folder: its files first, then `word`, the AI's own program (a login in the
/// system's keyring has no file). A folder that is a link or cannot be looked at is never sure.
fn login_in(ai: &str, acct: &Path, word: &dyn Fn() -> Option<bool>) -> Login {
    // sync-ok: the accounts worker
    if let Err(e) = std::fs::symlink_metadata(acct) {
        return match e.kind() {
            std::io::ErrorKind::NotFound => Login::No,
            _ => Login::Unsure,
        };
    }
    if is_link(acct) {
        return Login::Unsure;
    }
    if may_hold_login(ai, acct) || own_conversations(ai, acct) {
        return Login::Yes;
    }
    match word() {
        Some(false) => Login::No,
        Some(true) => Login::Yes,
        None => Login::Unsure,
    }
}

// ---- the door ----

/// Everything the accounts touch outside Flare: the real one reads the user's own folders and runs the AIs'
/// programs; the fake (tests, `--e2e`, the scenes) reads and runs nothing.
pub trait AccountsIo: Send + Sync {
    /// The profile folder (`accounts.json`, `accounts/`, `avatars/`).
    fn profile(&self) -> PathBuf;
    /// The store. BLOCKING (a small file).
    fn load(&self) -> Accounts;
    /// BLOCKING (a small file).
    fn save(&self, a: &Accounts) -> std::io::Result<()>;
    /// What can be read of an account now. BLOCKING (file reads; agy: a program run).
    fn read(&self, ai: &str, id: &str) -> AccountRead;
    /// The account's status. BLOCKING (a program run, at most [`CHECK_MAX`]).
    fn check(&self, ai: &str, id: &str) -> Status;
    /// Makes an extra account's folder with its links. BLOCKING.
    fn make(&self, ai: &str, id: &str) -> std::io::Result<()>;
    /// Links an extra account's folder again before a session starts in it. BLOCKING (a tab's start worker). True
    /// when its shared conversations are linked (rule 1545); nothing is made for an account whose folder is gone.
    fn relink(&self, ai: &str, id: &str) -> bool;
    /// Carries a setting changed in any extra Claude account into the user's own `~/.claude` and links the accounts to it
    /// again (rule 1625). BLOCKING (small files).
    fn share_settings(&self);
    /// Signs this PC out of `ai`'s default account with the AI's own command (rule 1600). Flare deletes and edits
    /// nothing there itself. BLOCKING (a program run, at most [`CHECK_MAX`], and a check).
    fn sign_out_default(&self, ai: &str) -> Result<(), String>;
    /// Deletes an extra account's folder (links first). BLOCKING.
    fn remove(&self, ai: &str, id: &str) -> std::io::Result<()>;
    /// The saved list is there and names the accounts of `ai`: only then is one it lacks a removed one (rule 1609).
    /// BLOCKING.
    fn list_reads(&self, ai: &str) -> bool;
    /// The extra-account folders of `ai` in the profile, listed or not (rule 1609). BLOCKING.
    fn folders(&self, ai: &str) -> Vec<String>;
    /// Deletes the folder a program made again for a removed account (rule 1609); false when it holds conversations or
    /// a login, and stays. BLOCKING (Codex: a program run, at most [`CHECK_MAX`]).
    fn remove_ghost(&self, ai: &str, id: &str) -> std::io::Result<bool>;
    /// Whether an extra account has a login (rule 1617). BLOCKING (a program run, at most [`CHECK_MAX`]).
    fn login_there(&self, ai: &str, id: &str) -> Login;
    /// Deletes the folder of an account whose sign-in was given up, links first, only when [`Login::No`] is the answer
    /// (rule 1617). BLOCKING, as [`AccountsIo::login_there`].
    fn discard(&self, ai: &str, id: &str) -> std::io::Result<Login>;
    /// Copies a picture in as the account's avatar. BLOCKING.
    fn import_avatar(&self, ai: &str, id: &str, src: &Path) -> Result<(), String>;
    /// Deletes the account's own picture. BLOCKING.
    fn drop_avatar(&self, ai: &str, id: &str);
    /// The folder "Open its folder" shows.
    fn folder(&self, ai: &str, id: &str) -> Option<PathBuf>;
    /// agy's program is on this PC. BLOCKING (a PATH look).
    fn agy_here(&self) -> bool;
    /// Makes Claude account `target`'s parked login live (rule 1660). The live login's owner is found by its email
    /// among `emails` (id, email). BLOCKING (small files).
    fn make_live(
        &self,
        _target: &str,
        _emails: &[(String, Option<String>)],
    ) -> Result<crate::live_switch::Done, crate::live_switch::Fail> {
        Err(crate::live_switch::Fail::Write)
    }
    /// Looks at the live login for a refresh of another account's (rule 1665). BLOCKING (a file, and a profile call
    /// when it changed).
    fn watch_live(
        &self,
        _watch: &mut crate::live_switch::Watch,
        _live: &str,
        _emails: &[(String, Option<String>)],
    ) -> crate::live_switch::Watched {
        crate::live_switch::Watched::Same
    }
    /// An account's use, read with its own login (rule 1666), wherever that is now: its own folder, or the live place
    /// when it is live. The login is never refreshed or written. BLOCKING (one usage call).
    fn usage_of(&self, _ai: &str, _id: &str) -> Result<AccountUse, Unread> {
        Err(Unread {
            failure: crate::usage_api::Failure::NoLogin,
            gone: false,
        })
    }
    /// The last use read of every account, as the profile keeps it (rule 2215). BLOCKING (a small file).
    fn load_usage(&self) -> Vec<crate::usage_keep::Saved> {
        Vec::new()
    }
    /// Keeps `text` ([`crate::usage_keep::to_text`]) for the next start. BLOCKING (a small file).
    fn save_usage(&self, _text: &str) -> std::io::Result<()> {
        Ok(())
    }
    /// Whether the logins of `ai`'s accounts not in use can be found on this computer.
    fn reads_others(&self, _ai: &str) -> bool {
        true
    }
}

/// The real door.
pub struct RealIo {
    pub profile: PathBuf,
    pub home: Option<PathBuf>,
}

impl RealIo {
    fn main_dir(&self, ai: &str) -> Option<PathBuf> {
        let home = self.home.as_deref()?;
        match ai {
            "claude" => Some(claude_paths(home, None, None).0),
            "codex" => crate::codex_usage::codex_home_of(None, Some(home)),
            _ => None,
        }
    }

    fn claude_main_json(&self) -> Option<PathBuf> {
        let home = self.home.as_deref()?;
        // The tests never read the folder of the account they happen to run under.
        let env = std::env::var_os(CLAUDE_VAR)
            .filter(|v| !v.is_empty() && !cfg!(test))
            .map(PathBuf::from);
        Some(claude_paths(home, None, env.as_deref()).1)
    }

    /// The extra Claude accounts of the saved list: listed, not signed in yet, or removed while a tab still runs. None
    /// while the list cannot be read: a removed account's folder would pass for one.
    fn claude_ids(&self) -> Vec<String> {
        if !list_reads(&self.profile, "claude") {
            return Vec::new();
        }
        let a = self.load().claude;
        let listed = a.list.into_iter().map(|x| x.id);
        let mut ids: Vec<String> = listed.chain(a.adding).chain(a.leaving).collect();
        ids.retain(|id| id != DEFAULT_ID);
        ids
    }

    /// The settings of one Claude account (rule 1625); `main` is written only for one the saved list names.
    fn share_one(&self, main: &Path, acct: &Path, id: &str) {
        let listed = self.claude_ids().iter().any(|x| x == id);
        share_settings(main, acct, listed);
    }

    fn seed_claude_setup(&self, acct: &Path) {
        if let Some(main_json) = self.claude_main_json()
            && let Err(e) = seed_claude_setup(&main_json, acct)
        {
            log::warn!("accounts: the setup of a Claude account could not be filled: {e}");
        }
    }

    /// Whether `ai` can keep a login in the Mac's keychain, so a file that is not there proves nothing. The popover asks
    /// for the account in use only there; the switch at the limit reads the others' items too.
    fn in_keychain(ai: &str) -> bool {
        cfg!(target_os = "macos") && ai == "claude"
    }

    /// The text of an account's own login file, and whether its login is proven gone. One at a time with a switch
    /// (rule 1660), so the folder and the login in it are always one account's; the lock is free again on return.
    fn login_text(&self, ai: &str, id: &str) -> (Option<String>, bool) {
        let file = match ai {
            "claude" => crate::live_switch::CREDS,
            "codex" => "auth.json",
            _ => return (None, false),
        };
        let _one = LINKING.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(dir) = self.login_dir(ai, id) else {
            return (None, false);
        };
        let read = text_at(&dir.join(file));
        // A file that is there but could not be read proves nothing.
        let unreadable = read.is_err();
        let text = read.ok().flatten();
        // The tests never read the keychain of the account they happen to run under.
        #[cfg(all(target_os = "macos", not(test)))]
        let text = self.keychain_login(ai, id).or(text);
        // Codex can keep its login in the system's keyring, where no file tells.
        let gone = ai == "claude"
            && !Self::in_keychain(ai)
            && crate::usage_api::login_gone(text.as_deref(), || unreadable)
            && text.as_deref().is_none_or(|t| {
                matches!(
                    crate::usage_api::token_from(t, 0),
                    Err(crate::usage_api::Failure::NoLogin)
                )
            });
        (text, gone)
    }

    /// Renews the ended login of Claude account `id` (rule 2216), wherever it is now; the login's text after it.
    fn renew_claude(&self, id: &str) -> Option<String> {
        let _one = crate::claude_renew::hold();
        let read = || self.login_text("claude", id).0;
        if let Some(folder) = self.login_dir("claude", id) {
            let home = self.home.as_deref();
            // The tests never start the program of the account they happen to run under.
            let program = (!cfg!(test))
                .then(|| program_here("claude", home))
                .flatten();
            let job = crate::claude_renew::Job {
                program: program.as_deref(),
                folder: &folder,
                named: home.is_none_or(|h| h.join(".claude") != folder),
                work_dir: &crate::claude_renew::work_dir(),
                read: &read,
            };
            crate::claude_renew::renew(&job, &|| crate::usage_feed::unix_now() * 1000);
        }
        read()
    }

    /// An account's own Claude login in the Mac's keychain (rules 1921 and 1931): the live item for the account a
    /// switch made live, or the default one before any switch, else the item of its parked folder.
    #[cfg(all(target_os = "macos", not(test)))]
    fn keychain_login(&self, ai: &str, id: &str) -> Option<String> {
        if !Self::in_keychain(ai) {
            return None;
        }
        let places = crate::live_switch::Live::of_this_system(self.home.as_deref()?);
        let live = crate::live_switch::read_live_id(&self.profile);
        let slot = if id == live.as_deref().unwrap_or(DEFAULT_ID) {
            places.login()
        } else {
            places.parked(&crate::live_switch::parked_dir(&self.profile, id))
        };
        String::from_utf8(slot.read().ok().flatten()?).ok()
    }

    /// The folder an account's login lives in (the default's: the user's own).
    fn login_dir(&self, ai: &str, id: &str) -> Option<PathBuf> {
        if ai == "claude"
            && let Some(live) = crate::live_switch::read_live_id(&self.profile)
        {
            return claude_read_dir(&self.profile, id, Some(&live))
                .or_else(|| self.home.as_deref().map(|h| h.join(".claude")));
        }
        if id == DEFAULT_ID {
            match ai {
                // The tests never read the folder of the account they happen to run under.
                "claude" => {
                    let env = std::env::var_os(CLAUDE_VAR)
                        .filter(|v| !v.is_empty() && !cfg!(test))
                        .map(PathBuf::from);
                    Some(claude_paths(self.home.as_deref()?, None, env.as_deref()).0)
                }
                // The user's own Codex home, never the extra account in use (`codex_home` follows that one).
                "codex" => crate::codex_usage::codex_home_of(
                    std::env::var_os(CODEX_VAR)
                        .filter(|_| !cfg!(test))
                        .as_deref(),
                    self.home.as_deref(),
                ),
                _ => None,
            }
        } else {
            account_dir(&self.profile, ai, id)
        }
    }

    /// The folder an account's status command is pointed at. None leaves its own way of finding the login: the default
    /// account's, except Claude's while another account is live, whose login is then in its parked folder (rule 1660).
    /// `live`: [`crate::live_switch::read_live_id`].
    fn status_dir(&self, ai: &str, id: &str, live: Option<&str>) -> Option<PathBuf> {
        match (ai, id) {
            ("claude", DEFAULT_ID) => claude_read_dir(&self.profile, id, live),
            (_, DEFAULT_ID) => None,
            _ => self.login_dir(ai, id),
        }
    }

    /// The words of the AI's own status command for an account: None when its program is not on this PC.
    fn status_words(
        &self,
        ai: &str,
        id: &str,
    ) -> Option<Result<String, crate::usage_api::Failure>> {
        let program = program_here(ai, self.home.as_deref())?;
        let mut opts = crate::agy_usage::RunOpts {
            low: true,
            ..Default::default()
        };
        let live = (ai == "claude")
            .then(|| crate::live_switch::read_live_id(&self.profile))
            .flatten();
        if ai == "claude" && claude_status_unset(id, live.as_deref(), crate::claude_keychain::USED)
        {
            opts.remove.push(CLAUDE_VAR);
        } else if let (Some(var), Some(d)) = (var_of(ai), self.status_dir(ai, id, live.as_deref()))
        {
            opts.set.push((var.to_string(), d.into_os_string()));
        }
        let args = match ai {
            "claude" => {
                opts.remove.extend(CLAUDE_TOKEN_VARS);
                ["auth", "status"]
            }
            "codex" => {
                // Codex prints "Logged in using ChatGPT" on stderr, not stdout (rule 1546).
                opts.stderr = true;
                ["login", "status"]
            }
            _ => ["login", "--status"],
        };
        Some(crate::agy_usage::run_with(&program, &args, &opts, CHECK_MAX).map(|(_, out)| out))
    }

    fn word(&self, ai: &str, id: &str) -> Option<bool> {
        login_word(ai, &self.status_words(ai, id)?.ok()?)
    }

    /// [`AccountsIo::login_there`] with `word` as the program's answer.
    pub fn login_with(&self, ai: &str, id: &str, word: &dyn Fn() -> Option<bool>) -> Login {
        account_dir(&self.profile, ai, id).map_or(Login::Unsure, |acct| login_in(ai, &acct, word))
    }

    /// [`AccountsIo::discard`] with `word` as the program's answer.
    pub fn discard_with(
        &self,
        ai: &str,
        id: &str,
        word: &dyn Fn() -> Option<bool>,
    ) -> std::io::Result<Login> {
        let acct = account_dir(&self.profile, ai, id)
            .ok_or_else(|| std::io::Error::other("not an extra account"))?;
        let login = self.login_with(ai, id, word);
        if login != Login::No {
            return Ok(login);
        }
        let _one = LINKING.lock().unwrap_or_else(PoisonError::into_inner);
        // The files once more: the program took a moment.
        Ok(if remove_ghost_dir(ai, &acct, &|| true)? {
            Login::No
        } else {
            Login::Yes
        })
    }
}

impl RealIo {
    /// The keychain item [`AccountsIo::read`] counts as an account's login (macOS, rules 1921 and 1936): the item it is
    /// in now (the live item for the live account, its parked folder's for every other), the default account's after
    /// the person's `CLAUDE_CONFIG_DIR`. None off macOS, where only the file counts.
    fn claude_item(&self, id: &str) -> Option<String> {
        crate::claude_keychain::USED.then(|| {
            let env = std::env::var_os(CLAUDE_VAR).filter(|v| !v.is_empty());
            claude_service_now(
                &self.profile,
                id,
                crate::live_switch::read_live_id(&self.profile).as_deref(),
                env.as_deref(),
            )
        })
    }
}

impl AccountsIo for RealIo {
    fn profile(&self) -> PathBuf {
        self.profile.clone()
    }

    fn load(&self) -> Accounts {
        flare_settings::accounts::load(&self.profile)
    }

    fn save(&self, a: &Accounts) -> std::io::Result<()> {
        flare_settings::accounts::save(&self.profile, a)
    }

    fn read(&self, ai: &str, id: &str) -> AccountRead {
        match ai {
            "claude" => {
                let Some(home) = self.home.as_deref() else {
                    return AccountRead::default();
                };
                let env = std::env::var_os(CLAUDE_VAR)
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from);
                // With the relay on, the live account is read at home and a parked default in its folder (rule 1660).
                let live = crate::live_switch::read_live_id(&self.profile);
                let dir = claude_read_dir(&self.profile, id, live.as_deref());
                if id != DEFAULT_ID && dir.is_none() && live.as_deref() != Some(id) {
                    return AccountRead::default();
                }
                let (cfg, json) = claude_paths(home, dir.as_deref(), env.as_deref());
                // sync-ok: the accounts worker, never the UI thread
                let mut r = std::fs::read_to_string(json)
                    .map(|t| claude_account_from(&t))
                    .unwrap_or_default();
                let creds = cfg.join(".credentials.json");
                // On macOS the login is the keychain item it is in now (rules 1921 and 1936): the live item for the live
                // account, its parked folder's for every other.
                let service = crate::claude_keychain::USED.then(|| {
                    claude_service_now(
                        &self.profile,
                        id,
                        live.as_deref(),
                        env.as_deref().map(Path::as_os_str),
                    )
                });
                let (login, plan) = claude_login(
                    &creds,
                    crate::claude_keychain::system(),
                    service.as_deref(),
                    r.plan.is_none(),
                );
                r.login = login;
                if r.plan.is_none() {
                    r.plan = plan;
                }
                r
            }
            "codex" => self
                .login_dir(ai, id)
                // sync-ok: the accounts worker, never the UI thread
                .and_then(|d| std::fs::read_to_string(d.join("auth.json")).ok())
                .map(|t| AccountRead {
                    login: true,
                    ..codex_account_from(&t)
                })
                .unwrap_or_default(),
            "agy" => {
                let Some(p) = program_here("agy", self.home.as_deref()) else {
                    return AccountRead::default();
                };
                let opts = crate::agy_usage::RunOpts {
                    low: true,
                    ..Default::default()
                };
                match crate::agy_usage::run_with(&p, &["login", "--status"], &opts, CHECK_MAX) {
                    Ok((_, out)) => {
                        let email = agy_email_from(&out);
                        AccountRead {
                            login: email.is_some(),
                            email,
                            plan: None,
                        }
                    }
                    Err(_) => AccountRead::default(),
                }
            }
            _ => AccountRead::default(),
        }
    }

    fn check(&self, ai: &str, id: &str) -> Status {
        let file = |n: &str| {
            self.login_dir(ai, id)
                // sync-ok: the accounts worker, never the UI thread
                .is_some_and(|d| d.join(n).is_file())
        };
        match (ai, self.status_words(ai, id)) {
            (_, None) => Status::SignedOut,
            (_, Some(Err(_))) => Status::Unknown,
            ("claude", Some(Ok(out))) => claude_status_with(
                &out,
                file(".credentials.json"),
                crate::claude_keychain::system(),
                self.claude_item(id).as_deref(),
            ),
            ("codex", Some(Ok(out))) => codex_status_from(&out, file("auth.json")),
            (_, Some(Ok(out))) => agy_status_from(&out),
        }
    }

    fn share_settings(&self) {
        let _one = LINKING.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(main) = self.main_dir("claude") else {
            return;
        };
        let accts: Vec<PathBuf> = self
            .claude_ids()
            .iter()
            .filter_map(|id| account_dir(&self.profile, "claude", id))
            // sync-ok: the accounts worker or a tab's start worker
            .filter(|d| !is_link(d) && d.is_dir())
            .collect();
        // Twice when something was written: an account looked at before that one gets it in the second round.
        for _ in 0..2 {
            let mut wrote = false;
            for d in &accts {
                wrote |= share_settings(&main, d, true).wrote;
            }
            if !wrote {
                break;
            }
        }
    }

    fn sign_out_default(&self, ai: &str) -> Result<(), String> {
        // Never in the middle of a renewal, which would write the login again (rule 2216).
        let _renewal = crate::claude_renew::hold();
        // The default account parked while another is live (rule 1660): its own command would sign the live one out.
        // Its parked login is deleted instead.
        if ai == "claude"
            && crate::live_switch::read_live_id(&self.profile).is_some_and(|l| l != DEFAULT_ID)
        {
            // A parked login's place needs no home (the parked folder's file, or its keychain item): without one the
            // parked login is still deleted, as before the keychain slot.
            let home = self.home.as_deref().unwrap_or(Path::new(""));
            return crate::live_switch::Live::of_this_system(home)
                .parked(&crate::live_switch::parked_dir(&self.profile, DEFAULT_ID))
                .remove()
                .map_err(|_| "Couldn't delete its login.".to_string());
        }
        sign_out_with(
            ai,
            program_here(ai, self.home.as_deref()).as_deref(),
            &|| self.read(ai, DEFAULT_ID),
            &|| self.check(ai, DEFAULT_ID),
            CHECK_MAX,
        )
    }

    fn make(&self, ai: &str, id: &str) -> std::io::Result<()> {
        let _one = LINKING.lock().unwrap_or_else(PoisonError::into_inner);
        let acct = account_dir(&self.profile, ai, id)
            .ok_or_else(|| std::io::Error::other("not an extra account"))?;
        match self.main_dir(ai) {
            Some(main) => {
                link_shared(ai, &main, &acct)?;
                link_history(ai, &main, &acct)?;
                if ai == "claude" {
                    self.share_one(&main, &acct, id);
                    self.seed_claude_setup(&acct);
                }
                Ok(())
            }
            // sync-ok: the accounts worker
            None => std::fs::create_dir_all(&acct),
        }
    }

    fn relink(&self, ai: &str, id: &str) -> bool {
        let _one = LINKING.lock().unwrap_or_else(PoisonError::into_inner);
        let (Some(main), Some(acct)) = (self.main_dir(ai), account_dir(&self.profile, ai, id))
        else {
            return true;
        };
        // A removed account's folder (a tab restored under it, a late worker) is never made again: its links would
        // reach every conversation and nothing would ever unlink them (rule 1545).
        // sync-ok: the accounts worker or a tab's start worker
        if !acct.is_dir() {
            return false;
        }
        if let Err(e) = link_shared(ai, &main, &acct) {
            log::warn!("accounts: the shared setup of a {ai} account could not be linked: {e}");
        }
        if ai == "claude" {
            self.share_one(&main, &acct, id);
            self.seed_claude_setup(&acct);
        }
        match link_history(ai, &main, &acct) {
            Ok(()) => true,
            Err(e) => {
                log::warn!("accounts: the history of a {ai} account could not be linked: {e}");
                false
            }
        }
    }

    fn remove(&self, ai: &str, id: &str) -> std::io::Result<()> {
        // Never in the middle of a renewal, which would write the login again (rule 2216).
        let _renewal = crate::claude_renew::hold();
        let _one = LINKING.lock().unwrap_or_else(PoisonError::into_inner);
        match account_dir(&self.profile, ai, id) {
            Some(acct) => {
                // Its last changes are shared first (rule 1625); one that cannot be is kept aside.
                // sync-ok: the accounts worker
                if ai == "claude"
                    && !is_link(&acct)
                    && acct.is_dir()
                    && let Some(main) = self.main_dir(ai)
                {
                    self.share_one(&main, &acct, id);
                    keep_unshared(&main, &acct)?;
                }
                if ai == "claude" && crate::claude_keychain::USED {
                    // A login that could not be deleted keeps the account (rule 1923): the folder stays, so the
                    // removal is tried again instead of leaving a working token behind.
                    forget_claude_login(crate::claude_keychain::system(), &acct)
                        .map_err(std::io::Error::other)?;
                }
                remove_account(ai, &acct)
            }
            None => Err(std::io::Error::other(
                "the default account is never removed",
            )),
        }
    }

    fn list_reads(&self, ai: &str) -> bool {
        list_reads(&self.profile, ai)
    }

    fn folders(&self, ai: &str) -> Vec<String> {
        account_folders(&self.profile, ai)
    }

    fn remove_ghost(&self, ai: &str, id: &str) -> std::io::Result<bool> {
        let _one = LINKING.lock().unwrap_or_else(PoisonError::into_inner);
        let acct = account_dir(&self.profile, ai, id)
            .ok_or_else(|| std::io::Error::other("not an extra account"))?;
        // Codex can keep a login in the system's keyring, where no file tells: only its own word counts.
        remove_ghost_dir(ai, &acct, &|| {
            ai == "claude"
                || (program_here(ai, self.home.as_deref()).is_some()
                    && self.check(ai, id) == Status::SignedOut)
        })
    }

    fn login_there(&self, ai: &str, id: &str) -> Login {
        self.login_with(ai, id, &|| self.word(ai, id))
    }

    fn discard(&self, ai: &str, id: &str) -> std::io::Result<Login> {
        self.discard_with(ai, id, &|| self.word(ai, id))
    }

    fn import_avatar(&self, ai: &str, id: &str, src: &Path) -> Result<(), String> {
        let dest =
            avatar_file(&self.profile, ai, id).ok_or_else(|| "Not an account.".to_string())?;
        import_avatar(src, &dest)
    }

    fn drop_avatar(&self, ai: &str, id: &str) {
        if let Some(f) = avatar_file(&self.profile, ai, id) {
            // sync-ok: the accounts worker; Flare's own copy only
            let _ = std::fs::remove_file(f);
        }
    }

    fn folder(&self, ai: &str, id: &str) -> Option<PathBuf> {
        self.login_dir(ai, id)
    }

    fn agy_here(&self) -> bool {
        program_here("agy", self.home.as_deref()).is_some()
    }

    fn make_live(
        &self,
        target: &str,
        emails: &[(String, Option<String>)],
    ) -> Result<crate::live_switch::Done, crate::live_switch::Fail> {
        use crate::live_switch::{
            Fail, Live, Outgoing, email_in, make_live, outgoing_of, parked_dir, read_live_id,
            write_live_id,
        };
        // Never in the middle of a renewal, which would write the login again (rule 2216).
        let _renewal = crate::claude_renew::hold();
        let _one = LINKING.lock().unwrap_or_else(PoisonError::into_inner);
        let home = self.home.as_deref().ok_or(Fail::Write)?;
        let live = Live::of_this_system(home);
        let live_bytes = live
            .login()
            .read()
            .map_err(|_| Fail::Write)?
            .filter(|b| !b.is_empty());
        let email = text_at(&live.state)
            .ok()
            .flatten()
            .and_then(|t| email_in(&t));
        // The parked copies, so a live login that is byte for byte one of them is parked back there, whatever a stale
        // identity says.
        let parked: Vec<(String, Option<Vec<u8>>)> = emails
            .iter()
            .map(|(id, _)| {
                let b = live
                    .parked(&parked_dir(&self.profile, id))
                    .read()
                    .ok()
                    .flatten();
                (id.clone(), b)
            })
            .collect();
        let owner = match outgoing_of(
            live_bytes.as_deref(),
            email.as_deref(),
            target,
            emails,
            &parked,
        )? {
            Outgoing::Nobody => None,
            Outgoing::Target => Some(parked_dir(&self.profile, target)),
            Outgoing::Another(id) => Some(parked_dir(&self.profile, &id)),
        };
        // The note first: a switch whose note cannot be written does not happen, and a failed switch puts it back.
        let note_before = read_live_id(&self.profile);
        write_live_id(&self.profile, target).map_err(|_| Fail::Write)?;
        let done = make_live(&live, owner.as_deref(), &parked_dir(&self.profile, target));
        if done.is_err() {
            let back = match &note_before {
                Some(id) => write_live_id(&self.profile, id),
                None => crate::live_switch::forget_live_id(&self.profile),
            };
            if let Err(e) = back {
                log::warn!("live switch: the live note could not be put back: {e}");
            }
        }
        done
    }

    fn watch_live(
        &self,
        watch: &mut crate::live_switch::Watch,
        live_id: &str,
        emails: &[(String, Option<String>)],
    ) -> crate::live_switch::Watched {
        use crate::live_switch::{Live, Watched, parked_dir};
        let Some(home) = self.home.as_deref() else {
            return Watched::Same;
        };
        // A renewal runs (rule 2216): the next look is soon enough.
        let Some(_renewal) = crate::claude_renew::try_hold() else {
            return Watched::Same;
        };
        // One at a time with a switch, and only while `live_id` is still the one live: a look that started before a
        // switch never writes the old account's login back over it.
        let _one = LINKING.lock().unwrap_or_else(PoisonError::into_inner);
        let email_of = |id: &str| {
            let of = emails.iter().find(|(i, _)| i == id);
            of.and_then(|(_, e)| e.clone())
        };
        match crate::live_switch::read_live_id(&self.profile) {
            Some(id) if id == live_id => {}
            // Another Flare with this profile switched, or this one just did and its window does not know it yet.
            Some(id) if watch.elsewhere(&email_of(&id).unwrap_or_else(|| id.clone())) => {
                return Watched::Elsewhere;
            }
            _ => return Watched::Same,
        }
        let Some(email) = email_of(live_id) else {
            return Watched::Unsure;
        };
        let profile = self.profile.clone();
        let owner_of = |b: &[u8]| crate::usage_api::profile_email(&String::from_utf8_lossy(b));
        let parked_of = |e: &str| {
            emails
                .iter()
                .find(|(_, x)| x.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(e)))
                .map(|(id, _)| (id.clone(), parked_dir(&profile, id)))
        };
        watch.look(
            &Live::of_this_system(home),
            &parked_dir(&self.profile, live_id),
            &email,
            &owner_of,
            &parked_of,
        )
    }

    fn usage_of(&self, ai: &str, id: &str) -> Result<AccountUse, Unread> {
        let (mut text, gone) = self.login_text(ai, id);
        if ai == "claude" && !Self::in_keychain(ai) {
            use crate::claude_renew::{Life, life};
            let ends = |t: &Option<String>| {
                let now_ms = crate::usage_feed::unix_now() * 1000;
                t.as_deref().map(|t| life(t, now_ms))
            };
            if ends(&text) == Some(Life::Ended) {
                text = self.renew_claude(id);
            }
            if ends(&text) == Some(Life::Over) {
                let failure = crate::usage_api::Failure::Refused;
                return Err(Unread { failure, gone });
            }
        }
        let used = match (ai, text) {
            ("claude", Some(t)) => crate::usage_api::fetch_once(t).map(AccountUse::Claude),
            ("codex", t) => crate::codex_usage::fetch_account(t, crate::usage_feed::unix_now())
                .map(AccountUse::Codex),
            _ => Err(crate::usage_api::Failure::NoLogin),
        };
        used.map_err(|failure| Unread { failure, gone })
    }

    fn reads_others(&self, ai: &str) -> bool {
        !Self::in_keychain(ai)
    }

    fn load_usage(&self) -> Vec<crate::usage_keep::Saved> {
        crate::usage_keep::load(&self.profile, crate::usage_feed::unix_now())
    }

    fn save_usage(&self, text: &str) -> std::io::Result<()> {
        crate::usage_keep::save(&self.profile, text)
    }
}

/// The door for the tests, `--e2e` and the scenes: placeholder addresses, set statuses, an in-memory store. Nothing on
/// disk is read and no program runs; a picture "import" only marks the account.
pub struct FakeIo {
    pub profile: PathBuf,
    pub store: Mutex<Accounts>,
    pub reads: Mutex<Vec<((String, String), AccountRead)>>,
    pub statuses: Mutex<Vec<((String, String), Status)>>,
    /// Every call, in order ("make claude 3fa9c2d1"), for the tests.
    pub calls: Mutex<Vec<String>>,
    /// Why the next sign-outs fail; `None`: they work.
    pub sign_out_fails: Mutex<Option<String>>,
    /// The account folders there are, listed or not.
    pub folders: Mutex<Vec<(String, String)>>,
    /// The Claude account whose login is live (rule 1660), and why the next live switches fail (`None`: they work).
    pub live: Mutex<String>,
    pub live_fails: Mutex<Option<crate::live_switch::Fail>>,
    /// The use each account's usage call gives (rule 1666).
    pub usages: Mutex<Vec<(String, crate::auto_switch::Reading)>>,
    /// What the next look at the live login finds: another program switched.
    pub elsewhere: std::sync::atomic::AtomicBool,
    /// Why an account's usage call fails, by AI and id; looked at before `usages`.
    pub use_fails: Mutex<Vec<((String, String), Unread)>>,
    /// The AIs whose accounts not in use cannot be read here (Claude on a Mac).
    pub hides_others: Mutex<Vec<&'static str>>,
    /// The text of the kept use (rule 2215); empty: no file.
    pub usage_file: Mutex<String>,
}

impl FakeIo {
    pub fn new(profile: PathBuf) -> FakeIo {
        FakeIo {
            profile,
            store: Mutex::new(Accounts::default()),
            reads: Mutex::new(Vec::new()),
            statuses: Mutex::new(Vec::new()),
            calls: Mutex::new(Vec::new()),
            sign_out_fails: Mutex::new(None),
            folders: Mutex::new(Vec::new()),
            live: Mutex::new(DEFAULT_ID.to_string()),
            live_fails: Mutex::new(None),
            usages: Mutex::new(Vec::new()),
            elsewhere: std::sync::atomic::AtomicBool::new(false),
            use_fails: Mutex::new(Vec::new()),
            hides_others: Mutex::new(Vec::new()),
            usage_file: Mutex::new(String::new()),
        }
    }

    /// A fake with the mockup's accounts: Claude name@example.com (Ultra, in use) and work@company.com (Pro); Codex
    /// name@example.com (Pro); agy name@example.com (Google AI Pro). Placeholder addresses only.
    pub fn sample(profile: PathBuf) -> FakeIo {
        let io = FakeIo::new(profile);
        {
            let mut a = io.store.lock().unwrap_or_else(PoisonError::into_inner);
            a.add("claude", "3fa9c2d1");
            a.add("claude", "5be0a7c4");
        }
        io.set_read("claude", DEFAULT_ID, "name@example.com", "Ultra");
        io.set_read("claude", "3fa9c2d1", "work@company.com", "Pro");
        io.set_read("claude", "5be0a7c4", "side.project@example.com", "Max 5x");
        io.set_read("codex", DEFAULT_ID, "name@example.com", "Pro");
        io.set_read("agy", DEFAULT_ID, "name@example.com", "Google AI Pro");
        io.set_status("claude", DEFAULT_ID, Status::SignedIn);
        io.set_status("claude", "3fa9c2d1", Status::SignedIn);
        io.set_status("claude", "5be0a7c4", Status::SignedOut);
        io.set_status("codex", DEFAULT_ID, Status::Expired);
        io.set_status("agy", DEFAULT_ID, Status::SignedIn);
        io
    }

    pub fn set_read(&self, ai: &str, id: &str, email: &str, plan: &str) {
        let mut r = self.reads.lock().unwrap_or_else(PoisonError::into_inner);
        r.retain(|(k, _)| k != &(ai.to_string(), id.to_string()));
        r.push((
            (ai.to_string(), id.to_string()),
            AccountRead {
                email: Email::new(email),
                plan: flare_settings::accounts::clean_plan(plan),
                login: true,
            },
        ));
    }

    /// An account whose login file is gone (its read says so; the email and plan stay as the store has them).
    #[cfg(test)]
    pub fn set_no_login(&self, ai: &str, id: &str) {
        let mut r = self.reads.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (ai.to_string(), id.to_string());
        match r.iter_mut().find(|(k, _)| *k == key) {
            Some((_, read)) => read.login = false,
            None => r.push((key, AccountRead::default())),
        }
    }

    pub fn set_status(&self, ai: &str, id: &str, s: Status) {
        let mut v = self.statuses.lock().unwrap_or_else(PoisonError::into_inner);
        v.retain(|(k, _)| k != &(ai.to_string(), id.to_string()));
        v.push(((ai.to_string(), id.to_string()), s));
    }

    fn note(&self, what: String) {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(what);
    }

    #[cfg(test)]
    pub fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl AccountsIo for FakeIo {
    fn load_usage(&self) -> Vec<crate::usage_keep::Saved> {
        let t = self
            .usage_file
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        crate::usage_keep::from_text(&t, i64::MAX / 2)
    }

    fn save_usage(&self, text: &str) -> std::io::Result<()> {
        *self
            .usage_file
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = text.to_string();
        Ok(())
    }

    fn profile(&self) -> PathBuf {
        self.profile.clone()
    }

    fn load(&self) -> Accounts {
        self.store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn save(&self, a: &Accounts) -> std::io::Result<()> {
        *self.store.lock().unwrap_or_else(PoisonError::into_inner) = a.clone();
        Ok(())
    }

    fn read(&self, ai: &str, id: &str) -> AccountRead {
        self.note(format!("read {ai} {id}"));
        let key = (ai.to_string(), id.to_string());
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, r)| r.clone())
            .unwrap_or_default()
    }

    fn check(&self, ai: &str, id: &str) -> Status {
        self.note(format!("check {ai} {id}"));
        let key = (ai.to_string(), id.to_string());
        self.statuses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(k, _)| *k == key)
            .map_or(Status::SignedOut, |(_, s)| s.clone())
    }

    fn share_settings(&self) {
        self.note("share settings".to_string());
    }

    fn sign_out_default(&self, ai: &str) -> Result<(), String> {
        self.note(format!("sign-out {ai}"));
        let why = self
            .sign_out_fails
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(why) = why {
            return Err(why);
        }
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|((a, id), _)| a != ai || id != DEFAULT_ID);
        self.set_status(ai, DEFAULT_ID, Status::SignedOut);
        Ok(())
    }

    fn make(&self, ai: &str, id: &str) -> std::io::Result<()> {
        self.note(format!("make {ai} {id}"));
        Ok(())
    }

    fn relink(&self, ai: &str, id: &str) -> bool {
        self.note(format!("relink {ai} {id}"));
        true
    }

    fn remove(&self, ai: &str, id: &str) -> std::io::Result<()> {
        self.note(format!("remove {ai} {id}"));
        Ok(())
    }

    fn list_reads(&self, _ai: &str) -> bool {
        true
    }

    fn folders(&self, ai: &str) -> Vec<String> {
        let f = self.folders.lock().unwrap_or_else(PoisonError::into_inner);
        f.iter()
            .filter(|(a, _)| a == ai)
            .map(|(_, id)| id.clone())
            .collect()
    }

    fn remove_ghost(&self, ai: &str, id: &str) -> std::io::Result<bool> {
        self.note(format!("remove-ghost {ai} {id}"));
        Ok(true)
    }

    /// A read with a login or an email, or a "Signed in", is a login; with no status set, or "Signed out", there is none.
    fn login_there(&self, ai: &str, id: &str) -> Login {
        let key = (ai.to_string(), id.to_string());
        let reads = self.reads.lock().unwrap_or_else(PoisonError::into_inner);
        let seen = reads.iter().find(|(k, _)| *k == key);
        if seen.is_some_and(|(_, r)| r.login || r.email.is_some()) {
            return Login::Yes;
        }
        let statuses = self.statuses.lock().unwrap_or_else(PoisonError::into_inner);
        match statuses.iter().find(|(k, _)| *k == key).map(|(_, s)| s) {
            None | Some(Status::SignedOut) => Login::No,
            Some(Status::SignedIn) => Login::Yes,
            Some(_) => Login::Unsure,
        }
    }

    fn discard(&self, ai: &str, id: &str) -> std::io::Result<Login> {
        let login = self.login_there(ai, id);
        self.note(format!("discard {ai} {id} {login:?}"));
        Ok(login)
    }

    fn import_avatar(&self, ai: &str, id: &str, _src: &Path) -> Result<(), String> {
        self.note(format!("avatar {ai} {id}"));
        Ok(())
    }

    fn drop_avatar(&self, ai: &str, id: &str) {
        self.note(format!("drop-avatar {ai} {id}"));
    }

    fn folder(&self, ai: &str, id: &str) -> Option<PathBuf> {
        account_dir(&self.profile, ai, id).or_else(|| Some(self.profile.join(ai)))
    }

    fn reads_others(&self, ai: &str) -> bool {
        !self
            .hides_others
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&ai)
    }

    fn agy_here(&self) -> bool {
        true
    }

    fn make_live(
        &self,
        target: &str,
        _emails: &[(String, Option<String>)],
    ) -> Result<crate::live_switch::Done, crate::live_switch::Fail> {
        self.note(format!("make-live claude {target}"));
        if let Some(f) = *self
            .live_fails
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            return Err(f);
        }
        let mut live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        if *live == target {
            return Ok(crate::live_switch::Done::AlreadyLive);
        }
        *live = target.to_string();
        Ok(crate::live_switch::Done::Switched)
    }

    fn watch_live(
        &self,
        _watch: &mut crate::live_switch::Watch,
        live: &str,
        _emails: &[(String, Option<String>)],
    ) -> crate::live_switch::Watched {
        self.note(format!("watch claude {live}"));
        if self
            .elsewhere
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return crate::live_switch::Watched::Elsewhere;
        }
        crate::live_switch::Watched::Same
    }

    /// The 5-hour limit resets in an hour, the weekly one in three days. An account with no use set has no connection.
    fn usage_of(&self, ai: &str, id: &str) -> Result<AccountUse, Unread> {
        use crate::usage_feed::{AiUsage, Limit, Report, Window, unix_now};
        self.note(format!("usage {ai} {id}"));
        let fails = self
            .use_fails
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((_, why)) = fails.iter().find(|((a, i), _)| a == ai && i == id) {
            return Err(*why);
        }
        let usages = self.usages.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((_, r)) = usages.iter().find(|(i, _)| i == id) else {
            return Err(Unread {
                failure: crate::usage_api::Failure::Network,
                gone: false,
            });
        };
        let now = unix_now();
        let limit = |p: Option<u8>, after: i64| {
            p.map(|p| Limit {
                used: f32::from(p),
                resets_at: now + after,
            })
        };
        let used = AccountUse::Claude(Report {
            five_hour: limit(r.five_hour, 3_600),
            weekly: limit(r.weekly, 3 * 86_400),
            models: r.fable.map(|p| {
                vec![crate::usage_feed::ModelLimit {
                    name: "Fable".into(),
                    limit: limit(Some(p), 3 * 86_400),
                }]
            }),
        });
        if ai != "codex" {
            return Ok(used);
        }
        Ok(AccountUse::Codex(AiUsage {
            limits: [Window::FiveHour, Window::Weekly]
                .into_iter()
                .filter_map(|w| used.main(w, now))
                .collect(),
            ..AiUsage::default()
        }))
    }
}

/// A shared door.
pub type Io = Arc<dyn AccountsIo>;

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> String {
        use base64::Engine;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s)
    }

    /// Rule 1600: the AIs' own sign-out commands, with the variables a status check takes out; never one for agy, and
    /// never an account variable (it is the default home's).
    #[test]
    fn the_sign_out_is_the_ais_own_command_in_the_default_home() {
        assert_eq!(sign_out_args("claude"), Some(&["auth", "logout"][..]));
        assert_eq!(sign_out_args("codex"), Some(&["logout"][..]));
        assert_eq!(sign_out_args("agy"), None);
        assert_eq!(sign_out_opts("claude").remove, CLAUDE_TOKEN_VARS);
        for ai in AIS {
            assert!(sign_out_opts(ai).set.is_empty());
        }
    }

    /// Rule 1600: a sign-out counts only once the login is gone; a program that is missing, fails, hangs or leaves the
    /// login says so in Flare's words; an account with no login there runs nothing. The program is a script in a temp
    /// folder and the "login" a file beside it: no real program and no real login.
    #[test]
    fn a_sign_out_counts_only_once_the_login_is_gone() {
        let tmp = tempfile::tempdir().expect("a temp dir");
        let login = tmp.path().join("login");
        let keyring = tmp.path().join("keyring");
        let script = |name: &str, win: &str, unix: &str| {
            let p = tmp
                .path()
                .join(format!("{name}{}", if cfg!(windows) { ".cmd" } else { "" }));
            let text = if cfg!(windows) {
                format!("@echo off\r\n{win}\r\n")
            } else {
                format!("#!/bin/sh\n{unix}\n")
            };
            std::fs::write(&p, text).unwrap(); // sync-ok: test fixture
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap(); // sync-ok: test fixture
            }
            p
        };
        let read = || AccountRead {
            login: login.is_file(),
            ..Default::default()
        };
        let ask_for = |ai: &str, p: Option<&Path>, max: u64| {
            sign_out_with(
                ai,
                p,
                &read,
                &|| {
                    if login.is_file() || keyring.is_file() {
                        Status::SignedIn
                    } else {
                        Status::SignedOut
                    }
                },
                Duration::from_millis(max),
            )
        };
        let ask = |p: Option<&Path>, max: u64| ask_for("claude", p, max);
        let works = script(
            "works",
            "if \"%1 %2\"==\"auth logout\" del \"%~dp0login\"",
            "[ \"$1 $2\" = \"auth logout\" ] && rm \"$(dirname \"$0\")/login\"",
        );
        assert_eq!(ask(None, 1), Ok(()), "signed out already: nothing runs");
        std::fs::write(&login, "x").unwrap(); // sync-ok: test fixture
        let err = |r: Result<(), String>| r.unwrap_err();
        assert_eq!(
            err(ask(None, 1)),
            format!(
                "Claude was not signed out: its program was not found on {}.",
                flare_settings::accounts::THIS_COMPUTER
            )
        );
        let fails = script("fails", "exit /b 3", "exit 3");
        assert_eq!(
            err(ask(Some(&fails), 20_000)),
            "Claude was not signed out: its sign-out failed."
        );
        let lies = script("lies", "exit /b 0", "exit 0");
        assert!(err(ask(Some(&lies), 20_000)).contains("its login is still there"));
        let hangs = script("hangs", "ping -n 20 127.0.0.1 >nul", "sleep 20");
        assert!(err(ask(Some(&hangs), 500)).contains("did not answer in time"));
        assert!(login.is_file());
        assert_eq!(ask(Some(&works), 20_000), Ok(()));
        assert!(!login.is_file());
        // A login the files do not show (Codex in the system's keyring): it is signed out too, never only taken off the
        // list, and the sign-out's word is not enough for it.
        std::fs::write(&keyring, "x").unwrap(); // sync-ok: test fixture
        assert!(err(ask_for("codex", Some(&lies), 20_000)).contains("its login is still there"));
        let codex = script(
            "codex",
            "if \"%1\"==\"logout\" del \"%~dp0keyring\"",
            "[ \"$1\" = \"logout\" ] && rm \"$(dirname \"$0\")/keyring\"",
        );
        assert_eq!(ask_for("codex", Some(&codex), 20_000), Ok(()));
        assert!(!keyring.is_file(), "the program ran");
        // The login went and the program still ended badly: it is out.
        std::fs::write(&login, "x").unwrap(); // sync-ok: test fixture
        let odd = script(
            "odd",
            "del \"%~dp0login\"\r\nexit /b 3",
            "rm \"$(dirname \"$0\")/login\"; exit 3",
        );
        assert_eq!(ask(Some(&odd), 20_000), Ok(()));
    }

    /// Rule 1607: a Flare started from a Flare tab on an extra account drops that tab's variable, so its default account
    /// is the user's own home and "Remove and sign out" never signs the extra one out; a folder the user chose stays.
    #[test]
    fn an_inherited_extra_account_is_never_the_default_one() {
        let of = |claude: &str, codex: &str| {
            let (claude, codex) = (claude.to_string(), codex.to_string());
            inherited_account_vars(&move |k| match k {
                CLAUDE_VAR => Some(claude.clone()),
                CODEX_VAR => Some(codex.clone()),
                _ => None,
            })
        };
        assert_eq!(
            of("any/profile/accounts/claude/3fa9c2d1", "D:/my-codex"),
            [CLAUDE_VAR]
        );
        assert_eq!(
            of("D:/my-claude", "any/profile/accounts/codex/3fa9c2d1"),
            [CODEX_VAR]
        );
        assert!(of("D:/my-claude", "").is_empty());
        let main = include_str!("main.rs");
        let body = &main[main.find("\nfn main() {").expect("main")..];
        let at = |s: &str| body.find(s).expect(s);
        assert!(at("accounts::forget_inherited_accounts();") < at("backend::prewarm_if_gpu("));
    }

    /// Rule 1533: the default Codex account is always the user's own home, even while an extra one is in use (its
    /// row, its status and "Open its folder" never read the extra account's `auth.json`). Fixture paths only: nothing
    /// is read.
    #[test]
    fn the_default_codex_account_never_follows_the_extra_one_in_use() {
        let home = PathBuf::from("fixture-home");
        let io = RealIo {
            profile: PathBuf::from("fixture-profile"),
            home: Some(home.clone()),
        };
        let own = Some(home.join(".codex"));
        let extra = account_dir(Path::new("fixture-profile"), "codex", "3fa9c2d1");
        set_active_dir("codex", extra.clone());
        let got = io.folder("codex", DEFAULT_ID);
        let got_extra = io.folder("codex", "3fa9c2d1");
        set_active_dir("codex", None);
        assert_eq!(got, own);
        assert_eq!(got_extra, extra);
    }

    /// Rule 1666: each account is read with its own login, wherever a switch put it. With no live note the default's is
    /// in the home and an extra one's in its folder; with one, the live account's is in the home and the default's in its
    /// parked folder. Temp folders only; nothing is sent.
    #[test]
    fn each_account_is_read_with_its_own_login_in_both_modes() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        let io = RealIo {
            profile: t.path().join("profile"),
            home: Some(home.clone()),
        };
        let put = |dir: PathBuf, file: &str, token: &str| {
            std::fs::create_dir_all(&dir).unwrap();
            let text = format!(r#"{{"claudeAiOauth":{{"accessToken":"{token}"}}}}"#);
            std::fs::write(dir.join(file), &text).unwrap();
            (Some(text), false)
        };
        let creds = crate::live_switch::CREDS;
        let in_home = put(home.join(".claude"), creds, "FAKE-HOME");
        let extra = put(
            account_dir(&io.profile, "claude", "3fa9c2d1").unwrap(),
            creds,
            "FAKE-EXTRA",
        );
        let parked = put(
            crate::live_switch::parked_dir(&io.profile, DEFAULT_ID),
            creds,
            "FAKE-PARKED",
        );
        assert_eq!(io.login_text("claude", DEFAULT_ID), in_home);
        assert_eq!(io.login_text("claude", "3fa9c2d1"), extra);
        crate::live_switch::write_live_id(&io.profile, "3fa9c2d1").unwrap();
        assert_eq!(io.login_text("claude", DEFAULT_ID), parked);
        assert_eq!(io.login_text("claude", "3fa9c2d1"), in_home);
        // Codex has no live place: its own folder always.
        let own = put(home.join(".codex"), "auth.json", "FAKE-CODEX");
        let other = put(
            account_dir(&io.profile, "codex", "3fa9c2d1").unwrap(),
            "auth.json",
            "FAKE-CODEX-2",
        );
        assert_eq!(io.login_text("codex", DEFAULT_ID), own);
        assert_eq!(io.login_text("codex", "3fa9c2d1"), other);
        assert_eq!(io.login_text("agy", DEFAULT_ID), (None, false));
    }

    /// A Claude login is called gone only when that is sure: no file, or a whole one with no token. One that is half
    /// written, cannot be read or has expired is still there. On a Mac no file proves it (the keychain). No login here
    /// is one that is sent.
    #[test]
    fn a_missing_or_tokenless_claude_login_is_gone_and_a_half_written_one_is_not() {
        use crate::usage_api::Failure;
        let t = tempfile::tempdir().unwrap();
        let io = RealIo {
            profile: t.path().join("profile"),
            home: Some(t.path().join("home")),
        };
        let mac = cfg!(target_os = "macos");
        assert_eq!(io.reads_others("claude"), !mac);
        assert!(io.reads_others("codex"));
        let unread = |failure, gone| Err(Unread { failure, gone });
        let ask = || io.usage_of("claude", "3fa9c2d1");
        assert_eq!(ask(), unread(Failure::NoLogin, !mac), "no file");
        let dir = account_dir(&io.profile, "claude", "3fa9c2d1").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(crate::live_switch::CREDS);
        for (text, failure, gone) in [
            ("{}", Failure::NoLogin, !mac),
            (
                r#"{"claudeAiOauth":{"accessToken":""}}"#,
                Failure::NoLogin,
                !mac,
            ),
            ("", Failure::NoLogin, false),
            (r#"{"claudeAiOauth":{"acc"#, Failure::NoLogin, false),
            (
                r#"{"claudeAiOauth":{"accessToken":"FAKE","refreshToken":"FAKE","expiresAt":1}}"#,
                Failure::Expired,
                false,
            ),
            // Nothing to renew it with: the person signs in again (rule 2216).
            (
                r#"{"claudeAiOauth":{"accessToken":"FAKE","expiresAt":1}}"#,
                if mac {
                    Failure::Expired
                } else {
                    Failure::Refused
                },
                false,
            ),
        ] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(ask(), unread(failure, gone), "{text}");
        }
        // Something that is there and cannot be read as a file.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(ask(), unread(Failure::NoLogin, false), "unreadable");
    }

    /// Rule 1545: a relink says whether the conversations are linked, and never makes again the folder of an account
    /// that was removed (its links would reach every conversation and nothing would unlink them). Temp folders only.
    #[test]
    fn a_relink_reports_its_links_and_never_brings_back_a_removed_folder() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        std::fs::create_dir_all(home.join(".claude").join("projects")).unwrap();
        let io = RealIo {
            profile: t.path().join("profile"),
            home: Some(home),
        };
        let acct = account_dir(&io.profile, "claude", "3fa9c2d1").unwrap();
        assert!(!io.relink("claude", "3fa9c2d1"));
        assert!(!acct.exists(), "a folder that is gone is not made");
        io.make("claude", "3fa9c2d1").unwrap();
        assert!(io.relink("claude", "3fa9c2d1"));
        assert!(is_link(&acct.join("projects")));
        io.remove("claude", "3fa9c2d1").unwrap();
        assert!(!io.relink("claude", "3fa9c2d1"));
        assert!(!acct.exists());
        assert!(
            t.path()
                .join("home")
                .join(".claude")
                .join("projects")
                .is_dir()
        );
    }

    /// Rule 1542: a tab's variables give back the accounts `tabs.json` keeps; a folder that is not an account's gives
    /// none, and the default accounts (no variable) give none.
    #[test]
    fn a_tabs_variables_name_its_accounts_and_nothing_else() {
        let profile = Path::new("fixture-profile");
        let picks = vec![
            ("claude".to_string(), "3fa9c2d1".to_string()),
            ("codex".to_string(), "0badf00d".to_string()),
        ];
        let env = tab_env(profile, &picks, &|_, _| true);
        assert_eq!(picks_of_env(&env), picks);
        assert!(picks_of_env(&[]).is_empty());
        for (var, dir) in [
            (CLAUDE_VAR, "C:/Users/x/.claude"),
            (CLAUDE_VAR, "fixture-profile/accounts/codex/3fa9c2d1"),
            (CLAUDE_VAR, "fixture-profile/accounts/claude/../x"),
            ("PATH", "fixture-profile/accounts/claude/3fa9c2d1"),
        ] {
            assert!(
                picks_of_env(&[(var.to_string(), dir.to_string())]).is_empty(),
                "{dir}"
            );
        }
    }

    #[test]
    fn claude_reads_the_email_and_the_plans_display_name() {
        let r = claude_account_from(
            r#"{"oauthAccount":{"emailAddress":"name@example.com","planDisplayName":"Ultra","accountUuid":"x"},"projects":{}}"#,
        );
        assert_eq!(r.email, Email::new("name@example.com"));
        assert_eq!(r.plan.as_deref(), Some("Ultra"));
        assert_eq!(claude_account_from("{"), AccountRead::default());
        assert_eq!(claude_account_from("{}"), AccountRead::default());
    }

    #[test]
    fn codex_reads_the_email_and_plan_from_its_id_token_only() {
        let claims = r#"{"email":"name@example.com","https://api.openai.com/auth":{"chatgpt_plan_type":"pro"}}"#;
        let token = format!("{}.{}.sig", b64("{}"), b64(claims));
        let auth = format!(
            r#"{{"tokens":{{"id_token":"{token}","access_token":"SECRET","refresh_token":"R"}}}}"#
        );
        let r = codex_account_from(&auth);
        assert_eq!(r.email, Email::new("name@example.com"));
        assert_eq!(r.plan.as_deref(), Some("Pro"));
        assert_eq!(
            codex_account_from(r#"{"tokens":{}}"#),
            AccountRead::default()
        );
        assert!(!format!("{r:?}").contains("SECRET") && !format!("{r:?}").contains("name@"));
    }

    #[test]
    fn codex_shows_the_plan_under_the_name_it_is_sold_as() {
        for (code, name) in [("prolite", "Pro"), ("pro", "Pro"), ("plus", "Plus")] {
            let claims =
                format!(r#"{{"https://api.openai.com/auth":{{"chatgpt_plan_type":"{code}"}}}}"#);
            let token = format!("{}.{}.sig", b64("{}"), b64(&claims));
            let r = codex_account_from(&format!(r#"{{"tokens":{{"id_token":"{token}"}}}}"#));
            assert_eq!(r.plan.as_deref(), Some(name), "{code}");
        }
    }

    #[test]
    fn agy_reads_the_email_from_its_status_words() {
        assert_eq!(
            agy_email_from("Signed in as name@example.com (Google OAuth).\n"),
            Email::new("name@example.com")
        );
        assert_eq!(agy_email_from("Not signed in."), None);
    }

    /// Rule 1536: each AI's signals.
    #[test]
    fn the_status_signals() {
        assert_eq!(
            claude_status_from(r#"{"loggedIn":true,"authMethod":"claude.ai"}"#, true),
            Status::SignedIn
        );
        assert_eq!(
            claude_status_from(r#"{"loggedIn":false}"#, true),
            Status::Expired
        );
        assert_eq!(
            claude_status_from(r#"{"loggedIn":false}"#, false),
            Status::SignedOut
        );
        assert_eq!(claude_status_from("error", false), Status::SignedOut);
        assert_eq!(
            codex_status_from("Logged in using ChatGPT\n", true),
            Status::SignedIn
        );
        assert_eq!(codex_status_from("Not logged in\n", true), Status::Expired);
        assert_eq!(
            codex_status_from("Not logged in\n", false),
            Status::SignedOut
        );
        assert_eq!(
            agy_status_from("Signed in as a@b (Google OAuth)."),
            Status::SignedIn
        );
        assert_eq!(agy_status_from("Please sign in"), Status::SignedOut);
    }

    /// Rule 1535: a default account adds nothing; an extra one adds its variable; an id that is gone adds nothing.
    #[test]
    fn a_tab_gets_the_variables_of_its_extra_accounts_only() {
        let profile = PathBuf::from(if cfg!(windows) { r"C:\P" } else { "/P" });
        let mut a = Accounts::default();
        assert!(tab_accounts(&a).is_empty());
        a.add("claude", "3fa9c2d1");
        a.add("codex", "00c0ffee");
        a.set_active("claude", "3fa9c2d1");
        let picks = tab_accounts(&a);
        assert_eq!(picks, vec![("claude".to_string(), "3fa9c2d1".to_string())]);
        let env = tab_env(&profile, &picks, &|ai, id| {
            a.of(ai).is_some_and(|x| x.find(id).is_some())
        });
        assert_eq!(env.len(), 1);
        assert_eq!(env[0].0, CLAUDE_VAR);
        assert!(env[0].1.ends_with(&format!(
            "accounts{}claude{}3fa9c2d1",
            std::path::MAIN_SEPARATOR,
            std::path::MAIN_SEPARATOR
        )));
        let gone = vec![("codex".to_string(), "deadbeef".to_string())];
        assert!(
            tab_env(&profile, &gone, &|ai, id| a
                .of(ai)
                .is_some_and(|x| x.find(id).is_some()))
            .is_empty()
        );
        let default = vec![("claude".to_string(), DEFAULT_ID.to_string())];
        assert!(tab_env(&profile, &default, &|_, _| true).is_empty());
    }

    /// Rule 1539: folders are linked, files are hard links made again, and the user's own folder is never changed.
    #[test]
    fn the_shared_setup_links_back_and_main_is_never_touched() {
        let t = tempfile::tempdir().unwrap();
        let main = t.path().join("main");
        let acct = t.path().join("acct");
        std::fs::create_dir_all(main.join("skills").join("one")).unwrap();
        std::fs::write(main.join("skills").join("one").join("SKILL.md"), "skill").unwrap();
        std::fs::create_dir_all(main.join("projects")).unwrap();
        std::fs::write(main.join("CLAUDE.md"), "rules").unwrap();
        std::fs::write(main.join(".credentials.json"), "LOGIN").unwrap();
        link_shared("claude", &main, &acct).unwrap();
        assert!(is_link(&acct.join("skills")));
        assert_eq!(
            std::fs::read_to_string(acct.join("skills").join("one").join("SKILL.md")).unwrap(),
            "skill"
        );
        assert_eq!(
            std::fs::read_to_string(acct.join("CLAUDE.md")).unwrap(),
            "rules"
        );
        assert!(
            !acct.join(".credentials.json").exists(),
            "the login is never shared"
        );
        assert!(
            !acct.join("projects").exists(),
            "the setup links share no history (link_history does)"
        );
        // The account's own rules file went its own way (a rename): the next link makes it the user's again.
        std::fs::remove_file(acct.join("CLAUDE.md")).unwrap();
        std::fs::write(acct.join("CLAUDE.md"), "changed").unwrap();
        link_shared("claude", &main, &acct).unwrap();
        for dir in [&main, &acct] {
            assert_eq!(
                std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap(),
                "rules"
            );
        }
        // A second run changes nothing.
        link_shared("claude", &main, &acct).unwrap();
        assert!(is_link(&acct.join("skills")));
    }

    /// Rule 1538: removing an account unlinks first; the user's own folder and its files survive.
    #[test]
    fn removing_an_account_never_reaches_through_its_links() {
        let t = tempfile::tempdir().unwrap();
        let main = t.path().join("main");
        let acct = t.path().join("acct");
        std::fs::create_dir_all(main.join("hooks")).unwrap();
        std::fs::write(main.join("hooks").join("sentinel.txt"), "keep").unwrap();
        std::fs::write(main.join("CLAUDE.md"), "rules").unwrap();
        // Rule 1543: the shared conversations sit behind junctions and a hard link; removing the account never
        // reaches them.
        std::fs::create_dir_all(main.join("projects").join("C--w")).unwrap();
        std::fs::write(
            main.join("projects").join("C--w").join("transcript.jsonl"),
            "keep",
        )
        .unwrap();
        std::fs::write(main.join("history.jsonl"), "prompts\n").unwrap();
        link_shared("claude", &main, &acct).unwrap();
        link_history("claude", &main, &acct).unwrap();
        assert!(is_link(&acct.join("projects")));
        std::fs::write(acct.join(".credentials.json"), "x").unwrap();
        remove_account_dir(&acct).unwrap();
        assert!(!acct.exists());
        assert_eq!(
            std::fs::read_to_string(main.join("projects").join("C--w").join("transcript.jsonl"))
                .unwrap(),
            "keep"
        );
        assert_eq!(
            std::fs::read_to_string(main.join("history.jsonl")).unwrap(),
            "prompts\n"
        );
        assert_eq!(
            std::fs::read_to_string(main.join("hooks").join("sentinel.txt")).unwrap(),
            "keep"
        );
        assert_eq!(
            std::fs::read_to_string(main.join("CLAUDE.md")).unwrap(),
            "rules"
        );
        assert!(
            remove_account_dir(&acct).is_ok(),
            "nothing to remove is fine"
        );
    }

    /// Rule 1602: an account that has conversations of its own (from before the sharing, or where the links could not be
    /// made) leaves them behind when it is removed: its login and everything else goes, nothing shared is touched.
    #[test]
    fn a_removed_accounts_own_conversations_stay() {
        let t = tempfile::tempdir().unwrap();
        let main = t.path().join("home").join(".claude");
        std::fs::create_dir_all(main.join("projects").join("C--w")).unwrap();
        let shared = main.join("projects").join("C--w").join("s.jsonl");
        std::fs::write(&shared, "keep").unwrap();
        let acct = t.path().join("accounts").join("claude").join("3fa9c2d1");
        let own = acct.join("projects").join("C--x");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("old.jsonl"), "mine").unwrap();
        link_history("claude", &main, &acct).unwrap();
        std::fs::write(acct.join(".credentials.json"), "x").unwrap();
        std::fs::create_dir_all(acct.join("cache").join("a")).unwrap();
        let io = RealIo {
            profile: t.path().to_path_buf(),
            home: Some(t.path().join("home")),
        };
        for _ in 0..2 {
            AccountsIo::remove(&io, "claude", "3fa9c2d1").unwrap();
            let left: Vec<_> = std::fs::read_dir(&acct)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            assert_eq!(left, ["projects.own"]);
        }
        let chat = acct.join("projects.own").join("C--x").join("old.jsonl");
        assert_eq!(std::fs::read_to_string(chat).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(&shared).unwrap(), "keep");
        assert!(!io.remove_ghost("claude", "3fa9c2d1").unwrap());
        assert!(acct.join("projects.own").is_dir());
    }

    /// Rule 1609: the folder Claude made again for a removed account goes when it is empty and signed out. One with a
    /// login, with conversations of its own, or that cannot be read for sure stays whole, and nothing behind a link is
    /// touched.
    #[test]
    fn a_folder_made_again_goes_only_when_it_holds_nothing_of_the_users() {
        let t = tempfile::tempdir().unwrap();
        let main = t.path().join("main");
        let chat = main.join("projects").join("C--w").join("s.jsonl");
        std::fs::create_dir_all(chat.parent().unwrap()).unwrap();
        std::fs::write(&chat, "keep").unwrap();
        let n = std::cell::Cell::new(0);
        let ghost = |files: &[(&str, &str)]| {
            n.set(n.get() + 1);
            let g = t.path().join(format!("g{}", n.get()));
            std::fs::create_dir_all(g.join("projects").join("empty")).unwrap();
            for (name, text) in files {
                let p = g.join(name);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            g
        };
        let go = |ai: &str, g: &Path| remove_ghost_dir(ai, g, &|| true).unwrap();
        let empty = ghost(&[(".claude.json", r#"{"theme":"dark"}"#)]);
        std::fs::remove_dir_all(empty.join("projects")).unwrap();
        dir_link(&main.join("projects"), &empty.join("projects")).unwrap();
        assert!(!remove_ghost_dir("claude", &empty, &|| false).unwrap());
        assert!(empty.exists(), "a login no file shows");
        assert!(go("claude", &empty));
        assert!(!empty.exists());
        assert!(go("claude", &empty), "one that is gone is fine");
        assert_eq!(std::fs::read_to_string(&chat).unwrap(), "keep");
        for (ai, files) in [
            ("claude", [(".credentials.json", "x")]),
            ("claude", [(".claude.json", r#"{"oauthAccount":{}}"#)]),
            ("claude", [(".claude.json", "{ half a file")]),
            ("claude", [("projects/C--w/a.jsonl", "chat")]),
            ("claude", [("projects.own-2/C--w/a.jsonl", "chat")]),
            ("codex", [("auth.json", "x")]),
            ("codex", [("sessions/2026/a.jsonl", "chat")]),
        ] {
            let g = ghost(&files);
            assert!(!go(ai, &g), "{files:?}");
            assert!(g.join(files[0].0).is_file());
        }
        // The folder itself is a link: what it points at is never listed or changed.
        let link = t.path().join("link");
        dir_link(&main, &link).unwrap();
        assert!(!go("claude", &link));
        assert!(remove_account_dir(&link).is_err());
        assert!(chat.is_file());
    }

    /// Rule 1617: the folder of a given-up sign-in goes only when no file shows a login and the AI's own program says
    /// signed out, in words that are its own. Nothing behind a link is touched.
    #[test]
    fn a_given_up_folder_goes_only_when_signed_out_for_sure() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        for ai in AIS.into_iter().filter(|a| multi(a)) {
            let main = format!(".{ai}");
            let main = main.as_str();
            std::fs::create_dir_all(home.join(main).join("skills")).unwrap();
            std::fs::write(home.join(main).join("skills").join("a.md"), "keep").unwrap();
            let io = RealIo {
                profile: t.path().to_path_buf(),
                home: Some(home.clone()),
            };
            let acct = account_dir(t.path(), ai, "3fa9c2d1").unwrap();
            std::fs::create_dir_all(&acct).unwrap();
            dir_link(&home.join(main).join("skills"), &acct.join("skills")).unwrap();
            let go = |word: Option<bool>| io.discard_with(ai, "3fa9c2d1", &|| word).unwrap();
            assert_eq!(go(None), Login::Unsure, "{ai}: the check failed");
            assert_eq!(go(Some(true)), Login::Yes, "{ai}: a login in the keyring");
            let file = acct.join(if ai == "claude" {
                ".credentials.json"
            } else {
                "auth.json"
            });
            std::fs::write(&file, "{}").unwrap();
            assert_eq!(go(Some(false)), Login::Yes, "{ai}: a login's file");
            std::fs::remove_file(&file).unwrap();
            assert!(acct.is_dir());
            assert_eq!(go(Some(false)), Login::No);
            assert!(!acct.exists());
            assert_eq!(go(None), Login::No, "{ai}: no folder, no login");
            let kept = home.join(main).join("skills").join("a.md");
            assert_eq!(std::fs::read_to_string(kept).unwrap(), "keep");
        }
        for (ai, out, word) in [
            ("claude", r#"{"loggedIn":false}"#, Some(false)),
            ("claude", r#"{"loggedIn":true}"#, Some(true)),
            ("claude", "command failed", None),
            ("codex", "Not logged in\n", Some(false)),
            ("codex", "Logged in using ChatGPT\n", Some(true)),
            ("codex", "Error loading config.toml", None),
            ("codex", "", None),
        ] {
            assert_eq!(login_word(ai, out), word, "{ai}: {out}");
        }
    }

    /// Rule 1609: only folders named as an account's are looked at, and none while the list cannot be read.
    #[test]
    fn a_broken_list_makes_no_folder_a_removed_one() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("accounts").join("claude");
        for d in ["3fa9c2d1", "notes", "..x"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        assert!(account_folders(t.path(), "claude").is_empty(), "no list");
        let list = t.path().join(flare_settings::accounts::FILE);
        std::fs::write(&list, "{ half").unwrap();
        assert!(account_folders(t.path(), "claude").is_empty());
        flare_settings::accounts::save(t.path(), &Accounts::default()).unwrap();
        assert_eq!(account_folders(t.path(), "claude"), ["3fa9c2d1"]);
        assert!(account_folders(t.path(), "agy").is_empty());
    }

    /// Rule 1609: a pick that is not listed any more gives way to the account in use; a listed one stays.
    #[test]
    fn a_gone_pick_is_settled_on_the_account_in_use() {
        let pick = |ai: &str, id: &str| (ai.to_string(), id.to_string());
        let gone = [
            pick("claude", "ff3d02f9"),
            // The other AI's pick is settled on its own.
            pick("codex", "0badf00d"),
        ];
        let mut a = Accounts::default();
        assert!(settled_picks(&a, &gone).is_empty());
        assert_eq!(gone_picks(&a, &gone), gone);
        a.add("claude", "3fa9c2d1");
        a.add("claude", "5be0a7c4");
        a.set_active("claude", "3fa9c2d1");
        assert_eq!(settled_picks(&a, &gone), [pick("claude", "3fa9c2d1")]);
        let own = [pick("claude", "5be0a7c4")];
        assert_eq!(settled_picks(&a, &own), own);
        assert!(gone_picks(&a, &own).is_empty());
        assert!(
            settled_picks(&a, &[]).is_empty(),
            "the default one is listed"
        );
        a.remove("claude", DEFAULT_ID);
        assert_eq!(settled_picks(&a, &[]), [pick("claude", "3fa9c2d1")]);
        // Rule 1617: a restored sign-in tab keeps the account it is for.
        a.begin("codex", "0badf00d");
        assert_eq!(gone_picks(&a, &gone), [pick("claude", "ff3d02f9")]);
        assert!(settled_picks(&a, &gone).contains(&pick("codex", "0badf00d")));
    }

    /// Rule 1543: every account of an AI sees the same conversations. Claude's `projects`, `todos` and
    /// `file-history` and Codex's `sessions` become junctions to the user's own folder; the prompt history is a hard
    /// link made once; a history folder the account had of its own is kept aside in the account's folder, never merged
    /// into the user's; the login stays the account's own; and nothing in the user's folder is written.
    #[test]
    fn an_accounts_conversations_are_the_users_own() {
        let t = tempfile::tempdir().unwrap();
        let main = t.path().join("main");
        let acct = t.path().join("acct");
        let conv = main.join("projects").join("C--w");
        std::fs::create_dir_all(&conv).unwrap();
        std::fs::write(conv.join("5a1d0c2e.jsonl"), "session").unwrap();
        std::fs::create_dir_all(main.join("todos")).unwrap();
        std::fs::write(main.join("history.jsonl"), "one\n").unwrap();
        std::fs::write(main.join(".credentials.json"), "LOGIN").unwrap();
        // The account ran a session before the sharing: its folder is kept aside, whole.
        std::fs::create_dir_all(acct.join("projects").join("C--x")).unwrap();
        std::fs::write(acct.join("projects").join("C--x").join("old.jsonl"), "mine").unwrap();
        link_history("claude", &main, &acct).unwrap();
        assert!(is_link(&acct.join("projects")));
        assert!(is_link(&acct.join("todos")));
        assert!(
            !acct.join("file-history").exists(),
            "a folder the user has none of is not made"
        );
        assert_eq!(
            std::fs::read_to_string(acct.join("projects").join("C--w").join("5a1d0c2e.jsonl"))
                .unwrap(),
            "session"
        );
        assert_eq!(
            std::fs::read_to_string(acct.join("projects.own").join("C--x").join("old.jsonl"))
                .unwrap(),
            "mine"
        );
        assert!(
            !main.join("projects").join("C--x").exists(),
            "never merged into the user's own"
        );
        assert!(
            !acct.join(".credentials.json").exists(),
            "the login is never shared"
        );
        // A session written under the account lands in the user's own store, and a line added to the prompt
        // history in place is the user's too.
        std::fs::write(
            acct.join("projects").join("C--w").join("6b2e1d3f.jsonl"),
            "new",
        )
        .unwrap();
        assert!(conv.join("6b2e1d3f.jsonl").is_file());
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(acct.join("history.jsonl"))
                .unwrap();
            f.write_all(b"two\n").unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(main.join("history.jsonl")).unwrap(),
            "one\ntwo\n"
        );
        // Again: nothing changes, and the account's own prompt history is never replaced.
        std::fs::remove_file(acct.join("history.jsonl")).unwrap();
        std::fs::write(acct.join("history.jsonl"), "own\n").unwrap();
        link_history("claude", &main, &acct).unwrap();
        assert!(is_link(&acct.join("projects")));
        assert!(!acct.join("projects.own-2").exists());
        assert_eq!(
            std::fs::read_to_string(acct.join("history.jsonl")).unwrap(),
            "own\n"
        );
        assert_eq!(
            std::fs::read_to_string(main.join("history.jsonl")).unwrap(),
            "one\ntwo\n"
        );
        // Codex: its sessions.
        let cmain = t.path().join("cmain");
        let cacct = t.path().join("cacct");
        std::fs::create_dir_all(cmain.join("sessions").join("2026")).unwrap();
        std::fs::write(cmain.join("auth.json"), "LOGIN").unwrap();
        link_history("codex", &cmain, &cacct).unwrap();
        assert!(is_link(&cacct.join("sessions")));
        assert!(cacct.join("sessions").join("2026").is_dir());
        assert!(!cacct.join("auth.json").exists());
        assert!(link_history("agy", &cmain, &cacct).is_ok());
    }

    #[test]
    fn a_picture_is_cropped_to_its_centre_square_and_saved_as_png() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("wide.png");
        let mut img = image::RgbaImage::new(300, 100);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = if (100..200).contains(&x) {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            };
        }
        img.save(&src).unwrap();
        let dest = t.path().join("avatars").join("claude-default.png");
        import_avatar(&src, &dest).unwrap();
        let out = image::open(&dest).unwrap().to_rgba8();
        assert_eq!(out.dimensions(), (AVATAR_PX, AVATAR_PX));
        assert_eq!(
            out.get_pixel(64, 64).0[0],
            255,
            "the centre square is the red middle"
        );
        let bad = t.path().join("bad.png");
        std::fs::write(&bad, "not a picture").unwrap();
        assert!(import_avatar(&bad, &dest).is_err());
    }

    #[test]
    fn paths_stay_in_the_profile() {
        let p = PathBuf::from("prof");
        assert_eq!(
            account_dir(&p, "claude", "3fa9c2d1"),
            Some(p.join("accounts").join("claude").join("3fa9c2d1"))
        );
        assert_eq!(account_dir(&p, "claude", DEFAULT_ID), None);
        assert_eq!(account_dir(&p, "claude", "../evil1"), None);
        assert_eq!(
            avatar_file(&p, "agy", DEFAULT_ID),
            Some(p.join("avatars").join("agy-default.png"))
        );
    }

    #[test]
    fn the_fake_reads_and_runs_nothing_real() {
        let io = FakeIo::sample(PathBuf::from("prof"));
        assert_eq!(
            io.read("claude", DEFAULT_ID).email,
            Email::new("name@example.com")
        );
        assert_eq!(io.check("codex", DEFAULT_ID), Status::Expired);
        assert_eq!(io.load().claude.list.len(), 3);
    }

    /// A home with a default Claude account and an empty profile beside it: temp folders and made-up words only.
    fn seed_home(t: &Path, main: &Value) -> RealIo {
        let home = t.join("home");
        std::fs::create_dir_all(home.join(".claude").join("themes")).unwrap();
        std::fs::create_dir_all(home.join(".claude").join("projects")).unwrap();
        std::fs::write(home.join(".claude.json"), main.to_string()).unwrap();
        RealIo {
            profile: t.join("profile"),
            home: Some(home),
        }
    }

    fn json_at(p: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn a_folder_trusted_in_claude_is_known_by_its_own_name_alone() {
        let home = tempfile::tempdir().unwrap();
        let own = tempfile::tempdir().unwrap();
        let (a, key, under) = if cfg!(windows) {
            ("C:\\Work\\App", "C:/work/app", "C:\\Work\\App\\lib")
        } else {
            ("/work/app/", "/work/app", "/work/app/lib")
        };
        assert!(!claude_trusts(None, home.path(), a), "no file");
        let put = |dir: &Path, v: Value| {
            std::fs::write(dir.join(".claude.json"), v.to_string()).unwrap(); // sync-ok: test code
        };
        put(
            home.path(),
            serde_json::json!({"projects": {key: {"hasTrustDialogAccepted": true}}}),
        );
        assert!(claude_trusts(None, home.path(), a));
        assert!(!claude_trusts(None, home.path(), under));
        assert!(!claude_trusts(None, home.path(), ""));
        // Another account has said nothing yet.
        put(
            own.path(),
            serde_json::json!({"projects": {key: {"hasTrustDialogAccepted": false}}}),
        );
        assert!(!claude_trusts(Some(own.path()), home.path(), a));
        put(home.path(), serde_json::json!({"projects": [key]}));
        assert!(!claude_trusts(None, home.path(), a));
    }

    /// What Claude writes for a folder by itself, with nothing chosen but the trust (2.1.347).
    fn claudes_own_entry(trust: bool) -> Value {
        serde_json::json!({
            "allowedTools": [], "mcpContextUris": [], "mcpServers": {}, "enabledMcpjsonServers": [],
            "disabledMcpjsonServers": [], "hasTrustDialogAccepted": trust,
            "hasClaudeMdExternalIncludesApproved": false, "hasClaudeMdExternalIncludesWarningShown": false,
        })
    }

    /// Rule 1624: a new Claude account has the first-run answers, the MCP servers and the per-folder choices of the
    /// default one, nothing tied to a login, and still reads as signed out (rule 1617).
    #[test]
    fn a_new_claude_account_starts_set_up() {
        let t = tempfile::tempdir().unwrap();
        let main = serde_json::json!({
            "hasCompletedOnboarding": true,
            "lastOnboardingVersion": "2.1.63",
            "numStartups": 7,
            "oauthAccount": {"emailAddress": "main@example.com"},
            "primaryApiKey": "not-a-key",
            "userID": "main-user",
            "machineID": "main-machine",
            "knownAccounts": {"a": 1},
            "cachedGrowthBookFeatures": {"a": 1},
            "customApiKeyResponses": {"approved": ["yes-suffix"], "rejected": ["no-suffix"]},
            "mcpServers": {"one": {"command": "one", "env": {"A": "b"}}},
            "projects": {
                "C:/work/app": {
                    "hasTrustDialogAccepted": true,
                    "allowedTools": ["Bash(npm test:*)"],
                    "mcpServers": {"local": {"command": "local"}},
                    "disabledMcpServers": ["one"],
                    "hasClaudeMdExternalIncludesApproved": false,
                    "hasClaudeMdExternalIncludesWarningShown": true,
                    "enabledMcpjsonServers": ["old"],
                    "disabledMcpjsonServers": ["older"],
                    "lastSessionId": "s",
                    "lastCost": 1.5,
                },
                "c:/work/app": {"hasTrustDialogAccepted": true},
                "C:/not/accepted": claudes_own_entry(false),
            },
        });
        let io = seed_home(t.path(), &main);
        let main_json = t.path().join("home").join(".claude.json");
        let before = std::fs::read(&main_json).unwrap();
        io.make("claude", "3fa9c2d1").unwrap();
        let acct = account_dir(&io.profile, "claude", "3fa9c2d1").unwrap();
        assert_eq!(
            json_at(&acct.join(".claude.json")),
            serde_json::json!({
                "customApiKeyResponses": {"approved": [], "rejected": ["no-suffix"]},
                "hasCompletedOnboarding": true,
                "mcpServers": {"one": {"command": "one", "env": {"A": "b"}}},
                "projects": {
                    "C:/work/app": {
                        "hasTrustDialogAccepted": true,
                        "allowedTools": ["Bash(npm test:*)"],
                        "mcpServers": {"local": {"command": "local"}},
                        "disabledMcpServers": ["one"],
                        "hasClaudeMdExternalIncludesApproved": false,
                        "hasClaudeMdExternalIncludesWarningShown": true,
                    },
                    "c:/work/app": {"hasTrustDialogAccepted": true},
                },
            })
        );
        assert_eq!(std::fs::read(&main_json).unwrap(), before);
        assert!(is_link(&acct.join("themes")), "the user's own themes too");
        assert!(!acct.join(".claude.json.lock").exists());
        assert!(!may_hold_login("claude", &acct));
        assert_eq!(
            io.discard_with("claude", "3fa9c2d1", &|| Some(false))
                .unwrap(),
            Login::No
        );
        assert!(!acct.exists(), "a given-up sign-in leaves nothing");
        assert!(
            t.path()
                .join("home")
                .join(".claude")
                .join("themes")
                .is_dir()
        );
    }

    /// Rule 1624: what Claude writes by itself is no choice and is filled; every choice made in the account stays.
    #[test]
    fn a_relink_fills_what_an_account_lacks_and_keeps_its_choices() {
        let t = tempfile::tempdir().unwrap();
        let main = serde_json::json!({
            "hasCompletedOnboarding": true,
            "mcpServers": {"one": {"command": "main"}, "two": {"command": "two"}},
            "projects": {
                "C:/default": {
                    "hasTrustDialogAccepted": true, "allowedTools": ["A"], "mcpServers": {"l": {"command": "l"}},
                    "hasClaudeMdExternalIncludesApproved": true, "hasClaudeMdExternalIncludesWarningShown": true,
                },
                "C:/chosen": {
                    "hasTrustDialogAccepted": true, "allowedTools": ["A"], "mcpServers": {"l": {"command": "main"}},
                    "disabledMcpServers": ["one"],
                    "hasClaudeMdExternalIncludesApproved": true, "hasClaudeMdExternalIncludesWarningShown": true,
                },
            },
        });
        let io = seed_home(t.path(), &main);
        io.make("claude", "3fa9c2d1").unwrap();
        let file = account_dir(&io.profile, "claude", "3fa9c2d1")
            .unwrap()
            .join(".claude.json");
        let chosen = serde_json::json!({
            "hasTrustDialogAccepted": true, "allowedTools": ["B"], "mcpServers": {"l": {"command": "own"}},
            "disabledMcpServers": [],
            "hasClaudeMdExternalIncludesApproved": false, "hasClaudeMdExternalIncludesWarningShown": true,
        });
        // "/logout" in Claude sets `hasCompletedOnboarding` to false.
        let own = serde_json::json!({
            "hasCompletedOnboarding": false,
            "oauthAccount": {"emailAddress": "own@example.com"},
            "userID": "own-user",
            "mcpServers": {"one": {"command": "own"}},
            "projects": {"C:/default": claudes_own_entry(true), "C:/chosen": chosen, "C:/own": {"lastCost": 2}},
        });
        std::fs::write(&file, own.to_string()).unwrap();
        assert!(io.relink("claude", "3fa9c2d1"));
        let got = json_at(&file);
        assert_eq!(got["hasCompletedOnboarding"], true);
        assert_eq!(got["oauthAccount"], own["oauthAccount"]);
        assert_eq!(got["userID"], "own-user");
        assert_eq!(
            got["mcpServers"],
            serde_json::json!({"one": {"command": "own"}, "two": {"command": "two"}})
        );
        assert_eq!(got["projects"]["C:/chosen"], own["projects"]["C:/chosen"]);
        assert_eq!(got["projects"]["C:/own"], own["projects"]["C:/own"]);
        let filled = &got["projects"]["C:/default"];
        assert_eq!(filled["allowedTools"], serde_json::json!(["A"]));
        assert_eq!(filled["mcpServers"]["l"]["command"], "l");
        assert_eq!(filled["hasClaudeMdExternalIncludesApproved"], true);
        assert_eq!(filled["hasClaudeMdExternalIncludesWarningShown"], true);
        // Nothing is lacking now: the file is not written again.
        let stamp = std::fs::metadata(&file).unwrap().modified().unwrap();
        assert!(io.relink("claude", "3fa9c2d1"));
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), stamp);
    }

    /// Rule 1624: a default account that answered nothing gives nothing.
    #[test]
    fn an_unused_default_account_seeds_nothing() {
        let t = tempfile::tempdir().unwrap();
        let main = serde_json::json!({
            "hasCompletedOnboarding": false, "mcpServers": {}, "userID": "u",
            "projects": {"C:/a": claudes_own_entry(false)},
        });
        let io = seed_home(t.path(), &main);
        io.make("claude", "3fa9c2d1").unwrap();
        let acct = account_dir(&io.profile, "claude", "3fa9c2d1").unwrap();
        assert!(!acct.join(".claude.json").exists());
    }

    /// Rule 1633: a closed diff panel and the IDE choice of the default account reach an account that has none of its
    /// own; an account's own answer stays, and an open diff panel (Claude's own default) is never carried.
    #[test]
    fn the_users_claude_ui_choices_reach_an_account_that_lacks_them() {
        let t = tempfile::tempdir().unwrap();
        let main_json = t.path().join(".claude.json");
        let acct = t.path().join("acct");
        std::fs::create_dir_all(&acct).unwrap();
        let file = acct.join(".claude.json");
        let fresh = serde_json::json!({"numStartups": 1, "userID": "own-user"});

        // A new account: both choices come over.
        std::fs::write(
            &main_json,
            r#"{"diffSidebarOpen":false,"autoConnectIde":true,"userID":"main-user"}"#,
        )
        .unwrap();
        std::fs::write(&file, fresh.to_string()).unwrap();
        assert!(seed_claude_setup(&main_json, &acct).unwrap());
        let got = json_at(&file);
        assert_eq!(got["diffSidebarOpen"], false);
        assert_eq!(got["autoConnectIde"], true);
        assert_eq!(got["userID"], "own-user");

        // The account's own answers stay, false included.
        let own = serde_json::json!({"diffSidebarOpen": true, "autoConnectIde": false});
        std::fs::write(&file, own.to_string()).unwrap();
        assert!(!seed_claude_setup(&main_json, &acct).unwrap());
        assert_eq!(json_at(&file), own);

        // An open panel and an IDE choice of false: false is carried, open is not.
        std::fs::write(
            &main_json,
            r#"{"diffSidebarOpen":true,"autoConnectIde":false}"#,
        )
        .unwrap();
        std::fs::write(&file, fresh.to_string()).unwrap();
        assert!(seed_claude_setup(&main_json, &acct).unwrap());
        let got = json_at(&file);
        assert!(got.get("diffSidebarOpen").is_none());
        assert_eq!(got["autoConnectIde"], false);

        // Not a bool: nothing.
        std::fs::write(&main_json, r#"{"diffSidebarOpen":"no","autoConnectIde":1}"#).unwrap();
        std::fs::write(&file, fresh.to_string()).unwrap();
        assert!(!seed_claude_setup(&main_json, &acct).unwrap());
        assert_eq!(json_at(&file), fresh);
    }

    /// Rule 1624: while a Claude holds its own lock on the file nothing is written, and the next relink does it.
    #[test]
    fn a_seed_waits_for_claudes_lock() {
        let t = tempfile::tempdir().unwrap();
        let main = serde_json::json!({"hasCompletedOnboarding": true});
        let io = seed_home(t.path(), &main);
        let acct = account_dir(&io.profile, "claude", "3fa9c2d1").unwrap();
        let lock = acct.join(".claude.json.lock");
        std::fs::create_dir_all(&lock).unwrap();
        assert!(io.relink("claude", "3fa9c2d1"));
        assert!(!acct.join(".claude.json").exists());
        assert!(lock.is_dir(), "another program's lock is never taken away");
        std::fs::remove_dir(&lock).unwrap();
        assert!(io.relink("claude", "3fa9c2d1"));
        assert_eq!(
            json_at(&acct.join(".claude.json"))["hasCompletedOnboarding"],
            true
        );
        assert!(!lock.exists());
    }

    /// Rule 1624: a save that Claude makes between the read and the write (its last one takes no lock) is never lost,
    /// and neither is the seed.
    #[test]
    fn a_seed_never_loses_what_claude_saves_meanwhile() {
        let t = tempfile::tempdir().unwrap();
        let main_json = t.path().join("main.json");
        std::fs::write(&main_json, r#"{"hasCompletedOnboarding":true}"#).unwrap();
        for before in [None, Some(r#"{"numStartups":1}"#)] {
            let acct = t.path().join(if before.is_some() { "old" } else { "new" });
            std::fs::create_dir_all(&acct).unwrap();
            let file = acct.join(".claude.json");
            if let Some(b) = before {
                std::fs::write(&file, b).unwrap();
            }
            let mut saves = 0;
            let mut claude = || {
                saves += 1;
                if saves == 1 {
                    std::fs::write(&file, r#"{"numStartups":2}"#).unwrap();
                }
            };
            assert!(seed_claude_setup_with(&main_json, &acct, &mut claude).unwrap());
            assert_eq!(
                json_at(&file),
                serde_json::json!({"numStartups": 2, "hasCompletedOnboarding": true})
            );
            let left: Vec<_> = std::fs::read_dir(&acct).unwrap().flatten().collect();
            assert_eq!(left.len(), 1, "no temp file and no lock stay");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&file).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o600);
            }
        }
    }

    /// Rejected `ANTHROPIC_API_KEY` choices from `~/.claude.json` are seeded into an extra account's `.claude.json`
    /// without touching `main_json`, without overriding an explicit approval in the extra account, and without making
    /// an unsigned folder look signed in (rule 1617).
    #[test]
    fn rejected_api_keys_are_seeded_into_extra_claude_accounts() {
        let t = tempfile::tempdir().unwrap();
        let main_json = t.path().join(".claude.json");
        let acct = t.path().join("acct");
        std::fs::create_dir_all(&acct).unwrap();

        // No main file: nothing created.
        assert!(!seed_claude_setup(&main_json, &acct).unwrap());
        assert!(!acct.join(".claude.json").exists());

        // Main file has one rejected key: copied into a new `.claude.json`, and `may_hold_login` stays false.
        let main_body = r#"{"customApiKeyResponses":{"approved":[],"rejected":["key-suffix-1"]}}"#;
        std::fs::write(&main_json, main_body).unwrap();
        assert!(seed_claude_setup(&main_json, &acct).unwrap());
        let seeded: Value =
            serde_json::from_str(&std::fs::read_to_string(acct.join(".claude.json")).unwrap())
                .unwrap();
        assert_eq!(
            seeded.pointer("/customApiKeyResponses/rejected"),
            Some(&serde_json::json!(["key-suffix-1"]))
        );
        assert!(
            !may_hold_login("claude", &acct),
            "seeded rejections alone never count as a login (rule 1617)"
        );
        // Running again is a no-op.
        assert!(!seed_claude_setup(&main_json, &acct).unwrap());

        // Existing oauthAccount and explicit approval are preserved; only new unapproved rejections merge in.
        std::fs::write(
            &main_json,
            r#"{"customApiKeyResponses":{"approved":[],"rejected":["key-suffix-1","key-suffix-2"]}}"#,
        )
        .unwrap();
        std::fs::write(
            acct.join(".claude.json"),
            r#"{"oauthAccount":{"emailAddress":"a@example.com"},"customApiKeyResponses":{"approved":["key-suffix-1"],"rejected":[]}}"#,
        )
        .unwrap();
        assert!(seed_claude_setup(&main_json, &acct).unwrap());
        let merged: Value =
            serde_json::from_str(&std::fs::read_to_string(acct.join(".claude.json")).unwrap())
                .unwrap();
        assert_eq!(
            merged.pointer("/oauthAccount/emailAddress"),
            Some(&serde_json::json!("a@example.com"))
        );
        assert_eq!(
            merged.pointer("/customApiKeyResponses/approved"),
            Some(&serde_json::json!(["key-suffix-1"]))
        );
        assert_eq!(
            merged.pointer("/customApiKeyResponses/rejected"),
            Some(&serde_json::json!(["key-suffix-2"]))
        );

        // Corrupt account file is never overwritten.
        std::fs::write(acct.join(".claude.json"), "{ broken").unwrap();
        assert!(!seed_claude_setup(&main_json, &acct).unwrap());
        assert_eq!(
            std::fs::read_to_string(acct.join(".claude.json")).unwrap(),
            "{ broken"
        );
    }
}

#[cfg(test)]
mod live_tests {
    //! Rules 1660 and 1662: the tab variables with the relay on, and the reads after a live switch (a temp home and
    //! profile; never the real `~/.claude`).
    use super::*;
    use crate::live_switch::{CREDS, Done, Live, parked_dir};
    use std::fs;

    #[test]
    fn live_env_drops_the_claude_folder_and_adds_the_relay() {
        let env = vec![
            (
                CLAUDE_VAR.to_string(),
                "C:/p/accounts/claude/3fa9c2d1".to_string(),
            ),
            (
                CODEX_VAR.to_string(),
                "C:/p/accounts/codex/5be0a7c4".to_string(),
            ),
        ];
        let relay = crate::claude_relay::env_for("http://127.0.0.1:4545");
        let live = live_env(env.clone(), true, Some(&relay));
        assert!(live.iter().all(|(k, _)| k != CLAUDE_VAR));
        assert!(live.iter().any(|(k, _)| k == CODEX_VAR));
        assert!(
            live.iter()
                .any(|(k, v)| k == "ANTHROPIC_BASE_URL" && v == "http://127.0.0.1:4545")
        );
        assert_eq!(
            live_env(env.clone(), false, None),
            env,
            "live switch off: as before"
        );
    }

    /// Rule 1730: by default (no relay) the live switch drops only the Claude folder: no relay variable, so Remote
    /// Control works in every tab.
    #[test]
    fn by_default_live_env_drops_only_the_claude_folder() {
        let env = vec![
            (
                CLAUDE_VAR.to_string(),
                "C:/p/accounts/claude/3fa9c2d1".to_string(),
            ),
            (
                CODEX_VAR.to_string(),
                "C:/p/accounts/codex/5be0a7c4".to_string(),
            ),
        ];
        let live = live_env(env, true, None);
        assert_eq!(
            live,
            vec![(
                CODEX_VAR.to_string(),
                "C:/p/accounts/codex/5be0a7c4".to_string()
            )]
        );
        for var in [
            crate::claude_relay::BASE_VAR,
            crate::claude_relay::FIRST_PARTY_VAR,
            crate::claude_relay::LOOPBACK_VAR,
        ] {
            assert!(live.iter().all(|(k, _)| k != var), "{var} is not set");
        }
    }

    #[test]
    fn the_read_place_follows_the_live_account() {
        let p = Path::new("C:/p");
        assert_eq!(claude_read_dir(p, DEFAULT_ID, None), None);
        assert_eq!(
            claude_read_dir(p, "3fa9c2d1", None),
            account_dir(p, "claude", "3fa9c2d1")
        );
        assert_eq!(claude_read_dir(p, "3fa9c2d1", Some("3fa9c2d1")), None);
        assert_eq!(
            claude_read_dir(p, DEFAULT_ID, Some("3fa9c2d1")),
            Some(parked_dir(p, DEFAULT_ID))
        );
        assert_eq!(claude_read_dir(p, DEFAULT_ID, Some(DEFAULT_ID)), None);
    }

    fn oauth(email: &str) -> String {
        serde_json::json!({"oauthAccount": {"emailAddress": email, "accountUuid": "u"}, "numStartups": 3}).to_string()
    }

    /// Rule 1935: the real door moves the logins through this system's slot (on a Mac the keychain; here a stand-in in
    /// memory): a switch parks the default's login in its slot and writes no login file, and signing the parked
    /// default out takes its login out of that slot only.
    #[test]
    fn the_real_door_switches_through_this_systems_login_slot() {
        use crate::live_switch::LiveSlot;
        use crate::live_switch::tests::{Memory, use_system_slot};
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        let profile = t.path().join("profile");
        let live = Live::of_home(&home);
        fs::create_dir_all(&home).unwrap();
        fs::write(&live.state, oauth("a@example.com")).unwrap();
        let x = parked_dir(&profile, "3fa9c2d1");
        fs::create_dir_all(&x).unwrap();
        fs::write(x.join(".claude.json"), oauth("b@example.com")).unwrap();
        let m = Memory::new(false);
        let a = br#"{"claudeAiOauth":{"accessToken":"FAKE-A"}}"#;
        let b = br#"{"claudeAiOauth":{"accessToken":"FAKE-B"}}"#;
        m.put("live", a);
        m.put(&x.to_string_lossy(), b);
        use_system_slot(Some(LiveSlot::Memory(m.clone())));
        let io = RealIo {
            profile: profile.clone(),
            home: Some(home.clone()),
        };
        let emails = vec![
            (DEFAULT_ID.to_string(), Some("a@example.com".to_string())),
            ("3fa9c2d1".to_string(), Some("b@example.com".to_string())),
        ];
        let switched = io.make_live("3fa9c2d1", &emails);
        let def = parked_dir(&profile, DEFAULT_ID);
        let parked_a = m.get(&def.to_string_lossy());
        let signed_out = io.sign_out_default("claude");
        use_system_slot(None);
        assert_eq!(switched, Ok(Done::Switched));
        assert_eq!(m.get("live").as_deref(), Some(&b[..]));
        assert!(
            !live.creds.exists() && !def.join(CREDS).exists(),
            "no login file"
        );
        assert_eq!(
            crate::live_switch::email_in(&fs::read_to_string(&live.state).unwrap()).as_deref(),
            Some("b@example.com")
        );
        assert_eq!(parked_a.as_deref(), Some(&a[..]), "A parked in its slot");
        assert_eq!(signed_out, Ok(()));
        assert_eq!(
            m.get(&def.to_string_lossy()),
            None,
            "the parked default's login gone"
        );
        assert_eq!(
            m.get("live").as_deref(),
            Some(&b[..]),
            "the live login untouched"
        );
    }

    /// Rule 1660 through the real door: a switch notes the live account, the default is read from its parked copy
    /// afterwards and the live one from home, and signing the parked default out never touches the live login.
    #[test]
    fn after_a_live_switch_each_account_is_read_from_its_own_place() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        let profile = t.path().join("profile");
        let live = Live::of_home(&home);
        fs::create_dir_all(live.creds.parent().unwrap()).unwrap();
        fs::write(
            &live.creds,
            br#"{"claudeAiOauth":{"accessToken":"FAKE-A","subscriptionType":"pro"}}"#,
        )
        .unwrap();
        fs::write(&live.state, oauth("a@example.com")).unwrap();
        let x = parked_dir(&profile, "3fa9c2d1");
        fs::create_dir_all(&x).unwrap();
        fs::write(
            x.join(CREDS),
            br#"{"claudeAiOauth":{"accessToken":"FAKE-B","subscriptionType":"max"}}"#,
        )
        .unwrap();
        fs::write(x.join(".claude.json"), oauth("b@example.com")).unwrap();
        let io = RealIo {
            profile: profile.clone(),
            home: Some(home.clone()),
        };
        assert_eq!(
            io.read("claude", DEFAULT_ID).email,
            Email::new("a@example.com")
        );
        let emails = vec![
            (DEFAULT_ID.to_string(), Some("a@example.com".to_string())),
            ("3fa9c2d1".to_string(), Some("b@example.com".to_string())),
        ];
        assert_eq!(io.make_live("3fa9c2d1", &emails), Ok(Done::Switched));
        assert_eq!(
            crate::live_switch::read_live_id(&profile).as_deref(),
            Some("3fa9c2d1")
        );
        assert_eq!(
            io.read("claude", DEFAULT_ID).email,
            Email::new("a@example.com")
        );
        assert!(io.read("claude", DEFAULT_ID).login);
        assert_eq!(
            io.read("claude", "3fa9c2d1").email,
            Email::new("b@example.com")
        );
        // A stranger's login by hand (a login no account has parked, and its identity) is never overwritten.
        let b_live = fs::read(&live.creds).unwrap();
        fs::write(
            &live.creds,
            br#"{"claudeAiOauth":{"accessToken":"FAKE-STRANGER"}}"#,
        )
        .unwrap();
        fs::write(&live.state, oauth("stranger@example.com")).unwrap();
        assert_eq!(
            io.make_live(DEFAULT_ID, &emails),
            Err(crate::live_switch::Fail::OwnerUnknown)
        );
        fs::write(&live.creds, &b_live).unwrap();
        fs::write(&live.state, oauth("b@example.com")).unwrap();
        // The parked default signs out: its parked login goes, the live one stays.
        let before = fs::read(&live.creds).unwrap();
        assert_eq!(io.sign_out_default("claude"), Ok(()));
        assert!(!parked_dir(&profile, DEFAULT_ID).join(CREDS).exists());
        assert_eq!(fs::read(&live.creds).unwrap(), before);
    }

    /// A temp home and profile with A live and B parked, the door, and the accounts' emails.
    type TwoAccounts = (
        tempfile::TempDir,
        RealIo,
        Live,
        PathBuf,
        Vec<(String, Option<String>)>,
    );

    fn two_accounts() -> TwoAccounts {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        let profile = t.path().join("profile");
        let live = Live::of_home(&home);
        fs::create_dir_all(live.creds.parent().unwrap()).unwrap();
        fs::write(
            &live.creds,
            br#"{"claudeAiOauth":{"accessToken":"FAKE-A"}}"#,
        )
        .unwrap();
        fs::write(&live.state, oauth("a@example.com")).unwrap();
        let x = parked_dir(&profile, "3fa9c2d1");
        fs::create_dir_all(&x).unwrap();
        fs::write(
            x.join(CREDS),
            br#"{"claudeAiOauth":{"accessToken":"FAKE-B"}}"#,
        )
        .unwrap();
        fs::write(x.join(".claude.json"), oauth("b@example.com")).unwrap();
        let io = RealIo {
            profile: profile.clone(),
            home: Some(home),
        };
        let emails = vec![
            (DEFAULT_ID.to_string(), Some("a@example.com".to_string())),
            ("3fa9c2d1".to_string(), Some("b@example.com".to_string())),
        ];
        (t, io, live, profile, emails)
    }

    /// A session still on A wrote A's identity back into `~/.claude.json` after the switch to B. The next switch must
    /// park the live login (B's, byte for byte its parked copy) under B, never over A's parked login.
    #[test]
    fn a_stale_identity_never_parks_one_accounts_login_under_another() {
        let (_t, io, live, profile, emails) = two_accounts();
        assert_eq!(io.make_live("3fa9c2d1", &emails), Ok(Done::Switched));
        let a_parked = fs::read(parked_dir(&profile, DEFAULT_ID).join(CREDS)).unwrap();
        fs::write(&live.state, oauth("a@example.com")).unwrap();
        // Back to the default (A): its parked login must be what goes live, and B's stays B's.
        assert_eq!(io.make_live(DEFAULT_ID, &emails), Ok(Done::Switched));
        assert_eq!(fs::read(&live.creds).unwrap(), a_parked, "A live again");
        assert_eq!(
            fs::read(parked_dir(&profile, DEFAULT_ID).join(CREDS)).unwrap(),
            a_parked,
            "A's parked login never overwritten with B's"
        );
        assert_eq!(
            fs::read(parked_dir(&profile, "3fa9c2d1").join(CREDS)).unwrap(),
            br#"{"claudeAiOauth":{"accessToken":"FAKE-B"}}"#
        );
    }

    /// The live note cannot be written: the switch does not happen and the live login is as it was.
    #[test]
    fn a_switch_whose_note_cannot_be_written_changes_nothing() {
        let (_t, io, live, profile, emails) = two_accounts();
        let before = fs::read(&live.creds).unwrap();
        fs::create_dir_all(
            profile
                .join("accounts")
                .join("claude")
                .join(crate::live_switch::LIVE_FILE)
                .join("x"),
        )
        .unwrap();
        assert_eq!(
            io.make_live("3fa9c2d1", &emails),
            Err(crate::live_switch::Fail::Write)
        );
        assert_eq!(fs::read(&live.creds).unwrap(), before);
        assert_eq!(
            crate::live_switch::email_in(&fs::read_to_string(&live.state).unwrap()).as_deref(),
            Some("a@example.com")
        );
    }

    /// A failed switch puts the live note back: the reads still find each account where its login is.
    #[test]
    fn a_failed_switch_puts_the_note_back() {
        let (_t, io, _live, profile, emails) = two_accounts();
        assert_eq!(io.make_live(DEFAULT_ID, &emails), Ok(Done::AlreadyLive));
        // The incoming account has no identity: the switch fails after the note was written.
        fs::remove_file(parked_dir(&profile, "3fa9c2d1").join(".claude.json")).unwrap();
        assert_eq!(
            io.make_live("3fa9c2d1", &emails),
            Err(crate::live_switch::Fail::NoIdentity)
        );
        assert_eq!(
            crate::live_switch::read_live_id(&profile).as_deref(),
            Some(DEFAULT_ID)
        );
    }

    /// A look that started for an account no longer live (a switch ran meanwhile) touches nothing and asks nobody.
    #[test]
    fn a_look_for_an_account_no_longer_live_touches_nothing() {
        let (_t, io, live, _profile, emails) = two_accounts();
        assert_eq!(io.make_live("3fa9c2d1", &emails), Ok(Done::Switched));
        let before = fs::read(&live.creds).unwrap();
        let mut w = crate::live_switch::Watch::default();
        assert_eq!(
            io.watch_live(&mut w, DEFAULT_ID, &emails),
            crate::live_switch::Watched::Same
        );
        assert_eq!(fs::read(&live.creds).unwrap(), before);
    }
}

#[cfg(test)]
mod keychain_tests {
    //! Rules 1921 and 1923: Claude accounts on the macOS keychain, over a fake keychain (never the real one).
    use super::*;
    use std::fs;

    /// Rule 1921: on macOS an extra account's login is its own keychain item, read by its attributes; the plan comes
    /// from the item's JSON only when asked for. The default account's item never stands in for it.
    #[test]
    fn an_extra_claude_accounts_login_is_its_own_keychain_item() {
        use crate::claude_keychain::{FakeKeychain, SERVICE, service_for};
        let t = tempfile::tempdir().unwrap();
        let acct = account_dir(t.path(), "claude", "3fa9c2d1").unwrap();
        fs::create_dir_all(&acct).unwrap();
        let creds = acct.join(".credentials.json");
        let mine = claude_service(t.path(), "3fa9c2d1", None);
        assert_eq!(mine, service_for(Some(acct.as_os_str())));
        assert_ne!(mine, SERVICE);
        let json = r#"{"claudeAiOauth":{"subscriptionType":"max","rateLimitTier":"default_claude_max_20x"}}"#;
        // Only the default account's item: no login for the extra one.
        let kc = FakeKeychain::with(&[(SERVICE, 1, json)]);
        assert_eq!(claude_login(&creds, &kc, Some(&mine), true), (false, None));
        assert!(kc.secret_reads.lock().unwrap().is_empty(), "nothing read");
        // Its own item: a login, and the plan from its JSON.
        let kc = FakeKeychain::with(&[(SERVICE, 1, "{}"), (mine.as_str(), 2, json)]);
        assert_eq!(
            claude_login(&creds, &kc, Some(&mine), true),
            (true, Some("Max 20x".to_string()))
        );
        // The plan known already: the secret is not read.
        let kc = FakeKeychain::with(&[(mine.as_str(), 2, json)]);
        assert_eq!(claude_login(&creds, &kc, Some(&mine), false), (true, None));
        assert!(kc.secret_reads.lock().unwrap().is_empty());
        // Off macOS (no service) only the file counts, as before.
        assert_eq!(claude_login(&creds, &kc, None, true), (false, None));
        fs::write(&creds, json).unwrap();
        assert_eq!(
            claude_login(&creds, &kc, None, true),
            (true, Some("Max 20x".to_string()))
        );
        // The default account's item follows the person's own CLAUDE_CONFIG_DIR.
        assert_eq!(claude_service(t.path(), DEFAULT_ID, None), SERVICE);
        assert_eq!(
            claude_service(t.path(), DEFAULT_ID, Some(std::ffi::OsStr::new("/x"))),
            service_for(Some(std::ffi::OsStr::new("/x")))
        );
    }

    /// Rule 1936: with the live switch on, an account's login is read from the item it is in now: the live account's
    /// from the live item, the parked default's and every parked extra's from its parked folder's item.
    #[test]
    fn a_claude_login_is_read_from_the_item_it_is_in_now() {
        use crate::claude_keychain::{FakeKeychain, SERVICE, service_for};
        use crate::live_switch::parked_dir;
        let t = tempfile::tempdir().unwrap();
        let p = t.path();
        let x = "3fa9c2d1";
        let parked_default = service_for(Some(parked_dir(p, DEFAULT_ID).as_os_str()));
        let parked_x = service_for(Some(parked_dir(p, x).as_os_str()));
        assert_ne!(parked_default, SERVICE);
        // X live: X reads the live item, the default its parked one.
        assert_eq!(claude_service_now(p, x, Some(x), None), SERVICE);
        assert_eq!(
            claude_service_now(p, DEFAULT_ID, Some(x), None),
            parked_default
        );
        // The default live: X reads its parked item.
        assert_eq!(claude_service_now(p, x, Some(DEFAULT_ID), None), parked_x);
        assert_eq!(
            claude_service_now(p, DEFAULT_ID, Some(DEFAULT_ID), None),
            SERVICE
        );
        // Before any switch: as before.
        assert_eq!(
            claude_service_now(p, x, None, None),
            claude_service(p, x, None)
        );
        assert_eq!(claude_service_now(p, DEFAULT_ID, None, None), SERVICE);
        // The default signed out while parked: the live item (X's) never stands in for it.
        let creds = p.join("none.json");
        let kc = FakeKeychain::with(&[(SERVICE, 1, "{}"), (parked_x.as_str(), 2, "{}")]);
        let svc = claude_service_now(p, DEFAULT_ID, Some(x), None);
        assert_eq!(claude_login(&creds, &kc, Some(&svc), false), (false, None));
        // The live X signed out (/logout): its stale parked item never stands in for it.
        let kc = FakeKeychain::with(&[(parked_x.as_str(), 2, "{}")]);
        let svc = claude_service_now(p, x, Some(x), None);
        assert_eq!(claude_login(&creds, &kc, Some(&svc), false), (false, None));
    }

    /// Issue 478: while another account is live, the default's status is read from its parked folder, not from the home,
    /// which holds the live one's login then.
    #[test]
    fn a_parked_default_accounts_status_reads_its_parked_folder() {
        let t = tempfile::tempdir().unwrap();
        let io = RealIo {
            profile: t.path().join("profile"),
            home: Some(t.path().join("home")),
        };
        let x = "3fa9c2d1";
        let of = |ai: &str, id: &str| {
            let live = crate::live_switch::read_live_id(&io.profile);
            io.status_dir(ai, id, live.as_deref())
        };
        assert_eq!(of("claude", DEFAULT_ID), None, "no switch yet");
        assert_eq!(of("claude", x), account_dir(&io.profile, "claude", x));
        std::fs::create_dir_all(io.profile.join("accounts").join("claude")).unwrap();
        crate::live_switch::write_live_id(&io.profile, x).unwrap();
        assert_eq!(
            of("claude", DEFAULT_ID),
            Some(crate::live_switch::parked_dir(&io.profile, DEFAULT_ID))
        );
        assert_eq!(of("claude", x), io.login_dir("claude", x), "as before");
        assert_eq!(of("codex", DEFAULT_ID), None);
        crate::live_switch::write_live_id(&io.profile, DEFAULT_ID).unwrap();
        assert_eq!(of("claude", DEFAULT_ID), None, "it is the live one");
    }

    /// Rule 1937: on a Mac the live account's status runs with no `CLAUDE_CONFIG_DIR`, so Claude Code reads the live
    /// item; every other account, and Windows, keeps the variable as before.
    #[test]
    fn the_live_accounts_status_on_a_mac_runs_without_a_config_dir() {
        let x = "3fa9c2d1";
        assert!(claude_status_unset(x, Some(x), true));
        assert!(claude_status_unset(DEFAULT_ID, Some(DEFAULT_ID), true));
        assert!(
            !claude_status_unset(x, Some(DEFAULT_ID), true),
            "parked: its folder"
        );
        assert!(!claude_status_unset(x, None, true), "no switch yet");
        assert!(
            !claude_status_unset(x, Some(x), false),
            "Windows: as before"
        );
        // The live X's item is the live one, not its stale parked one.
        let t = tempfile::tempdir().unwrap();
        assert_eq!(
            claude_service_now(t.path(), x, Some(x), None),
            crate::claude_keychain::SERVICE
        );
    }

    /// Rule 1921: the status check counts the same item the read does, the default account's included, so a default
    /// login kept in the keychain alone reads as Login expired (not Signed out) when the status words are not its JSON.
    #[test]
    fn the_default_accounts_keychain_item_counts_as_its_login_file() {
        use crate::claude_keychain::{FakeKeychain, SERVICE};
        let t = tempfile::tempdir().unwrap();
        let service = claude_service(t.path(), DEFAULT_ID, None);
        assert_eq!(service, SERVICE);
        let kc = FakeKeychain::with(&[(SERVICE, 1, "{}")]);
        for out in ["", "Error: keychain locked"] {
            assert_eq!(
                claude_status_with(out, false, &kc, Some(&service)),
                Status::Expired
            );
        }
        assert_eq!(
            claude_status_with(r#"{"loggedIn":false}"#, false, &kc, Some(&service)),
            Status::Expired
        );
        assert!(kc.secret_reads.lock().unwrap().is_empty(), "nothing read");
        // No item: Signed out, as before.
        let empty = FakeKeychain::with(&[]);
        assert_eq!(
            claude_status_with("", false, &empty, Some(&service)),
            Status::SignedOut
        );
        // Off macOS (no service) only the file counts.
        assert_eq!(claude_status_with("", false, &kc, None), Status::SignedOut);
        assert_eq!(claude_status_with("", true, &kc, None), Status::Expired);
    }

    /// Rule 1923: removing an extra Claude account deletes its own keychain item, never the default account's.
    #[test]
    fn removing_a_claude_account_forgets_its_keychain_login_only() {
        use crate::claude_keychain::{FakeKeychain, SERVICE};
        let t = tempfile::tempdir().unwrap();
        let acct = account_dir(t.path(), "claude", "3fa9c2d1").unwrap();
        let mine = claude_service(t.path(), "3fa9c2d1", None);
        let kc = FakeKeychain::with(&[(SERVICE, 1, "{}"), (mine.as_str(), 2, "{}")]);
        assert_eq!(forget_claude_login(&kc, &acct), Ok(1));
        assert_eq!(
            kc.deleted.lock().unwrap().as_slice(),
            std::slice::from_ref(&mine)
        );
        assert!(crate::claude_keychain::present(&kc, SERVICE));
        assert!(!crate::claude_keychain::present(&kc, &mine));
    }

    /// Rule 1923: a keychain login that cannot be deleted is an error, so the account and its folder stay.
    #[test]
    fn a_keychain_login_that_cannot_be_deleted_keeps_the_account() {
        use crate::claude_keychain::FakeKeychain;
        let t = tempfile::tempdir().unwrap();
        let acct = account_dir(t.path(), "claude", "3fa9c2d1").unwrap();
        let mine = claude_service(t.path(), "3fa9c2d1", None);
        let kc = FakeKeychain {
            fail_delete: true,
            ..FakeKeychain::with(&[(mine.as_str(), 2, "{}")])
        };
        assert!(forget_claude_login(&kc, &acct).is_err());
        assert!(crate::claude_keychain::present(&kc, &mine));
    }
}
