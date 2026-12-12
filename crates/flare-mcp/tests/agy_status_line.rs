//! The line Flare writes into agy's `statusLine.command` (`flare_agent::agy_hook::wrap`), run through the real shell
//! (`cmd /c` with no window, or `sh -c`) against this real `flare-mcp` binary (provider tabs, issue #354, rule 1467).
//! No `FLARE_*` variable reaches the helper, so it never talks to a Flare.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use flare_agent::agy_hook::{cmd_path, wrap};

const VARS: &[&str] = &[
    "FLARE_TAB_TOKEN",
    "FLARE_CTL_PID",
    "FLARE_CTL_PIPE",
    "FLARE_MCP_EXE",
];

fn shell(line: &str, input: &[u8]) -> String {
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut c = Command::new("cmd");
        c.raw_arg(format!("/c {line}"))
            .creation_flags(CREATE_NO_WINDOW);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.args(["-c", line]);
        c
    };
    for v in VARS {
        cmd.env_remove(v);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn() // sync-ok: test
        .unwrap();
    // A helper with no state exits before it reads stdin: a write error then is fine.
    let _ = child.stdin.take().unwrap().write_all(input);
    let out = child.wait_with_output().unwrap(); // sync-ok: test
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("flare-mcp-agy-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn state_with(dir: &Path, original: &str) -> PathBuf {
    let s = dir.join("agy-statusline.json");
    let v = serde_json::json!({"original": {"command": original}, "installed_command": "x"});
    std::fs::write(&s, v.to_string()).unwrap();
    s
}

/// What agy hands to `cmd` (A2, agy 1.5.29): every `"` turned into `\"`. The Windows line has none, so it runs the same.
fn as_agy_runs_it(line: &str) -> String {
    if cfg!(windows) {
        line.replace('"', "\\\"")
    } else {
        line.to_string()
    }
}

/// A compound original runs once, with its stdin, whether the helper runs it (state file there), the helper finds no
/// state file (exit 1, the line's own group runs it), or the helper is gone; on Windows also as agy hands the line over
/// (A2).
#[test]
fn the_real_helper_runs_a_compound_original_once() {
    let windows = cfg!(windows);
    let original = if windows {
        "sort && echo TWO"
    } else {
        "cat && echo TWO"
    };
    let dir = temp("compound");
    let exe = Path::new(env!("CARGO_BIN_EXE_flare-mcp"));
    let state = state_with(&dir, original);
    let input = b"{\"quota\":{}}\n";
    let want = "{\"quota\":{}}\nTWO\n";
    let line = wrap(exe, &state, original, windows);
    assert!(!windows || !line.contains('"'), "A2: {line}");
    assert_eq!(shell(&line, input), want, "helper with its state");
    assert_eq!(
        shell(&as_agy_runs_it(&line), input),
        want,
        "helper with its state, as agy runs it"
    );
    let missing = dir.join("none.json");
    assert_eq!(
        shell(&wrap(exe, &missing, original, windows), input),
        want,
        "helper with no state file"
    );
    let gone = dir.join("gone").join("flare-mcp.exe");
    assert_eq!(
        shell(&wrap(&gone, &state, original, windows), input),
        want,
        "helper gone"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A2: a state file in a folder with a space goes in as its 8.3 short form, and the real helper reads it there.
/// Skipped where the volume has 8.3 names off (or off Windows, where the `sh` form quotes the path).
#[test]
fn a_state_in_a_folder_with_a_space_reaches_the_helper() {
    if !cfg!(windows) {
        return;
    }
    let dir = temp("short").join("My Profile");
    std::fs::create_dir_all(&dir).unwrap();
    let original = "sort && echo TWO";
    let state = state_with(&dir, original);
    let Some(state_in) = cmd_path(&state) else {
        eprintln!("8.3 names are off on this volume: skipped");
        return;
    };
    let exe = Path::new(env!("CARGO_BIN_EXE_flare-mcp"));
    let exe_in = cmd_path(exe).expect("the test binary's path has a clean form");
    let line = wrap(Path::new(&exe_in), Path::new(&state_in), original, true);
    assert!(
        !line.contains('"') && !line.contains("My Profile"),
        "{line}"
    );
    let input = b"{\"quota\":{}}\n";
    assert_eq!(
        shell(&as_agy_runs_it(&line), input),
        "{\"quota\":{}}\nTWO\n"
    );
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}
