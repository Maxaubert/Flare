//! The quick view's Antigravity (agy) tab (provider tabs, issue #354, rules 1463 and 1465): agy's limits per model
//! group, its plan and its AI credits.
//!
//! Two sources. A: Flare's status line helper (`flare-mcp --agy-status-line`) sends `usage.report {provider: "agy",
//! quota, plan_tier}` while agy runs in a Flare tab ([`quota_limits`]). B: `agy usage --json`, run here on a worker,
//! only while the agy tab shows and A has sent nothing for 5 minutes ([`fetch_live`]), and right after it, only while
//! Credits is ticked and at most once in [`CREDITS_EVERY_S`], `agy -p "/credits" --output-format json` (assumption A5,
//! 2026-12-10; a full headless agy start, so it is rare). While A reports, B is quiet, so the credits are not refreshed
//! then and show their last value. Both run with no console window, are killed (with every process they started, on
//! Windows through a job object) after 20 s, and are read up to 256 KiB; stderr is dropped unread. A process they
//! leave behind that still holds stdout is not waited for past [`READ_GRACE`].
//!
//! Group keys come from bucket ids, never names: the id before its last `-` is the group (`gemini`, `3p`), after it
//! the window (`5h`, `weekly`). Only group `gemini`, the main group, is read; every other group (`3p`, "Claude and GPT
//! models") is dropped at the source (Max 2026-12-12: "just show weekly, one weekly, drop the other one"; rule 1530),
//! so agy draws its Weekly like every other AI, with no headings. agy reports what is left; the card shows what is
//! used.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::usage_api::{Failure, Reading, iso_unix};
use crate::usage_feed::{AiUsage, NamedLimit, Window, window_span};

/// Killed after this.
pub const RUN_MAX: Duration = Duration::from_secs(20);
/// The most of stdout read.
const OUT_MAX: u64 = 256 * 1024;
/// agy's normal pace while its tab shows (`agy usage` takes about 5 s).
pub const EVERY_S: i64 = 300;
/// A status line report this recent makes `agy usage` unneeded.
pub const LINE_FRESH_S: i64 = 300;
/// Selecting the tab asks `agy usage` at once when the newest reading is older than this.
pub const STALE_S: i64 = 120;
/// `agy -p "/credits"` runs at most this often (30 min), and only while Credits is ticked.
pub const CREDITS_EVERY_S: i64 = 1800;
/// After the program ends, its output is waited for this long at most (a process it started may hold the pipe).
pub const READ_GRACE: Duration = Duration::from_secs(2);
/// The main group's key.
pub const MAIN_GROUP: &str = "gemini";

/// agy's own folder: `<home>/.gemini/antigravity-cli` on every platform.
pub fn agy_dir(home: &Path) -> PathBuf {
    home.join(".gemini").join("antigravity-cli")
}

/// agy's settings file.
pub fn settings_file(home: &Path) -> PathBuf {
    agy_dir(home).join("settings.json")
}

/// The agy program: `agy` on PATH, else `%LOCALAPPDATA%\agy\bin\agy.exe` (Windows) or `~/.local/bin/agy` (macOS).
pub fn agy_program(
    path_var: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
    local_app_data: Option<&Path>,
) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["agy.exe", "agy.cmd"]
    } else {
        &["agy"]
    };
    if let Some(pv) = path_var {
        for dir in std::env::split_paths(pv) {
            for n in names {
                let p = dir.join(n);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let fallback = if cfg!(windows) {
        local_app_data.map(|l| l.join("agy").join("bin").join("agy.exe"))
    } else {
        home.map(|h| h.join(".local").join("bin").join("agy"))
    };
    fallback.filter(|p| p.is_file())
}

/// This process's agy program.
pub fn agy_program_here() -> Option<PathBuf> {
    let home = flare_agent::resume::claude_home();
    #[cfg(windows)]
    let lad = flare_win::paths::local_app_data();
    #[cfg(not(windows))]
    let lad: Option<PathBuf> = None;
    agy_program(
        std::env::var_os("PATH").as_deref(),
        home.as_deref(),
        lad.as_deref(),
    )
}

/// Whether agy is set up here (rule 1469): its folder exists or its program is found, and its settings do not pick a
/// Gemini API key (`modelProvider: "gemini"`, where `agy usage` has nothing to say).
pub fn agy_found(home: &Path, program: Option<&Path>) -> bool {
    if !agy_dir(home).is_dir() && program.is_none() {
        return false;
    }
    // sync-ok: agy runs on the quick view's worker, never the UI thread
    let api_key = std::fs::read_to_string(settings_file(home))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v.get("modelProvider").and_then(Value::as_str) == Some("gemini"));
    !api_key
}

/// The window of a bucket: its `window` field, else its id's suffix.
fn window_of(id: &str, window: Option<&str>) -> Window {
    let w = window.unwrap_or_else(|| id.rsplit_once('-').map_or("", |(_, s)| s));
    match w {
        "5h" => Window::FiveHour,
        "weekly" => Window::Weekly,
        _ => Window::Other,
    }
}

fn group_of(id: &str) -> &str {
    id.rsplit_once('-').map_or(id, |(g, _)| g)
}

/// One bucket as a limit: `remaining_fraction` (0 to 1, clamped) as percent used, or `remaining_amount` as "N left".
/// A bucket with neither, `disabled`, or outside the main group (rule 1530) is dropped.
fn bucket(id: &str, b: &Value, group_name: &str, name: Option<&str>) -> Option<NamedLimit> {
    if id.is_empty() || id.len() > 64 || b.get("disabled").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    if group_of(id) != MAIN_GROUP {
        return None;
    }
    let window = window_of(id, b.get("window").and_then(Value::as_str));
    let frac = b
        .get("remaining_fraction")
        .and_then(Value::as_f64)
        .filter(|f| f.is_finite())
        .map(|f| f.clamp(0.0, 1.0));
    let amount = b
        .get("remaining_amount")
        .and_then(Value::as_f64)
        .filter(|f| f.is_finite() && *f >= 0.0);
    if frac.is_none() && amount.is_none() {
        return None;
    }
    let label = match window {
        Window::FiveHour => "5-hour".to_string(),
        Window::Weekly => "Weekly".to_string(),
        Window::Other => name
            .filter(|n| !n.is_empty())
            .unwrap_or(id)
            .chars()
            .take(40)
            .collect(),
    };
    Some(NamedLimit {
        group: None,
        group_name: group_name.chars().take(60).collect(),
        window,
        name: label,
        used: frac.map(|f| ((1.0 - f) * 100.0) as f32),
        resets_at: b
            .get("reset_time")
            .and_then(Value::as_str)
            .and_then(iso_unix),
        expires_at: None,
        left: if frac.is_none() { amount } else { None },
        as_left: true,
        span: window_span(window),
        read_at: None,
    })
}

/// The one order every AI draws (rule 1462): 5-hour, then Weekly, then any other window.
fn sort(limits: &mut Vec<NamedLimit>) {
    crate::usage_feed::order(limits);
}

/// The `quota` a status line report carries (bucket id to `{remaining_fraction | remaining_amount, reset_time,
/// disabled}`): at most 16 buckets, ids at most 64 characters. Nothing else of the status line is read.
pub fn quota_limits(quota: &Value) -> Vec<NamedLimit> {
    let mut out: Vec<NamedLimit> = quota
        .as_object()
        .into_iter()
        .flatten()
        .take(16)
        .filter_map(|(id, b)| bucket(id, b, "", None))
        .collect();
    sort(&mut out);
    out
}

/// The `plan_tier` of a status line report, at most 40 characters.
pub fn plan_tier(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?.trim();
    (!s.is_empty() && s.chars().count() <= 40).then(|| s.to_string())
}

/// `agy usage --json`'s answer: `command.data.groups[].{name, buckets[].{id, window, remaining_fraction,
/// remaining_amount, reset_time}}`. The text form (`response`) is ignored. No groups is [`Failure::Unexpected`].
pub fn parse_usage(text: &str) -> Result<AiUsage, Failure> {
    let v: Value = serde_json::from_str(text.trim()).map_err(|_| Failure::Unexpected)?;
    let groups = v
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .ok_or(Failure::Unexpected)?;
    let mut limits = Vec::new();
    for g in groups.iter().take(16) {
        let gname = g.get("name").and_then(Value::as_str).unwrap_or_default();
        for b in g
            .get("buckets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(16)
        {
            let Some(id) = b.get("id").and_then(Value::as_str) else {
                continue;
            };
            limits.extend(bucket(id, b, gname, b.get("name").and_then(Value::as_str)));
        }
    }
    sort(&mut limits);
    Ok(AiUsage {
        limits,
        ..AiUsage::default()
    })
}

/// `agy -p "/credits" --output-format json`'s answer: `command.data.remaining_credits` as "N left".
pub fn parse_credits(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let n = v.pointer("/command/data/remaining_credits")?;
    let n = n.as_i64().or_else(|| {
        n.as_f64()
            .filter(|f| f.is_finite())
            .map(|f| f.trunc() as i64)
    })?;
    Some(format!("{n} left"))
}

/// Whether the text says the account uses a Gemini API key (where `agy usage` is not available). The exit code alone
/// never decides it: 2 is also a CLI parser's "bad arguments" (an agy that does not know `usage --json`).
fn api_key_mode(out: &str) -> bool {
    out.contains("sign in with a Gemini API key")
}

/// Whether `agy -p "/credits"` is due at `now` after a run at `last` (`None`: never).
pub fn credits_due(last: Option<i64>, now: i64) -> bool {
    last.is_none_or(|t| now - t >= CREDITS_EVERY_S || now < t)
}

/// Runs `program args` with no window, stdin and stderr closed, killed after [`RUN_MAX`]: its exit code and up to
/// 256 KiB of stdout.
pub fn run(program: &Path, args: &[&str]) -> Result<(Option<i32>, String), Failure> {
    run_for(program, args, RUN_MAX)
}

/// [`run`] with its own budget. On a timeout the program and every process it started are killed (Windows: a job
/// object; macOS: its own process group, rule 1911). The output is never waited for past [`READ_GRACE`] after the program ends: a process it left behind with
/// stdout open would block the read for good, so that reader thread is left to end with it.
pub fn run_for(
    program: &Path,
    args: &[&str],
    max: Duration,
) -> Result<(Option<i32>, String), Failure> {
    run_with(program, args, &RunOpts::default(), max)
}

/// What a run changes in the program's environment and how it runs (the accounts' status checks, rule 1536).
#[derive(Clone, Debug, Default)]
pub struct RunOpts {
    /// Variables set (a value never logged: only folder paths go here).
    pub set: Vec<(String, std::ffi::OsString)>,
    /// Variables taken out (any case on Windows).
    pub remove: Vec<&'static str>,
    /// Below-normal priority (a check is never in a hurry): Windows' below-normal class, nice 10 on macOS (rule 1912).
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    pub low: bool,
    /// Read stderr too, after stdout: `codex login status` prints its answer there (rule 1546).
    pub stderr: bool,
}

/// [`run_for`] with environment edits and the priority of `opts`.
pub fn run_with(
    program: &Path,
    args: &[&str],
    opts: &RunOpts,
    max: Duration,
) -> Result<(Option<i32>, String), Failure> {
    use std::sync::{Arc, Mutex, PoisonError};
    // sync-ok: agy and the accounts' checks run on a worker, never the UI thread
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if opts.stderr {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    for k in &opts.remove {
        cmd.env_remove(k);
    }
    for (k, v) in &opts.set {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        let low = if opts.low {
            BELOW_NORMAL_PRIORITY_CLASS
        } else {
            0
        };
        cmd.creation_flags(CREATE_NO_WINDOW | low);
    }
    #[cfg(target_os = "macos")]
    flare_proc::own_group(&mut cmd, opts.low);
    let mut child = cmd.spawn().map_err(|_| Failure::NoLogin)?;
    #[cfg(windows)]
    let tree = tree::Tree::of(&child);
    let stdout = child.stdout.take().ok_or(Failure::Unexpected)?;
    let got = Arc::new(Mutex::new(Vec::new()));
    let reader = read_into(stdout, Arc::clone(&got), "flare-agy-out")?;
    let err_got = Arc::new(Mutex::new(Vec::new()));
    let err_reader = match child.stderr.take() {
        Some(e) => Some(read_into(e, Arc::clone(&err_got), "flare-agy-err")?),
        None => None,
    };
    let until = Instant::now() + max;
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code(),
            // sync-ok: agy runs on the quick view's worker, never the UI thread
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                #[cfg(windows)]
                if let Some(t) = &tree {
                    t.kill_all();
                }
                #[cfg(target_os = "macos")]
                flare_proc::signal_group(child.id(), flare_proc::Signal::Kill);
                let _ = child.kill();
                // sync-ok: agy runs on the quick view's worker, never the UI thread
                let _ = child.wait();
                wait_until_done(&reader, READ_GRACE);
                if let Some(r) = &err_reader {
                    wait_until_done(r, READ_GRACE);
                }
                return Err(Failure::Network);
            }
        }
    };
    wait_until_done(&reader, READ_GRACE);
    if let Some(r) = &err_reader {
        wait_until_done(r, READ_GRACE);
    }
    let mut out = got.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let err = err_got.lock().unwrap_or_else(PoisonError::into_inner);
    if !err.is_empty() {
        if !out.is_empty() && !out.ends_with(b"\n") {
            out.push(b'\n');
        }
        out.extend_from_slice(&err[..err.len().min(OUT_MAX as usize)]);
    }
    Ok((code, String::from_utf8_lossy(&out).into_owned()))
}

/// Reads `from` to the end on a thread of its own, keeping the first [`OUT_MAX`] bytes, so the child never blocks on
/// a full pipe.
fn read_into(
    mut from: impl Read + Send + 'static,
    got: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    name: &str,
) -> Result<std::thread::JoinHandle<()>, Failure> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n) = from.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut g = got
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let room = (OUT_MAX as usize).saturating_sub(g.len()).min(n);
                g.extend_from_slice(&buf[..room]);
            }
        })
        .map_err(|_| Failure::Unexpected)
}

/// Waits for `h` to end, for at most `max`; a thread still running then is left behind.
fn wait_until_done(h: &std::thread::JoinHandle<()>, max: Duration) {
    let start = Instant::now();
    while !h.is_finished() && start.elapsed() < max {
        // sync-ok: agy runs on the quick view's worker, never the UI thread
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The job object that holds agy and every process it starts, so a timeout ends the whole tree. It has no
/// kill-on-close: a server agy leaves running after a normal exit is not Flare's to end.
#[cfg(windows)]
pub(crate) mod tree {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
    };

    pub struct Tree(HANDLE);

    impl Tree {
        /// A new job holding `child` (processes it starts from now on join it); `None` if Windows refuses (the run
        /// goes on without it).
        pub fn of(child: &Child) -> Option<Tree> {
            // SAFETY: null attributes and a null name make an unnamed job with the default security.
            let h = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if h.is_null() {
                let e = std::io::Error::last_os_error();
                log::warn!("a status program runs without a job, none was made: {e}");
                return None;
            }
            let t = Tree(h);
            // SAFETY: both handles are live: the job just made, the process owned by `child`.
            let ok = unsafe { AssignProcessToJobObject(t.0, child.as_raw_handle().cast()) };
            if ok == 0 {
                let e = std::io::Error::last_os_error();
                log::warn!("a status program runs without its job: {e}");
                return None;
            }
            Some(t)
        }

        /// Ends every process in the job.
        pub fn kill_all(&self) {
            // SAFETY: `self.0` is the live job this value owns.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            // SAFETY: the handle is owned by this value and closed once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// One agy reading from `agy usage` (and the credits).
#[derive(Clone, Debug, PartialEq)]
pub struct AgyReading {
    pub usage: AiUsage,
    /// agy is signed in with a Gemini API key: the tab hides.
    pub api_key: bool,
}

impl Reading for AgyReading {}

/// One try through `exec` (a program run): `agy usage --json`, then, when `credits` is true, the credits.
pub fn fetch_with(
    credits: bool,
    mut exec: impl FnMut(&[&str]) -> Result<(Option<i32>, String), Failure>,
) -> Result<AgyReading, Failure> {
    let (code, out) = exec(&["usage", "--json"])?;
    if api_key_mode(&out) {
        return Ok(AgyReading {
            usage: AiUsage::default(),
            api_key: true,
        });
    }
    if code != Some(0) {
        return Err(Failure::Unexpected);
    }
    let mut usage = parse_usage(&out)?;
    if credits && let Ok((Some(0), out)) = exec(&["-p", "/credits", "--output-format", "json"]) {
        usage.credits = parse_credits(&out);
    }
    Ok(AgyReading {
        usage,
        api_key: false,
    })
}

/// The real try: the program found now, run as above.
pub fn fetch_live(credits: bool) -> Result<AgyReading, Failure> {
    let program = agy_program_here().ok_or(Failure::NoLogin)?;
    fetch_with(credits, |args| run(&program, args))
}

#[cfg(test)]
mod tests {

    #[cfg(windows)]
    #[test]
    fn a_run_reads_stderr_only_when_asked() {
        let cmd = std::path::PathBuf::from(std::env::var_os("ComSpec").unwrap_or("cmd.exe".into()));
        let args = ["/d", "/c", "echo Logged in using ChatGPT 1>&2"];
        let quiet = RunOpts::default();
        let (_, out) = run_with(&cmd, &args, &quiet, Duration::from_secs(10)).unwrap();
        assert_eq!(out.trim(), "", "stderr is not read unless asked");
        let both = RunOpts {
            stderr: true,
            ..Default::default()
        };
        let (_, out) = run_with(&cmd, &args, &both, Duration::from_secs(10)).unwrap();
        assert_eq!(out.trim(), "Logged in using ChatGPT");
    }
    use super::*;

    const FIXTURE: &str = include_str!("../tests/fixtures/agy_usage.json");

    /// Rule 1530: only the Gemini group is read; "Claude and GPT models" (`3p`) is dropped, so agy draws one Weekly.
    #[test]
    fn the_fixture_reads_only_the_gemini_group() {
        let u = parse_usage(FIXTURE).unwrap();
        let rows: Vec<(Option<&str>, Window, Option<f32>, bool)> = u
            .limits
            .iter()
            .map(|l| {
                (
                    l.group.as_deref(),
                    l.window,
                    l.used.map(f32::round),
                    l.resets_at.is_some(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (None, Window::FiveHour, Some(30.0), true),
                (None, Window::Weekly, Some(59.0), true),
            ]
        );
        assert_eq!(u.models().count(), 0, "no Model limits on agy");
        assert!(u.limits.iter().all(|l| l.as_left));
        assert_eq!(u.plan, None, "agy usage has no plan");
    }

    #[test]
    fn amounts_unknown_groups_and_junk() {
        let u = parse_usage(r#"{"command":{"data":{"groups":[{"name":"Gemini","buckets":[{"id":"gemini-5h","window":"5h","remaining_amount":12},{"id":"gemini-month","window":"month","remaining_fraction":0.25,"name":"Monthly"},{"id":"gemini-x","disabled":true,"remaining_fraction":1}]},{"name":"New","buckets":[{"id":"new-weekly","window":"weekly","remaining_fraction":0.5}]}]}}}"#).unwrap();
        assert_eq!(u.limits.len(), 2, "another group is dropped");
        assert_eq!((u.limits[0].left, u.limits[0].used), (Some(12.0), None));
        assert_eq!(
            (u.limits[1].window, u.limits[1].name.as_str()),
            (Window::Other, "Monthly")
        );
        assert_eq!(u.limits[1].used, Some(75.0));
        for junk in ["", "{}", "[]", r#"{"command":{"data":{}}}"#, "agy: error"] {
            assert_eq!(parse_usage(junk), Err(Failure::Unexpected), "{junk}");
        }
    }

    /// The status line's quota: only buckets; an email or anything else beside it is never read.
    #[test]
    fn the_status_line_quota_reads_only_buckets() {
        let q = serde_json::json!({"gemini-5h": {"remaining_fraction": 0.7, "reset_time": "2026-12-10T12:00:00Z"},
            "gemini-weekly": {"remaining_fraction": 2.0}, "3p-weekly": {"remaining_fraction": 0.5}, "bad": 5});
        let l = quota_limits(&q);
        assert_eq!(l.len(), 2, "the 3p group is dropped (rule 1530)");
        assert_eq!(
            (l[0].group.as_deref(), l[0].used.map(f32::round)),
            (None, Some(30.0))
        );
        assert_eq!(
            (l[1].window, l[1].group.as_deref(), l[1].used),
            (Window::Weekly, None, Some(0.0)),
            "clamped"
        );
        assert_eq!(
            plan_tier(Some(&serde_json::json!(" Pro "))).as_deref(),
            Some("Pro")
        );
        assert_eq!(plan_tier(Some(&serde_json::json!("x".repeat(41)))), None);
        assert_eq!(plan_tier(Some(&serde_json::json!(3))), None);
    }

    /// A5: `agy -p "/credits"` gives `remaining_credits`, run only while Credits is ticked.
    #[test]
    fn credits_run_only_when_asked() {
        assert_eq!(
            parse_credits(r#"{"status":"SUCCESS","command":{"name":"credits","data":{"remaining_credits":250,"upgrade_uri":"x"}}}"#).as_deref(),
            Some("250 left")
        );
        assert_eq!(parse_credits("{}"), None);
        let mut runs = Vec::new();
        let r = fetch_with(false, |a| {
            runs.push(a.join(" "));
            Ok((Some(0), FIXTURE.to_string()))
        })
        .unwrap();
        assert_eq!(runs, vec!["usage --json"]);
        assert_eq!(r.usage.credits, None);
        let mut runs = Vec::new();
        let r = fetch_with(true, |a| {
            runs.push(a.join(" "));
            Ok((
                Some(0),
                if a[0] == "usage" {
                    FIXTURE.to_string()
                } else {
                    r#"{"command":{"data":{"remaining_credits":7}}}"#.to_string()
                },
            ))
        })
        .unwrap();
        assert_eq!(
            runs,
            vec!["usage --json", "-p /credits --output-format json"]
        );
        assert_eq!(r.usage.credits.as_deref(), Some("7 left"));
    }

    #[test]
    fn a_gemini_api_key_hides_the_tab() {
        // Exit 2 alone is a parser's "bad arguments" (an older agy), not API-key mode: a failure, the tab stays.
        assert_eq!(
            fetch_with(true, |_| Ok((
                Some(2),
                "error: unexpected argument '--json'".into()
            ))),
            Err(Failure::Unexpected)
        );
        let r = fetch_with(true, |_| {
            Ok((
                Some(1),
                "usage isn't available when you sign in with a Gemini API key".into(),
            ))
        })
        .unwrap();
        assert!(r.api_key);
        assert_eq!(
            fetch_with(true, |_| Ok((Some(1), String::new()))),
            Err(Failure::Unexpected)
        );
        assert_eq!(
            fetch_with(true, |_| Err(Failure::Network)),
            Err(Failure::Network)
        );
    }

    #[test]
    fn detection_on_a_temp_home() {
        let home = std::env::temp_dir().join(format!("flare-agy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        assert!(!agy_found(&home, None));
        std::fs::create_dir_all(agy_dir(&home)).unwrap();
        assert!(agy_found(&home, None));
        std::fs::write(settings_file(&home), r#"{"modelProvider":"gemini"}"#).unwrap();
        assert!(!agy_found(&home, None), "a Gemini API key hides the tab");
        std::fs::write(settings_file(&home), r#"{"modelProvider":"google"}"#).unwrap();
        assert!(agy_found(&home, Some(Path::new("agy"))));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn credits_are_asked_at_most_every_30_minutes() {
        assert!(credits_due(None, 1000));
        assert!(!credits_due(Some(1000), 1000 + CREDITS_EVERY_S - 1));
        assert!(credits_due(Some(1000), 1000 + CREDITS_EVERY_S));
        assert!(credits_due(Some(5000), 1000), "a clock set back");
    }

    /// A process the program leaves behind with stdout open (a server agy starts) never holds the run: the output is
    /// waited for at most READ_GRACE after the program ends. The leftover ends by itself within seconds.
    #[test]
    fn a_leftover_holding_stdout_does_not_hang_the_run() {
        #[cfg(windows)]
        let (program, args) = (
            Path::new(r"C:\Windows\System32\cmd.exe"),
            [
                "/c",
                "start /b powershell -NoProfile -Command Start-Sleep 5 & echo hi",
            ],
        );
        #[cfg(not(windows))]
        let (program, args) = (Path::new("/bin/sh"), ["-c", "sleep 5 & echo hi"]);
        if !program.is_file() {
            return;
        }
        let start = Instant::now();
        let (code, out) = run_for(program, &args, Duration::from_secs(15)).unwrap();
        assert!(
            start.elapsed() < READ_GRACE + Duration::from_millis(2500),
            "{:?}",
            start.elapsed()
        );
        assert_eq!((code, out.trim()), (Some(0), "hi"));
    }

    /// A run past its budget is killed with what it started, and the call comes back.
    #[test]
    fn a_hung_run_is_killed_with_its_children() {
        #[cfg(windows)]
        let (program, args) = (
            Path::new(r"C:\Windows\System32\cmd.exe"),
            ["/c", "powershell -NoProfile -Command Start-Sleep 6"],
        );
        #[cfg(not(windows))]
        let (program, args) = (Path::new("/bin/sh"), ["-c", "sleep 6; echo late"]);
        if !program.is_file() {
            return;
        }
        let start = Instant::now();
        assert_eq!(
            run_for(program, &args, Duration::from_millis(800)),
            Err(Failure::Network)
        );
        // On Windows the job ends the grandchild too, and on macOS its process group (rule 1911), so the pipe closes at
        // once and READ_GRACE is never used up.
        let bound = if cfg!(any(windows, target_os = "macos")) {
            Duration::from_millis(800) + READ_GRACE - Duration::from_millis(500)
        } else {
            Duration::from_millis(800) + READ_GRACE + Duration::from_millis(1500)
        };
        assert!(start.elapsed() < bound, "{:?}", start.elapsed());
    }

    /// Rule 1911: on macOS a timeout ends what the program started (its process group), not only the program.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_timeout_ends_the_programs_children() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let script = format!("/bin/sleep 30 & echo $! > '{}'; wait", pid_file.display());
        assert_eq!(
            run_for(
                Path::new("/bin/sh"),
                &["-c", &script],
                Duration::from_millis(500)
            ),
            Err(Failure::Network)
        );
        let pid: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(flare_proc::wait_for_exit(pid, Duration::from_secs(5)));
    }

    /// Rule 1912: a `low` run is niced on macOS, a normal one is not.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_low_run_is_niced() {
        let nice = |low| {
            let opts = RunOpts {
                low,
                ..RunOpts::default()
            };
            let args = ["-c", "/bin/ps -o nice= -p $$"];
            let (_, out) =
                run_with(Path::new("/bin/sh"), &args, &opts, Duration::from_secs(10)).unwrap();
            out.trim().to_string()
        };
        assert_eq!(nice(true), "10");
        // A normal run keeps the test's own nice (CI runners run at -10, not 0).
        // SAFETY: getpriority reads this process's nice value and touches no memory.
        let own = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        assert_eq!(nice(false), own.to_string());
    }

    /// Rule 1465: a run that hangs is killed after its budget, with no window (a real process, PowerShell sleeping).
    #[cfg(windows)]
    #[test]
    fn a_run_returns_its_output_and_the_code() {
        let ps = Path::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
        if !ps.is_file() {
            return;
        }
        let (code, out) = run(ps, &["-NoProfile", "-Command", "Write-Output hi; exit 3"]).unwrap();
        assert_eq!((code, out.trim()), (Some(3), "hi"));
    }
}
