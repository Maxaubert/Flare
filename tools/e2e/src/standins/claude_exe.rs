//! A `claude` that is a program (rule 1827): a copy of this driver named `claude.exe`, first on the PATH. A first message
//! goes to a program only, so the `claude.cmd` of `agent_cmd` cannot stand in here.
//!
//! Each start adds one JSON line to `claude-starts.jsonl` beside the copy: its arguments, its folder and the first start's
//! variables it still sees (none, when the start line took them out). It then names its session the way Claude's plugin
//! does, writes that session's transcript, and stays until its tab ends.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::hooklines::hook_line;

const STARTS: &str = "claude-starts.jsonl";

/// Whether this process is the copy (the driver's `main` asks before anything else).
pub fn is_me() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.file_stem()? == "claude"))
        .unwrap_or(false)
}

/// Puts the stand-in into `dir`.
pub fn install(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    std::fs::copy(me, dir.join(name)).map_err(|e| format!("copy the stand-in: {e}"))?;
    Ok(())
}

/// The starts so far, oldest first.
pub fn starts(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join(STARTS))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// The copy's run.
pub fn run() -> i32 {
    let dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    let session = args
        .iter()
        .position(|a| a == "--resume")
        .and_then(|i| args.get(i + 1).cloned())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let left: Vec<String> = std::env::vars()
        .map(|(k, _)| k)
        .filter(|k| k.starts_with("FLARE_FIRST") || k == "FLARE_RESUME_ID")
        .collect();
    if let Some(home) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        let of = flare_agent::resume::encode_cwd(&cwd.to_string_lossy());
        let project = PathBuf::from(home).join("projects").join(of);
        let _ = std::fs::create_dir_all(&project);
        let line = "{\"type\":\"user\",\"entrypoint\":\"cli\"}\n";
        let _ = std::fs::write(project.join(format!("{session}.jsonl")), line);
    }
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]0;\u{2733} Claude Code\x07stand-in claude\r\n");
    for state in ["working", "done"] {
        let _ = write!(out, "{}", hook_line(state, &json!({"session": session})));
    }
    let _ = out.flush();
    // Last, so a line in the file means the session was named.
    let entry = json!({"args": args, "cwd": cwd, "left": left, "session": session});
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(STARTS))
    {
        let _ = f.write_all(format!("{entry}\n").as_bytes());
    }
    std::thread::sleep(std::time::Duration::from_secs(600)); // sync-ok: a stand-in agent stays open
    0
}
