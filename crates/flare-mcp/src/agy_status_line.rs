//! `flare-mcp --agy-status-line <state>`: agy's status line, with Flare's helper in front (provider tabs, issue #354,
//! rule 1467). Flare writes it into agy's `statusLine.command` (`flare_agent::agy_hook`); agy runs it with the session
//! JSON on stdin.
//!
//! It does two things at once, and nothing else:
//! - It runs the user's own original command (kept in Flare's state file, `<state>`) through `cmd /c` or `sh -c`,
//!   with the same stdin bytes, and copies its stdout unchanged. The original gets at most [`ORIGINAL_BUDGET`]; one
//!   that runs longer is stopped and what it printed so far is shown.
//! - Inside a Flare tab (`FLARE_TAB_TOKEN` set) it sends `usage.report {provider: "agy", quota, plan_tier}` to that
//!   tab, within 250 ms, and not again within 2 s for the same numbers. Only `quota` and `plan_tier` leave this
//!   process: never `email`, `cwd`, a transcript path or anything else.
//!
//! It never prints anything of its own. With the original in hand it always exits 0, so a failing user script no
//! longer counts toward agy's 30-failure cutoff (the one behaviour change, listed in the spec on purpose). With no
//! original in the state file (the file is gone or was reset), it exits 1 before it reads stdin, so the line's own
//! `|| (<original>)` runs the user's command with stdin intact.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use flare_ctl::Method;
use serde_json::{Map, Value, json};

use crate::{Channel, FlareChannel, TAB_TOKEN_VAR, hook, status_line};

/// The argument that runs this helper.
pub const AGY_STATUS_LINE_FLAG: &str = "--agy-status-line";
/// The most the user's original command is given (agy kills a status line run after 5 s).
pub const ORIGINAL_BUDGET: Duration = Duration::from_millis(4400);

/// The `usage.report` params in agy's status line JSON: `quota` (at most 16 buckets with only their numbers) and
/// `plan_tier`. `None` when neither is there.
pub fn report_params(input: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(input).ok()?;
    let mut out = Map::new();
    if let Some(q) = v.get("quota").and_then(Value::as_object) {
        let mut buckets = Map::new();
        for (id, b) in q.iter().take(16) {
            if id.is_empty() || id.len() > 64 || !b.is_object() {
                continue;
            }
            let mut keep = Map::new();
            for k in [
                "remaining_fraction",
                "remaining_amount",
                "reset_time",
                "disabled",
            ] {
                if let Some(x) = b
                    .get(k)
                    .filter(|x| x.is_number() || x.is_string() || x.is_boolean())
                {
                    keep.insert(k.into(), x.clone());
                }
            }
            buckets.insert(id.clone(), Value::Object(keep));
        }
        if !buckets.is_empty() {
            out.insert("quota".into(), Value::Object(buckets));
        }
    }
    if let Some(p) = v
        .get("plan_tier")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty() && p.chars().count() <= 40)
    {
        out.insert("plan_tier".into(), json!(p));
    }
    if out.is_empty() {
        return None;
    }
    out.insert("provider".into(), json!("agy"));
    Some(Value::Object(out))
}

/// The user's original command in Flare's state file (`{"original": {"command": ...}}`).
pub fn original_command(state: &Path) -> Option<String> {
    let t = std::fs::read_to_string(state).ok()?;
    let v: Value = serde_json::from_str(&t).ok()?;
    v.pointer("/original/command")?
        .as_str()
        .map(str::to_string)
        .filter(|c| !c.trim().is_empty())
}

/// Runs `cmd` through the platform's shell with `input` on stdin, for at most `budget`: what it printed on stdout by
/// then. Its stderr goes where agy's goes (agy ignores it).
pub fn run_original(cmd: &str, input: &[u8], budget: Duration) -> Vec<u8> {
    let until = Instant::now() + budget;
    #[cfg(windows)]
    let child = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new("cmd")
            .raw_arg(format!("/c {cmd}"))
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
    };
    #[cfg(not(windows))]
    let child = Command::new("sh")
        .args(["-c", cmd])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return Vec::new();
    };
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.to_vec();
        let _ = std::thread::Builder::new()
            .name("flare-agy-in".into())
            .spawn(move || {
                let _ = stdin.write_all(&input);
            });
    }
    let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let reader = child.stdout.take().map(|mut out| {
        let got = std::sync::Arc::clone(&got);
        std::thread::Builder::new()
            .name("flare-agy-out".into())
            .spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = out.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut g = got
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if g.len() < 256 * 1024 {
                        g.extend_from_slice(&buf[..n]);
                    }
                }
            })
    });
    // Looks soon first (a quick original ends in a few ms), then every 10 ms: agy waits on this exit to draw.
    let mut nap = Duration::from_millis(1);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < until => {
                std::thread::sleep(nap);
                nap = (nap * 2).min(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    // The reader ends when the pipe closes; past the budget it is left behind (a grandchild may hold the pipe).
    if let Some(Ok(h)) = reader {
        let left = until
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(50));
        let start = Instant::now();
        let mut nap = Duration::from_micros(250);
        while !h.is_finished() && start.elapsed() < left {
            std::thread::sleep(nap);
            nap = (nap * 2).min(Duration::from_millis(5));
        }
    }
    got.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// The report to Flare (inside a tab only), with the same 2 s note as `--status-line`. True when Flare took it.
pub fn send(input: &str, tab_token: &str, channel: &mut dyn Channel, dir: &Path, now: i64) -> bool {
    let Some(params) = report_params(input) else {
        return false;
    };
    let path = dir.join(format!(
        "agy-usage-{}.json",
        hook::state_key(tab_token, None)
    ));
    let recent = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|last| {
            last.get("params") == Some(&params)
                && now.saturating_sub(last.get("at").and_then(Value::as_i64).unwrap_or(i64::MIN))
                    < status_line::SAME_SKIP_S
        });
    if recent || channel.call(Method::UsageReport, params.clone()).is_err() {
        return false;
    }
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(&path, json!({"params": params, "at": now}).to_string());
    true
}

/// The helper as `main` runs it: the original's stdout on stdout, the report beside it; the exit code to use (0, or 1
/// with stdin unread when the state file has no original, so the shell's `||` runs it).
pub fn agy_status_line_main(state: Option<&str>) -> i32 {
    let Some(cmd) = state.and_then(|s| original_command(Path::new(s))) else {
        return 1;
    };
    let mut input = Vec::new();
    let _ = std::io::stdin()
        .take(status_line::STDIN_MAX)
        .read_to_end(&mut input);
    let text = String::from_utf8_lossy(&input).into_owned();
    let sender = std::env::var(TAB_TOKEN_VAR)
        .ok()
        .filter(|t| !t.is_empty())
        .and_then(|token| {
            std::thread::Builder::new()
                .name("flare-mcp-agy".into())
                .spawn(move || {
                    let mut channel =
                        FlareChannel::from_env().with_timeout(status_line::STATUS_TIMEOUT);
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    send(&text, &token, &mut channel, &hook::state_dir(), now);
                })
                .ok()
        });
    let start = Instant::now();
    let out = run_original(&cmd, &input, ORIGINAL_BUDGET);
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(&out);
    let _ = stdout.flush();
    // The send has its own 250 ms budget; it never holds the exit past it.
    if let Some(h) = sender {
        let mut nap = Duration::from_micros(250);
        while !h.is_finished() && start.elapsed() < status_line::STATUS_BUDGET {
            std::thread::sleep(nap);
            nap = (nap * 2).min(Duration::from_millis(5));
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ChannelError;

    const SAMPLE: &str = r#"{"email":"someone@example.com","cwd":"C:\\x","transcript_path":"C:\\t.jsonl",
        "plan_tier":"Pro","quota":{"gemini-5h":{"remaining_fraction":0.7,"reset_time":"2026-12-10T12:00:00Z","note":"x"},
        "3p-weekly":{"remaining_fraction":1}}}"#;

    struct Record(Vec<(Method, Value)>);

    impl Channel for Record {
        fn call(&mut self, method: Method, params: Value) -> Result<Value, ChannelError> {
            self.0.push((method, params));
            Ok(json!({}))
        }
    }

    /// Rule 1467: only the quota and the plan go to Flare; never the email.
    #[test]
    fn only_quota_and_plan_leave() {
        let p = report_params(SAMPLE).unwrap();
        assert_eq!(p["provider"], json!("agy"));
        assert_eq!(p["plan_tier"], json!("Pro"));
        assert_eq!(p["quota"]["gemini-5h"]["remaining_fraction"], json!(0.7));
        let t = p.to_string();
        for s in ["email", "example.com", "cwd", "transcript", "note"] {
            assert!(!t.contains(s), "{s} leaked: {t}");
        }
        for nothing in ["", "[]", "{}", r#"{"email":"a@b"}"#, r#"{"quota":{}}"#] {
            assert_eq!(report_params(nothing), None, "{nothing}");
        }
    }

    #[test]
    fn the_same_report_is_not_sent_twice_in_two_seconds() {
        let dir = std::env::temp_dir().join(format!("flare-mcp-agy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut ch = Record(Vec::new());
        assert!(send(SAMPLE, "tok", &mut ch, &dir, 1000));
        assert!(!send(SAMPLE, "tok", &mut ch, &dir, 1001));
        assert!(send(SAMPLE, "tok", &mut ch, &dir, 1002));
        assert_eq!(ch.0.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rule 1529: agy names its plan (`plan_tier`, "Google AI Pro") only a few lines after its quota (probe of agy's
    /// real status line JSON, 2026-12-12, keys as agy sent them). The later line with the plan goes to Flare within
    /// the 2 s, as its numbers differ.
    #[test]
    fn a_plan_that_comes_late_is_still_sent() {
        let early = r#"{"cwd":"C:\\x","session_id":"","model":{"id":"m"},"version":"1","product":"agy",
            "quota":{"gemini-5h":{"remaining_fraction":1,"reset_time":"2026-12-12T12:12:16Z","reset_in_seconds":60},
            "gemini-weekly":{"remaining_fraction":0.07}},"agent_state":"idle","sandbox":{"enabled":false},
            "terminal_width":140}"#;
        let late = early.replace(
            r#""terminal_width""#,
            r#""plan_tier":"Google AI Pro","terminal_width""#,
        );
        assert_eq!(report_params(early).unwrap().get("plan_tier"), None);
        assert_eq!(
            report_params(&late).unwrap()["plan_tier"],
            json!("Google AI Pro")
        );
        let dir = std::env::temp_dir().join(format!("flare-mcp-agy-late-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut ch = Record(Vec::new());
        assert!(send(early, "tok", &mut ch, &dir, 1000));
        assert!(send(&late, "tok", &mut ch, &dir, 1001));
        assert_eq!(ch.0[1].1["plan_tier"], json!("Google AI Pro"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_original_is_read_from_the_state_file() {
        let dir = std::env::temp_dir().join(format!("flare-mcp-agy-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = dir.join("agy-statusline.json");
        std::fs::write(
            &s,
            r#"{"original":{"command":"echo hi","padding":1},"installed_command":"x"}"#,
        )
        .unwrap();
        assert_eq!(original_command(&s).as_deref(), Some("echo hi"));
        std::fs::write(&s, r#"{"original":null}"#).unwrap();
        assert_eq!(original_command(&s), None);
        assert_eq!(original_command(&dir.join("none.json")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rule 1467: the original's stdout passes through byte for byte, with its stdin.
    /// Wall time of one quick original (docs/perf/2026-12-23-app-idle.md):
    /// `cargo test --release -p flare-mcp --lib bench_run_original -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing, run by hand"]
    fn bench_run_original() {
        let mut ms: Vec<f64> = (0..101)
            .map(|_| {
                let t = Instant::now();
                assert_eq!(
                    run_original("printf x", b"{}", Duration::from_secs(4)),
                    b"x"
                );
                t.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        eprintln!(
            "run_original(printf x): median {:.2} ms, min {:.2} ms",
            ms[50], ms[0]
        );
    }

    #[test]
    fn the_original_output_passes_through() {
        let cmd = if cfg!(windows) {
            "findstr \"^\""
        } else {
            "cat"
        };
        let out = run_original(cmd, b"line one\n", Duration::from_secs(4));
        let out = String::from_utf8_lossy(&out).replace("\r\n", "\n");
        assert_eq!(out, "line one\n");
        // A quoted original with a space in its path (A6).
        let dir = std::env::temp_dir().join(format!("flare agy {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(windows)]
        {
            let script = dir.join("sl.cmd");
            std::fs::write(&script, "@echo off\r\necho ORIG\r\n").unwrap();
            let out = run_original(
                &format!("\"{}\"", script.display()),
                b"{}",
                Duration::from_secs(4),
            );
            assert_eq!(String::from_utf8_lossy(&out).trim(), "ORIG");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rule 1467: a slow original is stopped at its budget, and what it printed so far is kept.
    #[test]
    fn a_slow_original_is_cut_at_its_budget() {
        let cmd = if cfg!(windows) {
            "echo early & ping -n 6 127.0.0.1 >nul"
        } else {
            "echo early; sleep 5"
        };
        let start = Instant::now();
        let out = run_original(cmd, b"", Duration::from_millis(800));
        assert!(
            start.elapsed() < Duration::from_millis(2500),
            "{:?}",
            start.elapsed()
        );
        assert!(String::from_utf8_lossy(&out).contains("early"));
    }
}
