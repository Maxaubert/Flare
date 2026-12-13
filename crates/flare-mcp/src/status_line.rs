//! `flare-mcp --status-line`: the feed of the sidebar quick view (issue #354, rule 1400). A Claude Code status line
//! script pipes the JSON Claude Code gave it on stdin to this program, once per status line run. It takes only the
//! account's 5-hour and weekly limits (`rate_limits.five_hour`, `rate_limits.seven_day`: `used_percentage`,
//! `resets_at`), and the share of the context window in use (`context_window.used_percentage`, for the tab menu's
//! "Compact" row, rule 1531), and sends them to the Flare tab it runs in as one `usage.report`. Nothing else of the
//! input leaves this process. The context is the tab's own and never reaches the app-wide quick view (rule 1418).
//!
//! A status line runs often and must never get slower or print more because of this: outside Flare (no tab token) it
//! returns at once, it prints nothing on any path, it always exits 0, and the whole run is capped at
//! [`STATUS_BUDGET`]. The same numbers sent less than [`SAME_SKIP`] ago are not sent again.
//!
//! Setup, for the person's own status line script (`docs/quick-view.md`):
//! - PowerShell: `$raw | & $env:FLARE_MCP_EXE --status-line`, where `$raw` is the stdin text the script read.
//! - sh: `printf '%s' "$input" | "$FLARE_MCP_EXE" --status-line`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flare_ctl::Method;
use serde_json::{Map, Value, json};

use crate::{Channel, FlareChannel, TAB_TOKEN_VAR, hook};

/// The argument that runs the status line feed instead of the MCP server.
pub const STATUS_LINE_FLAG: &str = "--status-line";
/// The most of the status line's input that is read. Claude Code's JSON is about 2 KiB.
pub const STDIN_MAX: u64 = 64 * 1024;
/// How long one connect or answer may take.
pub const STATUS_TIMEOUT: Duration = Duration::from_millis(250);
/// The most the whole run may take, whatever happens inside it (rule 1400).
pub const STATUS_BUDGET: Duration = Duration::from_millis(300);
/// The same numbers are not sent again within this long.
pub const SAME_SKIP_S: i64 = 2;

/// The `usage.report` params in a status line's JSON, or `None` when it has nothing for Flare. Percentages are
/// clamped to 0 to 100; a limit that is missing, null or not a number is left out (Flare then keeps what it had).
/// `context` (rule 1531) is the percent in use, or `null` when Claude Code gives null (before the first answer and
/// just after a compact: Flare then forgets the tab's last one); with no `context_window` at all it is left out.
pub fn report_params(input: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(input).ok()?;
    let mut out = Map::new();
    let limits = v.get("rate_limits");
    for (from, to) in [("five_hour", "five_hour"), ("seven_day", "weekly")] {
        let Some(l) = limits.and_then(|r| r.get(from)) else {
            continue;
        };
        let used = l.get("used_percentage").and_then(pct);
        let at = l.get("resets_at").and_then(unix_secs);
        if let (Some(used), Some(resets_at)) = (used, at) {
            out.insert(to.into(), json!({"used": used, "resets_at": resets_at}));
        }
    }
    if let Some(c) = v.get("context_window").filter(|c| c.is_object()) {
        match c.get("used_percentage") {
            Some(Value::Null) | None => {
                out.insert("context".into(), Value::Null);
            }
            Some(n) => {
                if let Some(used) = pct(n) {
                    out.insert("context".into(), json!(used));
                }
            }
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

fn pct(v: &Value) -> Option<f64> {
    v.as_f64()
        .filter(|f| f.is_finite())
        .map(|f| f.clamp(0.0, 100.0))
}

fn unix_secs(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
}

fn last_path(dir: &Path, tab_token: &str) -> PathBuf {
    dir.join(format!("usage-{}.json", hook::state_key(tab_token, None)))
}

/// Whether `params` went out less than [`SAME_SKIP_S`] before `now`, by the note in `path`.
fn sent_just_now(path: &Path, params: &Value, now: i64) -> bool {
    let Some(last) = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return false;
    };
    let at = last.get("at").and_then(Value::as_i64).unwrap_or(i64::MIN);
    last.get("params") == Some(params) && now.saturating_sub(at) < SAME_SKIP_S
}

/// One run against `channel` at `now` (Unix seconds), remembering in `dir`. True when a report went out and Flare took
/// it. Prints nothing.
pub fn run_status_line(
    input: &str,
    tab_token: &str,
    channel: &mut dyn Channel,
    dir: &Path,
    now: i64,
) -> bool {
    let Some(params) = report_params(input) else {
        return false;
    };
    let path = last_path(dir, tab_token);
    if sent_just_now(&path, &params, now) {
        return false;
    }
    if channel.call(Method::UsageReport, params.clone()).is_err() {
        return false;
    }
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(&path, json!({"params": params, "at": now}).to_string());
    true
}

/// The feed as `main` runs it: nothing outside a Flare tab, nothing printed, exit 0, at most [`STATUS_BUDGET`].
pub fn status_line_main() {
    let Some(token) = std::env::var(TAB_TOKEN_VAR).ok().filter(|t| !t.is_empty()) else {
        return;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("flare-mcp-status".into())
        .spawn(move || {
            let mut input = String::new();
            let _ = std::io::stdin().take(STDIN_MAX).read_to_string(&mut input);
            let mut channel = FlareChannel::from_env().with_timeout(STATUS_TIMEOUT);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            run_status_line(&input, &token, &mut channel, &hook::state_dir(), now);
            let _ = tx.send(());
        });
    if spawned.is_err() {
        return;
    }
    // Past the budget the worker is left behind: `main` returns and the process exits with it.
    let _ = rx.recv_timeout(STATUS_BUDGET);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ChannelError;

    /// What Claude Code gives a status line (keys seen in a real run on 2026-11-30, values made up).
    const SAMPLE: &str = r#"{
        "session_id": "1b2c3d4e-0000-4000-8000-000000000000",
        "cwd": "C:\\repo",
        "model": {"id": "claude-x", "display_name": "X"},
        "transcript_path": "C:\\secret\\path.jsonl",
        "rate_limits": {
            "five_hour": {"used_percentage": 62.5, "resets_at": 1796015356},
            "seven_day": {"used_percentage": 140, "resets_at": 1796518800.0}
        },
        "context_window": {"used_percentage": 41, "context_window_size": 200000}
    }"#;

    struct Record(Vec<(Method, Value)>, bool);

    impl Channel for Record {
        fn call(&mut self, method: Method, params: Value) -> Result<Value, ChannelError> {
            self.0.push((method, params));
            if self.1 {
                Ok(json!({}))
            } else {
                Err(ChannelError::NotRunning("test".into()))
            }
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flare-mcp-status-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Rules 1400 and 1531: only the limits and the context's percent go to Flare, clamped; never the window's size,
    /// the session, its paths or its model.
    #[test]
    fn only_the_limits_and_the_context_go_to_flare_clamped() {
        let p = report_params(SAMPLE).unwrap();
        assert_eq!(
            p,
            json!({
                "five_hour": {"used": 62.5, "resets_at": 1796015356},
                "weekly": {"used": 100.0, "resets_at": 1796518800},
                "context": 41.0
            })
        );
        let text = p.to_string();
        for secret in [
            "session_id",
            "transcript",
            "secret",
            "cwd",
            "model",
            "context_window",
            "200000",
        ] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
    }

    #[test]
    fn missing_null_and_odd_fields_are_left_out() {
        // A null 5-hour window (seen in a real run) leaves only the weekly one.
        let p = report_params(
            r#"{"rate_limits": {"five_hour": null, "seven_day": {"used_percentage": 3, "resets_at": 99}}}"#,
        )
        .unwrap();
        assert_eq!(p, json!({"weekly": {"used": 3.0, "resets_at": 99}}));
        for nothing in [
            "",
            "not json",
            "[]",
            r#"{"model": {}}"#,
            r#"{"rate_limits": {"five_hour": {"used_percentage": "62", "resets_at": 1}}}"#,
            r#"{"rate_limits": {"five_hour": {"used_percentage": 62}}}"#,
            r#"{"context_window": {"used_percentage": "41"}}"#,
            r#"{"context_window": null}"#,
        ] {
            assert_eq!(report_params(nothing), None, "{nothing}");
        }
    }

    /// Rule 1531: the context alone is a report; a null one (before the first answer, just after a compact) is sent as
    /// null so Flare forgets the old percent; an odd one is clamped.
    #[test]
    fn the_context_alone_goes_and_a_null_one_says_forget() {
        assert_eq!(
            report_params(r#"{"context_window": {"used_percentage": 41}}"#),
            Some(json!({"context": 41.0}))
        );
        assert_eq!(
            report_params(
                r#"{"context_window": {"used_percentage": null, "context_window_size": 200000}}"#
            ),
            Some(json!({"context": null}))
        );
        assert_eq!(
            report_params(r#"{"context_window": {"context_window_size": 200000}}"#),
            Some(json!({"context": null}))
        );
        assert_eq!(
            report_params(r#"{"context_window": {"used_percentage": 130}}"#),
            Some(json!({"context": 100.0}))
        );
    }

    /// Rule 1541: the plugin's context module sends only `context_window`, with no `rate_limits`. Its whole number
    /// and its null both go, and nothing is made up for the limits it does not carry.
    #[test]
    fn the_context_modules_minimal_json_goes_without_limits() {
        assert_eq!(
            report_params(r#"{"context_window":{"used_percentage":14}}"#),
            Some(json!({"context": 14.0}))
        );
        assert_eq!(
            report_params(r#"{"context_window":{"used_percentage":null}}"#),
            Some(json!({"context": null}))
        );
        let mut channel = Record(Vec::new(), true);
        let dir = scratch("module");
        assert!(run_status_line(
            r#"{"context_window":{"used_percentage":14}}"#,
            "tok",
            &mut channel,
            &dir,
            1_000
        ));
        assert_eq!(
            channel.0,
            vec![(Method::UsageReport, json!({"context": 14.0}))]
        );
    }

    #[test]
    fn the_same_numbers_are_not_sent_again_within_two_seconds() {
        let dir = scratch("same");
        let mut ch = Record(Vec::new(), true);
        assert!(run_status_line(SAMPLE, "tok", &mut ch, &dir, 1000));
        assert!(!run_status_line(SAMPLE, "tok", &mut ch, &dir, 1001));
        assert!(run_status_line(
            SAMPLE,
            "tok",
            &mut ch,
            &dir,
            1000 + SAME_SKIP_S
        ));
        assert_eq!(ch.0.len(), 2);
        assert!(ch.0.iter().all(|(m, _)| *m == Method::UsageReport));
        // Another tab has a note of its own; the note never holds the tab's token.
        assert!(run_status_line(SAMPLE, "other", &mut ch, &dir, 1001));
        for entry in std::fs::read_dir(&dir).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().to_string();
            assert!(!name.contains("tok") && !name.contains("other"), "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_flare_that_does_not_answer_is_tried_again_next_run() {
        let dir = scratch("down");
        let mut ch = Record(Vec::new(), false);
        assert!(!run_status_line(SAMPLE, "tok", &mut ch, &dir, 1000));
        assert!(!run_status_line(SAMPLE, "tok", &mut ch, &dir, 1000));
        assert_eq!(ch.0.len(), 2, "a failed send is not remembered");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_for_flare_makes_no_call() {
        let dir = scratch("none");
        let mut ch = Record(Vec::new(), true);
        assert!(!run_status_line(
            r#"{"model": {}}"#,
            "tok",
            &mut ch,
            &dir,
            1000
        ));
        assert!(ch.0.is_empty());
    }
}
