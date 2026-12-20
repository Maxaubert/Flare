//! The web panel's browser closed and opened again at once (rule 1788): `webEngineRestart`, the report's repro D
//! (2026-12-19).
//!
//! Flare used to drop the browser with the panel's last page and make a new one on the same folder at once, while the
//! old one was still shutting down; a new view could attach to the dying browser and die with it. The scenario opens a
//! page, closes the panel and opens a page again within a second, ten times, and holds that every open answers with a
//! loaded page, that the log has no browser process failure and no load that failed with `unknown`, that no new crash
//! report appears in the world's own WebView2 folder (counted by name only, never opened), and that the browser was
//! used again (a `web-engine` line with `step: reuse`).
//!
//! It starts the built release exe in its own world and profile, offscreen and unfocusable like every scenario; the
//! only browser it touches is the one that world's Flare starts, and the reaper ends only processes of that world.

use std::path::Path;
use std::time::Instant;

use flare_ctl::{ClientError, Method};
use flare_diag::reader::read_lines;
use serde_json::{json, Value};

use super::input_b::prompt;
use super::web::{channel_of, hello, launch_with, web_root, HOST, LOAD};
use crate::ctx::{App, Ctx};

/// How many close and open rounds are made.
const ROUNDS: usize = 10;

pub fn web_engine_restart(ctx: &mut Ctx) -> Result<(), String> {
    let root = web_root(ctx)?;
    // Scripts on: the rounds raise a dialog in the page by `browser.eval`.
    let profile = ctx.ensure_world().profile.clone();
    std::fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
    std::fs::write(
        profile.join("settings.json"),
        json!({"flare.web.agentEval": "1"}).to_string(),
    )
    .map_err(|e| e.to_string())?;
    let mut app = launch_with(ctx, &root, 96, &[])?;
    let r = rounds(ctx, &mut app);
    let left = app.close();
    ctx.ok(left, "the app quits by itself");
    r
}

/// The crash reports in the world's WebView2 folder, by file name only (a report is never opened).
fn crash_reports(profile: &Path) -> Vec<String> {
    let dir = profile
        .join("WebView2")
        .join("EBWebView")
        .join("Crashpad")
        .join("reports");
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".dmp"))
        .collect()
}

fn text<'a>(l: &'a flare_diag::reader::Line, k: &str) -> Option<&'a str> {
    l.raw.get(k).and_then(Value::as_str)
}

/// The error message of a call, or "".
fn message(r: &Result<Value, ClientError>) -> String {
    match r {
        Err(ClientError::Remote(e)) => e.message.clone(),
        _ => String::new(),
    }
}

fn rounds(ctx: &mut Ctx, app: &mut App) -> Result<(), String> {
    prompt(app)?;
    let (pipe, _front, token) = channel_of(app)?;
    let mut c = hello(&pipe, &token).map_err(|e| format!("hello: {e}"))?;
    let before = crash_reports(&app.profile);
    let first = c.call(
        Method::BrowserOpen,
        json!({ "url": format!("{HOST}/index.html") }),
        LOAD,
    );
    ctx.ok(
        first.as_ref().is_ok_and(|v| v["loaded"] == json!(true)),
        format!("the first page loads ({first:?})"),
    );
    let mut slowest = 0u128;
    for i in 0..ROUNDS {
        // Every other round the page closes with a dialog held: the hold is let go with it, and the page opened next
        // has its own dialogs held again (rules 1781, 1787).
        if i % 2 == 1 {
            let r = c.call(
                Method::BrowserEval,
                json!({ "expression": format!("alert('held {i}')") }),
                LOAD,
            );
            ctx.ok(
                message(&r).contains("alert dialog") && message(&r).contains(&format!("held {i}")),
                format!("round {i}: the reopened page's alert is held for the agent ({r:?})"),
            );
        }
        let closed = c.call(Method::PanelClose, json!({}), LOAD);
        ctx.ok(
            closed.as_ref().is_ok_and(|v| v["closed"] == json!(true)),
            format!("round {i}: panel.close closes the web panel ({closed:?})"),
        );
        let page = if i % 2 == 0 { "two.html" } else { "index.html" };
        let t0 = Instant::now();
        let r = c.call(
            Method::BrowserOpen,
            json!({ "url": format!("{HOST}/{page}") }),
            LOAD,
        );
        let took = t0.elapsed().as_millis();
        slowest = slowest.max(took);
        ctx.ok(
            r.as_ref().is_ok_and(|v| {
                v["loaded"] == json!(true) && v["url"].as_str().is_some_and(|u| u.ends_with(page))
            }),
            format!("round {i}: open_page at once after the close loads {page} ({r:?}, {took} ms)"),
        );
    }
    let r = c.call(
        Method::BrowserEval,
        json!({ "expression": "window.print()" }),
        LOAD,
    );
    let kept = message(&r).contains("does not print for agents") || {
        // The call may end before the ask arrives: the next look carries the note then.
        let v = c.call(Method::BrowserLook, json!({}), LOAD);
        v.is_ok_and(|v| v.to_string().contains("does not print for agents"))
    };
    ctx.ok(
        kept,
        format!("the reopened page's print is kept from it ({r:?})"),
    );
    println!("  note  the slowest open after a close took {slowest} ms");
    // The log has its lines a moment after the calls.
    let logs = crate::world::logs_dir(&app.profile);
    ctx.until("the browser's steps to be in the log", 10_000, &mut || {
        read_lines(&logs)
            .iter()
            .any(|l| text(l, "k") == Some("web-engine") && text(l, "step") == Some("reuse"))
    });
    let lines = read_lines(&logs);
    let browser_failed = lines
        .iter()
        .filter(|l| text(l, "k") == Some("web-process") && text(l, "process") == Some("browser"))
        .count();
    ctx.ok(
        browser_failed == 0,
        format!("no browser process failed ({browser_failed} web-process lines of the browser)"),
    );
    let unknown = lines
        .iter()
        .filter(|l| text(l, "k") == Some("web-load-failed") && text(l, "error") == Some("unknown"))
        .count();
    ctx.ok(
        unknown == 0,
        format!("no load failed with unknown ({unknown} lines)"),
    );
    let steps: Vec<String> = lines
        .iter()
        .filter(|l| text(l, "k") == Some("web-engine"))
        .filter_map(|l| text(l, "step").map(str::to_string))
        .collect();
    ctx.ok(
        steps.iter().any(|s| s == "reuse"),
        format!("the kept browser is used again ({steps:?})"),
    );
    let after = crash_reports(&app.profile);
    let new: Vec<&String> = after.iter().filter(|n| !before.contains(n)).collect();
    ctx.ok(
        new.is_empty(),
        format!(
            "no new crash report in the world's WebView2 folder ({} new)",
            new.len()
        ),
    );
    let _ = c.call(Method::PanelClose, json!({}), LOAD);
    Ok(())
}
