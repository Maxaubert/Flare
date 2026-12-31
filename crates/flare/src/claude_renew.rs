//! Renews a saved Claude login that has ended (rule 2216), so the use of an account shows without a session. Claude's
//! own program does it, as it does at the start of any session: it is started with no message, so nothing is asked of a
//! model and no limit is used, and it ends as soon as the login on disk is a new one. Flare itself never sends the
//! login's refresh token and never writes a login. The owner allowed it on 2026-12-31, for the accounts not in use and
//! for the one in use.
//!
//! One at a time, and never while a switch moves the logins ([`hold`]): a login copied or written in the middle of a
//! renewal would be the old one, which works no more.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

/// How long the program gets to renew the login. It takes about a second.
const RENEW_MAX: Duration = Duration::from_secs(20);
/// How long it gets to end by itself after that: ended by force in the middle of a write it could lose the login.
const END_MAX: Duration = Duration::from_secs(10);
/// After a renewal that did not work the same login is left alone this long.
const AGAIN_AFTER: Duration = Duration::from_secs(60 * 60);

static ONE: Mutex<()> = Mutex::new(());
/// When the renewal of a login folder last failed.
static FAILED: Mutex<Option<HashMap<PathBuf, Instant>>> = Mutex::new(None);

/// Whoever moves, writes or deletes a Claude login holds this meanwhile, and takes it before any other lock.
pub fn hold() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// [`hold`], or none when a renewal or a switch runs now.
pub fn try_hold() -> Option<MutexGuard<'static, ()>> {
    match ONE.try_lock() {
        Ok(g) => Some(g),
        Err(std::sync::TryLockError::Poisoned(p)) => Some(p.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// What a login's JSON says of its end. Only the two times are read, and that there is a refresh token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Life {
    /// It works still, or it does not say when it ends.
    Works,
    /// It has ended and can be renewed.
    Ended,
    /// It has ended and cannot be renewed: the person signs in again.
    Over,
}

pub fn life(creds: &str, now_ms: i64) -> Life {
    let Ok(v) = serde_json::from_str::<Value>(creds) else {
        return Life::Works;
    };
    let Some(o) = v.get("claudeAiOauth") else {
        return Life::Works;
    };
    let past = |key: &str| {
        o.get(key)
            .and_then(Value::as_f64)
            .is_some_and(|t| t <= now_ms as f64)
    };
    if !past("expiresAt") {
        return Life::Works;
    }
    let can = (o.get("refreshToken").and_then(Value::as_str)).is_some_and(|t| !t.is_empty());
    if can && !past("refreshTokenExpiresAt") {
        Life::Ended
    } else {
        Life::Over
    }
}

/// The program's arguments: no user settings (so no hooks), no MCP servers and nothing saved as a conversation.
const ARGS: [&str; 10] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--strict-mcp-config",
    "--no-session-persistence",
    "--setting-sources",
    "",
];
/// The one line it gets: a start with no message to a model.
const HELLO: &str = "{\"type\":\"control_request\",\"request_id\":\"flare\",\"request\":{\"subtype\":\"initialize\"}}\n";

/// A variable that could point the program at another login, or make it report to a Flare tab.
fn foreign(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n != "CLAUDE_CODE_GIT_BASH_PATH"
        && ["CLAUDE", "ANTHROPIC", "FLARE"]
            .iter()
            .any(|p| n.starts_with(p))
}

/// The empty folder the program runs in, so it finds no project there.
pub fn work_dir() -> PathBuf {
    std::env::temp_dir().join("flare-renew")
}

/// One login to renew.
pub struct Job<'a> {
    /// Claude's program; none: not on this PC.
    pub program: Option<&'a Path>,
    /// The login's folder.
    pub folder: &'a Path,
    /// The folder as the program's `CLAUDE_CONFIG_DIR`; false: it is the home's own, which the program finds itself.
    pub named: bool,
    /// An empty folder to run in. It is made when it is not there.
    pub work_dir: &'a Path,
    /// Reads the login again.
    pub read: &'a dyn Fn() -> Option<String>,
}

/// Renews the login of `job` when it has ended ([`Life::Ended`]); the caller holds [`hold`]. True when the login works
/// now. After a failure the same folder is not tried again for an hour. BLOCKING (a program run).
pub fn renew(job: &Job, now_ms: &dyn Fn() -> i64) -> bool {
    let state = || (job.read)().map(|t| life(&t, now_ms()));
    // Another start of Claude may have renewed it since the caller looked.
    match state() {
        Some(Life::Ended) => {}
        Some(Life::Works) => return true,
        _ => return false,
    }
    let Some(program) = job.program else {
        return false;
    };
    let mut failed = FAILED.lock().unwrap_or_else(PoisonError::into_inner);
    let failed = failed.get_or_insert_with(HashMap::new);
    if failed
        .get(job.folder)
        .is_some_and(|t| t.elapsed() < AGAIN_AFTER)
    {
        return false;
    }
    let done = run(program, job, &|| state() == Some(Life::Works));
    if done {
        failed.remove(job.folder);
        log::info!("a saved Claude login that had ended was renewed");
    } else {
        failed.insert(job.folder.to_path_buf(), Instant::now());
        log::warn!("a saved Claude login that has ended could not be renewed");
    }
    done
}

fn run(program: &Path, job: &Job, works: &dyn Fn() -> bool) -> bool {
    // sync-ok: the usage or accounts worker, never the UI thread
    if std::fs::create_dir_all(job.work_dir).is_err() {
        return false;
    }
    // sync-ok: the usage or accounts worker, never the UI thread
    let mut cmd = Command::new(program);
    cmd.args(ARGS)
        .current_dir(job.work_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let env: Vec<OsString> = std::env::vars_os().map(|(k, _)| k).collect();
    for k in env.iter().filter(|k| k.to_str().is_some_and(foreign)) {
        cmd.env_remove(k);
    }
    if job.named {
        cmd.env(crate::accounts::CLAUDE_VAR, job.folder);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    #[cfg(target_os = "macos")]
    flare_proc::own_group(&mut cmd, true);
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    #[cfg(windows)]
    let tree = crate::agy_usage::tree::Tree::of(&child);
    // Its words are read to the end and dropped, so it never waits on a full pipe. They can name the account.
    if let Some(mut out) = child.stdout.take() {
        let reader = std::thread::Builder::new()
            .name("flare-renew-out".into())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                while out.read(&mut buf).is_ok_and(|n| n > 0) {}
            });
        if reader.is_err() {
            log::warn!("the words of Claude's program are not read: no thread");
        }
    }
    let mut stdin = child.stdin.take();
    if let Some(i) = &mut stdin {
        let _ = i.write_all(HELLO.as_bytes()).and_then(|()| i.flush());
    }
    let mut ended = false;
    let mut wait = |max: Duration, done: &dyn Fn() -> bool| {
        let until = Instant::now() + max;
        while !ended && Instant::now() < until && !done() {
            ended = !matches!(child.try_wait(), Ok(None));
            // sync-ok: the usage or accounts worker, never the UI thread
            std::thread::sleep(Duration::from_millis(100));
        }
        ended
    };
    wait(RENEW_MAX, works);
    // The end of its input ends it.
    drop(stdin);
    if !wait(END_MAX, &|| false) {
        #[cfg(windows)]
        if let Some(t) = &tree {
            t.kill_all();
        }
        #[cfg(target_os = "macos")]
        flare_proc::signal_group(child.id(), flare_proc::Signal::Kill);
        let _ = child.kill();
        // sync-ok: the usage or accounts worker, never the UI thread
        let _ = child.wait();
    }
    works()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_040_000_000;

    fn login(ends: i64, over: i64) -> String {
        format!(
            r#"{{"claudeAiOauth":{{"accessToken":"a","refreshToken":"r","expiresAt":{ends},"refreshTokenExpiresAt":{over}}}}}"#
        )
    }

    #[test]
    fn a_login_says_when_it_ends() {
        assert_eq!(life(&login(NOW + 1, NOW + 9), NOW), Life::Works);
        assert_eq!(life(&login(NOW, NOW + 9), NOW), Life::Ended);
        assert_eq!(life(&login(NOW - 5, NOW - 1), NOW), Life::Over);
        let bare = r#"{"claudeAiOauth":{"accessToken":"a","expiresAt":5}}"#;
        assert_eq!(life(bare, NOW), Life::Over, "nothing to renew it with");
        for t in ["", "{}", r#"{"claudeAiOauth":{"accessToken":"a"}}"#] {
            assert_eq!(life(t, NOW), Life::Works, "{t}");
        }
    }

    #[test]
    fn no_login_or_tab_of_this_flare_reaches_the_program() {
        for n in [
            "CLAUDE_CONFIG_DIR",
            "Claude_Code_Oauth_Token",
            "ANTHROPIC_API_KEY",
            "FLARE_TAB",
        ] {
            assert!(foreign(n), "{n}");
        }
        for n in ["PATH", "HTTPS_PROXY", "CLAUDE_CODE_GIT_BASH_PATH"] {
            assert!(!foreign(n), "{n}");
        }
    }

    /// A stand-in for Claude's program: it waits for one line, then runs `body`. No real program, no real login.
    fn stand_in(dir: &Path, name: &str, win: &str, unix: &str) -> PathBuf {
        let p = dir.join(format!("{name}{}", if cfg!(windows) { ".cmd" } else { "" }));
        let t = if cfg!(windows) {
            format!("@echo off\r\nset /p line=\r\n{win}\r\n")
        } else {
            format!("#!/bin/sh\nread line\n{unix}\n")
        };
        std::fs::write(&p, t).expect("the script writes");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("it runs");
        }
        p
    }

    /// By hand only: renews the real login in the folder `TRY_RENEW` with the real program.
    #[test]
    #[ignore = "starts the real program on a real login"]
    fn try_a_real_login() {
        let folder = PathBuf::from(std::env::var_os("TRY_RENEW").expect("a folder"));
        let now = || crate::usage_feed::unix_now() * 1000;
        let read = || std::fs::read_to_string(folder.join(".credentials.json")).ok();
        println!("before: {:?}", read().map(|t| life(&t, now())));
        let home = flare_agent::resume::claude_home();
        let program = crate::accounts::program_here("claude", home.as_deref());
        let job = Job {
            program: program.as_deref(),
            folder: &folder,
            named: true,
            work_dir: &work_dir(),
            read: &read,
        };
        let (_one, start) = (hold(), Instant::now());
        let done = renew(&job, &now);
        println!("renewed: {done} in {:?}", start.elapsed());
        println!("after: {:?}", read().map(|t| life(&t, now())));
        assert!(done);
    }

    /// Rule 2216: an ended login is renewed by the program, in the login's own folder; a login that works, one that is
    /// over and a PC without the program start nothing; after a failure the folder is left alone.
    #[test]
    fn only_an_ended_login_starts_the_program() {
        let tmp = tempfile::tempdir().expect("a temp dir");
        let (good, bad) = (tmp.path().join("good"), tmp.path().join("bad"));
        for d in [&good, &bad] {
            std::fs::create_dir(d).expect("a folder");
        }
        std::fs::write(tmp.path().join("new"), login(NOW + 9, NOW + 9)).expect("it writes");
        let renews = stand_in(
            tmp.path(),
            "renews",
            "echo x>>\"%CLAUDE_CONFIG_DIR%\\ran\"\r\ncopy /y \"%CLAUDE_CONFIG_DIR%\\..\\new\" \"%CLAUDE_CONFIG_DIR%\\login\" >nul",
            "echo x >> \"$CLAUDE_CONFIG_DIR/ran\"\ncp \"$CLAUDE_CONFIG_DIR/../new\" \"$CLAUDE_CONFIG_DIR/login\"",
        );
        let fails = stand_in(
            tmp.path(),
            "fails",
            "echo x>>\"%CLAUDE_CONFIG_DIR%\\ran\"",
            "echo x >> \"$CLAUDE_CONFIG_DIR/ran\"",
        );
        let work = tmp.path().join("work");
        let go = |dir: &Path, program: Option<&Path>, text: &str| {
            std::fs::write(dir.join("login"), text).expect("it writes");
            let read = || std::fs::read_to_string(dir.join("login")).ok();
            let job = Job {
                program,
                folder: dir,
                named: true,
                work_dir: &work,
                read: &read,
            };
            renew(&job, &|| NOW)
        };
        let ran =
            |dir: &Path| std::fs::read_to_string(dir.join("ran")).map_or(0, |t| t.lines().count());
        assert!(go(&good, Some(&renews), &login(NOW + 1, NOW + 9)));
        assert!(!go(&good, Some(&renews), &login(NOW, NOW)));
        assert!(!go(&good, None, &login(NOW, NOW + 9)));
        assert_eq!(ran(&good), 0, "nothing to renew, nothing started");
        assert!(go(&good, Some(&renews), &login(NOW, NOW + 9)));
        assert_eq!(ran(&good), 1);
        assert!(!go(&bad, Some(&fails), &login(NOW, NOW + 9)));
        assert!(!go(&bad, Some(&renews), &login(NOW, NOW + 9)));
        assert_eq!(ran(&bad), 1, "not tried again right after a failure");
    }
}
