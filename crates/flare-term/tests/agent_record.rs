//! Records what the real Codex and Antigravity (agy) draw for their prompt, for the fixtures in `tests/fixtures/codex_box/`
//! and `tests/fixtures/agy_box/`, and runs the prompt keys against them. Ignored: they need the programs. By hand:
//! `FLARE_RECORD_AGENT=<folder> cargo test -p flare-term --test agent_record -- --ignored --nocapture codex`.
//!
//! macOS too (2026-12-23): the same script in a pty, with `/` paths and the programs' own names.
//!
//! Headless (a pseudo console, no window) and never with the owner's login: each gets a home of its own, a stand-in key
//! and a model server on a closed port of this PC, so nothing of `~/.codex` or `~/.gemini` is read or written, and a slip
//! in a script could send nothing.
#![cfg(any(windows, target_os = "macos"))]

use std::path::PathBuf;

#[path = "common/agent_drive.rs"]
mod agent_drive;
use agent_drive::Launch;
use flare_agent::kinds::AgentKind;

const DEAD: &str = "http://127.0.0.1:9";
const KEY: &str = "flare-recorder-stand-in-key";

fn var(name: &str) -> Option<String> {
    std::env::var(format!("FLARE_RECORD_AGENT_{name}")).ok()
}

/// The program `exe` with a home of its own in the recorder's folder, `files` written into that home (path, text) and
/// `set` in its environment (`HOME` in a value is the home). None: the recorder is not asked for.
fn launch(
    agent: AgentKind,
    exe: &str,
    files: &[(&str, String)],
    set: &[(&str, &str)],
) -> Option<Launch> {
    let Ok(out) = std::env::var("FLARE_RECORD_AGENT") else {
        eprintln!("FLARE_RECORD_AGENT is not set; skipped");
        return None;
    };
    // One kind of slash: the folder's name must be found in the output to be scrubbed from it.
    let out_dir = PathBuf::from(if cfg!(windows) {
        out.replace('/', "\\")
    } else {
        out
    });
    let (work, home) = (out_dir.join("proj"), out_dir.join("home"));
    for d in [&work, &home] {
        std::fs::create_dir_all(d).expect("folder");
    }
    // The files the scripts' `@not` finds: without them Codex's file menu stays open on "see @not", and the steps after
    // it fail (the prompt is rightly not read while the menu has the arrows).
    for f in ["notes.txt", "nothing.txt"] {
        let p = work.join(f);
        if !p.exists() {
            std::fs::write(p, "stand-in\n").expect("file");
        }
    }
    let work_s = work.to_string_lossy().replace('\\', "\\\\");
    for (path, text) in files {
        let p = home.join(native(path));
        std::fs::create_dir_all(p.parent().expect("a folder")).expect("folder");
        std::fs::write(p, text.replace("WORK", &work_s)).expect("file");
    }
    let mut env: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| {
            let up = k.to_ascii_uppercase();
            let own = [
                "CLAUDE",
                "ANTHROPIC",
                "FLARE",
                "CODEX",
                "OPENAI",
                "GEMINI",
                "GOOGLE",
                "AGY",
                "ANTIGRAVITY",
                "JETSKI",
                "AZURE",
                "AWS",
                "TERM",
                "COLORTERM",
                "NO_COLOR",
                "FORCE_COLOR",
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "NO_PROXY",
            ];
            !own.iter().any(|o| up.starts_with(o))
        })
        .collect();
    let home_s = home.to_string_lossy().into_owned();
    let common = [
        ("TERM", "xterm-256color"),
        ("COLORTERM", "truecolor"),
        ("USERPROFILE", "HOME"),
        ("HOME", "HOME"),
        ("APPDATA", "HOME\\AppData\\Roaming"),
        ("LOCALAPPDATA", "HOME\\AppData\\Local"),
        ("HTTP_PROXY", DEAD),
        ("HTTPS_PROXY", DEAD),
        ("ALL_PROXY", DEAD),
        ("NO_PROXY", "127.0.0.1,localhost"),
    ];
    let more = var("ENV").unwrap_or_default();
    let more = more.lines().filter_map(|l| l.split_once('='));
    for (k, v) in common.into_iter().chain(set.iter().copied()).chain(more) {
        env.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
        if !v.is_empty() {
            env.push((k.into(), native(v).replace("HOME", &home_s)));
        }
    }
    Some(Launch {
        agent,
        no_ground: var("NO_GROUND").is_some(),
        exe: var("EXE").unwrap_or_else(|| exe.into()),
        args: var("ARGS")
            .or((agent == AgentKind::Codex).then(|| "--no-daemon".into()))
            .map(|a| a.lines().map(str::to_string).collect())
            .unwrap_or_default(),
        env,
        out_dir,
        work,
        cols: var("COLS").and_then(|c| c.parse().ok()).unwrap_or(120),
        rows: var("ROWS")
            .and_then(|r| r.parse().ok())
            .unwrap_or(agent_drive::ROWS),
        answers: var("ANSWERS").unwrap_or_default(),
    })
}

/// A path written with `\\` in this file, in this system's form.
fn native(p: &str) -> String {
    if cfg!(windows) {
        p.to_string()
    } else {
        p.replace('\\', "/")
    }
}

/// The program's own name: `<name>.exe` on Windows.
fn program(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// Codex with a model provider that needs no login and has no server.
fn codex() -> Option<Launch> {
    let config = format!(
        "model = \"stand-in\"\nmodel_provider = \"none\"\ncheck_for_update_on_startup = false\n\
         [model_providers.none]\nname = \"none\"\nbase_url = \"{DEAD}/v1\"\nwire_api = \"responses\"\n\
         requires_openai_auth = false\n[analytics]\nenabled = false\n{}\n\
         [projects.\"WORK\"]\ntrust_level = \"trusted\"\n",
        var("CONFIG").unwrap_or_default()
    );
    launch(
        AgentKind::Codex,
        &program("codex"),
        &[(".codex\\config.toml", config)],
        &[("CODEX_HOME", "HOME\\.codex")],
    )
}

/// agy in its Gemini API key mode: no sign-in, and its token store in a file, so the one in Windows is never opened.
fn agy() -> Option<Launch> {
    let more = var("CONFIG").unwrap_or_default();
    let settings =
        format!("{{\"modelProvider\":\"gemini\",\"trustedWorkspaces\":[\"WORK\"]{more}}}");
    launch(
        AgentKind::Agy,
        &program("agy"),
        &[(".gemini\\antigravity-cli\\settings.json", settings)],
        &[
            ("GEMINI_HOME", "HOME"),
            ("GEMINI_API_KEY", KEY),
            ("GOOGLE_GEMINI_BASE_URL", DEAD),
            ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "true"),
            ("AGY_CLI_DISABLE_AUTO_UPDATE", "true"),
            ("AGY_CLI_HIDE_ACCOUNT_INFO", "true"),
        ],
    )
}

/// agy's first start: the colour scheme it stands on, no data sharing, Done.
const AGY_FIRST: &str = "keys ^M\nsleep 800\nkeys ^M\nsleep 800\nkeys ^[[B\nsleep 400\nkeys ^[[C\nsleep 400\nkeys ^M\nsleep 1500\n";

fn script() -> String {
    var("SCRIPT").map_or_else(
        || "type hello world\nsave typed\n".into(),
        |p| std::fs::read_to_string(p).expect("script"),
    )
}

#[test]
#[ignore = "records the real Codex: run by hand with FLARE_RECORD_AGENT=<folder>"]
fn record_codex() {
    if let Some(l) = codex() {
        agent_drive::drive(&l, &script());
    }
}

#[test]
#[ignore = "records the real agy: run by hand with FLARE_RECORD_AGENT=<folder>"]
fn record_agy() {
    if let Some(l) = agy() {
        agent_drive::drive(&l, &(AGY_FIRST.to_string() + &script()));
    }
}

const KEYS: &str = include_str!("agent_keys.script");
const STAGES: &str = include_str!("agent_stages.script");

/// The steps of a script for one of them.
fn steps_for(name: &str, script: &str) -> String {
    script
        .lines()
        .filter_map(
            |l| match l.strip_prefix('@').and_then(|l| l.split_once(' ')) {
                Some((who, step)) => (who == name).then_some(step),
                None => Some(l),
            },
        )
        .fold(String::new(), |all, l| all + l + "\n")
}

/// Every prompt key as Flare plans it, pressed in the real program: what it did is read back from the screen. Run it
/// after an update of the agent.
#[test]
#[ignore = "runs the real Codex: by hand with FLARE_RECORD_AGENT=<folder>"]
fn every_prompt_key_works_in_the_real_codex() {
    if let Some(l) = codex() {
        agent_drive::drive(&l, &steps_for("codex", KEYS));
    }
}

#[test]
#[ignore = "runs the real agy: by hand with FLARE_RECORD_AGENT=<folder>"]
fn every_prompt_key_works_in_the_real_agy() {
    if let Some(l) = agy() {
        agent_drive::drive(&l, &(AGY_FIRST.to_string() + &steps_for("agy", KEYS)));
    }
}

/// Writes the fixtures: `<stage>.raw` is the output up to the stage, `<stage>.dump` the screen then.
#[test]
#[ignore = "records the real Codex: by hand with FLARE_RECORD_AGENT=<folder>"]
fn record_the_fixtures_of_codex() {
    if let Some(l) = codex() {
        agent_drive::drive(&l, &steps_for("codex", STAGES));
    }
}

#[test]
#[ignore = "records the real agy: by hand with FLARE_RECORD_AGENT=<folder>"]
fn record_the_fixtures_of_agy() {
    if let Some(l) = agy() {
        agent_drive::drive(&l, &(AGY_FIRST.to_string() + &steps_for("agy", STAGES)));
    }
}

const SEND: &str = include_str!("agent_send.script");
const VIM: &str = include_str!("agent_vim.script");

/// The stages of the dictation send (2026-12-15 dictation spec, 5.3): a paste with a line break, its Enter, and an Enter
/// while a shell command runs. No model is needed: the message is sent to a closed port and fails there.
#[test]
#[ignore = "records the real Codex: by hand with FLARE_RECORD_AGENT=<folder>"]
fn record_the_send_fixtures_of_codex() {
    if let Some(l) = codex() {
        agent_drive::drive(&l, &steps_for("codex", SEND));
    }
}

#[test]
#[ignore = "records the real agy: by hand with FLARE_RECORD_AGENT=<folder>"]
fn record_the_send_fixtures_of_agy() {
    if let Some(l) = agy() {
        agent_drive::drive(&l, &(AGY_FIRST.to_string() + &steps_for("agy", SEND)));
    }
}

/// A bracketed paste in vim NORMAL mode (spec 5.4, agy's gate). Run with vim on in the recorder's own settings:
/// `FLARE_RECORD_AGENT_CONFIG` = `[tui]` `vim_mode_default = true` for Codex, `,"vim":true` for agy.
#[test]
#[ignore = "records the real Codex: by hand with FLARE_RECORD_AGENT=<folder>"]
fn record_the_vim_fixtures_of_codex() {
    if let Some(l) = codex() {
        agent_drive::drive(&l, &steps_for("codex", VIM));
    }
}

#[test]
#[ignore = "records the real agy: by hand with FLARE_RECORD_AGENT=<folder>"]
fn record_the_vim_fixtures_of_agy() {
    if let Some(l) = agy() {
        agent_drive::drive(&l, &(AGY_FIRST.to_string() + &steps_for("agy", VIM)));
    }
}

const SESSION: &str = include_str!("agent_session.script");

/// The stages of the session rows (rule 1813): `/exit`, `/compact` and Escape while a turn runs. agy says its state by
/// OSC 7501 only when asked: `FLARE_RECORD_AGENT_ENV` = `AGY_CLI_OSC7501=on`, as Flare sets it.
#[test]
#[ignore = "records the real Codex: by hand with FLARE_RECORD_AGENT=<folder>"]
fn record_the_session_fixtures_of_codex() {
    if let Some(l) = codex() {
        agent_drive::drive(&l, &steps_for("codex", SESSION));
    }
}

#[test]
#[ignore = "records the real agy: by hand with FLARE_RECORD_AGENT=<folder>"]
fn record_the_session_fixtures_of_agy() {
    if let Some(l) = agy() {
        agent_drive::drive(&l, &(AGY_FIRST.to_string() + &steps_for("agy", SESSION)));
    }
}

const QUESTION: &str = include_str!("agent_question.script");

/// The pages of agy's `ask_question` form (rule 1823). This one needs a model that asks: `tools/question-probe/stub_gemini.py`,
/// a fake Gemini API on this PC, named by `FLARE_RECORD_AGENT_ENV` = `GOOGLE_GEMINI_BASE_URL=http://127.0.0.1:<port>`.
#[test]
#[ignore = "records the real agy: by hand with FLARE_RECORD_AGENT=<folder> and stub_gemini.py"]
fn record_the_question_fixtures_of_agy() {
    if let Some(l) = agy() {
        agent_drive::drive(&l, &(AGY_FIRST.to_string() + QUESTION));
    }
}

const QUESTION_CODEX: &str = include_str!("agent_question_codex.script");

/// The pages of Codex's `request_user_input` form (rule 1980), against `tools/question-probe/stub_responses.py`, a fake
/// Responses API on this PC. How to name it, and the other forms: `fixtures/codex_box/README.md`.
#[test]
#[ignore = "records the real Codex: by hand with FLARE_RECORD_AGENT=<folder> and stub_responses.py"]
fn record_the_question_fixtures_of_codex() {
    if let Some(l) = codex() {
        agent_drive::drive(&l, QUESTION_CODEX);
    }
}
