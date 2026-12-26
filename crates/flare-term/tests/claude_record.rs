//! Records what the real Claude Code draws for its prompt box (rule 1235), for the fixtures in
//! `tests/fixtures/claude_box/`. Ignored: it needs `claude` on PATH. Run it by hand:
//! `FLARE_RECORD_CLAUDE=<folder> cargo test -p flare-term --test claude_record -- --ignored --nocapture`.
//!
//! Headless: the agent runs in a pseudo console, no window. It gets its own config folder and a stand-in API key,
//! so nothing of the owner's `~/.claude` is read or written, and no prompt is ever sent.
#![cfg(windows)]

use std::path::PathBuf;

#[path = "common/agent_drive.rs"]
mod agent_drive;
use agent_drive::Launch;

/// The width recorded at (FLARE_RECORD_CLAUDE_COLS, else 120).
fn cols() -> u16 {
    std::env::var("FLARE_RECORD_CLAUDE_COLS")
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(120)
}
const KEY: &str = "sk-ant-api03-flare-recorder-stand-in-key-000000000000000000000000";

/// The default steps: empty, typed, a typed line break (backslash then Enter, Claude's own way on every terminal)
/// and the caret moved three cells back.
const STAGES: &str = "save 1-empty\ntype hello world\nsave 2-typed\nkeys \\\nkeys ^M\ntype second line\n\
                      save 3-two-lines\nkeys ^[[D^[[D^[[D\nsave 4-caret-inside\n";

#[test]
#[ignore = "records the real Claude Code: run by hand with FLARE_RECORD_CLAUDE=<folder>"]
fn record_claude_prompt_box() {
    // The steps: FLARE_RECORD_CLAUDE_SCRIPT (a file) or the four stages of `fixtures/claude_box/README.md`.
    let script = std::env::var("FLARE_RECORD_CLAUDE_SCRIPT").map_or_else(
        |_| STAGES.to_string(),
        |p| std::fs::read_to_string(p).expect("script"),
    );
    drive(&script);
}

/// Every prompt key against the real Claude Code (rules 1235, 1618 to 1621): each step reads the box as Flare does,
/// sends what `plan` says, and reads what Claude made of it. Run it with and without CLAUDE_CODE_NATIVE_CURSOR=1 in
/// FLARE_RECORD_CLAUDE_ENV. Never sends a prompt.
#[test]
#[ignore = "drives the real Claude Code: run by hand with FLARE_RECORD_CLAUDE=<folder>"]
fn every_prompt_key_does_its_work_in_the_real_claude() {
    drive(include_str!("claude_keys.script"));
}

/// Claude with a throwaway config folder and the stand-in key, taken through the script.
fn drive(script: &str) {
    let Ok(out_dir) = std::env::var("FLARE_RECORD_CLAUDE") else {
        eprintln!("FLARE_RECORD_CLAUDE is not set; skipped");
        return;
    };
    // One kind of slash: the folder's name must be found in the output to be scrubbed from it.
    let out_dir = PathBuf::from(out_dir.replace('/', "\\"));
    let work = out_dir.join("proj");
    let cfg = out_dir.join("cfg");
    std::fs::create_dir_all(&work).expect("work folder");
    std::fs::create_dir_all(&cfg).expect("config folder");
    // Onboarding done, the stand-in key approved, the folder trusted: the prompt shows at once.
    let tail: String = KEY
        .chars()
        .rev()
        .take(20)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let work_s = work.to_string_lossy().replace('\\', "/");
    // Server flags to record under, a JSON object (`{"tengu_native_cursor":true}`, rule 1618).
    let features = std::env::var("FLARE_RECORD_CLAUDE_FEATURES").unwrap_or_else(|_| "{}".into());
    let state = format!(
        "{{\"hasCompletedOnboarding\":true,\"theme\":\"dark\",\"numStartups\":5,\
         \"cachedGrowthBookFeatures\":{features},\
         \"customApiKeyResponses\":{{\"approved\":[\"{tail}\"],\"rejected\":[]}},\
         \"projects\":{{\"{work_s}\":{{\"hasTrustDialogAccepted\":true,\"allowedTools\":[]}}}}}}"
    );
    // Another state altogether (`{}` with onboarding done shows the key and trust dialogs); `WORK` is the folder.
    let state =
        std::env::var("FLARE_RECORD_CLAUDE_STATE").map_or(state, |s| s.replace("WORK", &work_s));
    std::fs::write(cfg.join(".claude.json"), state).expect("state");
    // Settings to record under (Max's: `{"theme":"auto","tui":"fullscreen"}`).
    if let Ok(settings) = std::env::var("FLARE_RECORD_CLAUDE_SETTINGS") {
        std::fs::write(cfg.join("settings.json"), settings).expect("settings");
    }

    let mut env: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| {
            let up = k.to_ascii_uppercase();
            !(up.starts_with("CLAUDE")
                || up.starts_with("ANTHROPIC")
                || up.starts_with("FLARE")
                || up == "TERM"
                || up == "COLORTERM"
                || up == "NO_COLOR"
                || up == "FORCE_COLOR")
        })
        .collect();
    env.push(("TERM".into(), "xterm-256color".into()));
    env.push(("COLORTERM".into(), "truecolor".into()));
    env.push((
        "CLAUDE_CONFIG_DIR".into(),
        cfg.to_string_lossy().into_owned(),
    ));
    env.push(("ANTHROPIC_API_KEY".into(), KEY.into()));
    env.push(("DISABLE_AUTOUPDATER".into(), "1".into()));
    env.push((
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
        "1".into(),
    ));

    // More variables, one `NAME=value` per line; `NAME=` alone takes one away.
    for l in std::env::var("FLARE_RECORD_CLAUDE_ENV")
        .unwrap_or_default()
        .lines()
    {
        if let Some((k, v)) = l.split_once('=') {
            env.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
            if !v.is_empty() {
                env.push((k.into(), v.into()));
            }
        }
    }

    let exe = std::env::var("FLARE_RECORD_CLAUDE_EXE").unwrap_or_else(|_| "claude.exe".into());
    let launch = Launch {
        agent: flare_agent::kinds::AgentKind::Claude,
        no_ground: false,
        exe,
        // Extra arguments, one per line (`-n` and a name: Claude then shows the name in the box's top rule).
        args: std::env::var("FLARE_RECORD_CLAUDE_ARGS")
            .map(|a| a.lines().map(str::to_string).collect())
            .unwrap_or_default(),
        env,
        out_dir,
        work,
        cols: cols(),
        rows: agent_drive::ROWS,
        answers: std::env::var("FLARE_RECORD_CLAUDE_ANSWERS").unwrap_or_default(),
    };
    agent_drive::drive(&launch, script);
}
