//! The agy status line hook (provider tabs, issue #354, rules 1466 to 1468): Flare puts its helper in front of the
//! user's own `statusLine.command` in agy's `settings.json`, so agy's quota reaches the quick view while agy runs in a
//! Flare tab, and the user's own line keeps working exactly as before.
//!
//! This is the first time Flare edits another app's settings, so every step is here, pure over paths, and tested:
//! - [`install`] wraps the user's command: `call "<flare-mcp>" --agy-status-line "<state>" 2>nul || <original>`
//!   (Windows; `call` keeps every quote under `cmd /c`, assumption A6) or `'<flare-mcp>' --agy-status-line '<state>'
//!   2>/dev/null || <original>` (`sh -c`). If the program is gone, the shell's `||` runs the original with its stdin
//!   intact. The original `statusLine` object is kept in Flare's own state file, never in agy's file.
//! - With no command of the user's (none, or `/statusline delete`), nothing is installed (assumption A4 is unverified,
//!   so the spec's fallback holds).
//! - Every other key, and the key order, stays; the file is written through a temp file and a rename (mode 0600 on
//!   Unix, as agy writes it); a file that does not parse is never touched.
//! - [`restore`] puts the original back exactly, only while the command is still Flare's, then drops the state file.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

/// The helper's flag; with a quoted `flare-mcp` path before it, it marks a command as Flare's.
pub const FLAG: &str = "--agy-status-line";

/// What [`install`] or [`restore`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The hook was written (or rewritten for a moved program).
    Installed,
    /// The hook is there and up to date.
    Unchanged,
    /// The user has no status line command: nothing to wrap, nothing written.
    NoOriginal,
    /// agy's folder does not exist: Flare never creates it.
    NoAgy,
    /// `settings.json` does not parse: never touched.
    Unreadable,
    /// The original was put back.
    Restored,
    /// Nothing of Flare's was there.
    NotOurs,
}

/// Whether `cmd` is Flare's: the flag after a quoted path to a `flare-mcp` program, with or without `call`.
pub fn is_ours(cmd: &str) -> bool {
    let Some(at) = cmd.find(FLAG) else {
        return false;
    };
    let head = cmd[..at].trim_end();
    let head = head.strip_prefix("call ").unwrap_or(head).trim();
    (head.starts_with('"') || head.starts_with('\''))
        && head.to_ascii_lowercase().contains("flare-mcp")
}

/// The user's command inside a Flare command (after its `||`), if any.
pub fn original_in(cmd: &str) -> Option<&str> {
    let at = cmd.find(FLAG)?;
    let rest = &cmd[at..];
    let k = rest.find(" || ")?;
    Some(rest[k + 4..].trim()).filter(|s| !s.is_empty())
}

fn quote(p: &Path, windows: bool) -> String {
    let s = p.to_string_lossy();
    if windows {
        format!("\"{s}\"")
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// The command Flare writes for `original`.
pub fn wrap(exe: &Path, state: &Path, original: &str, windows: bool) -> String {
    if windows {
        format!(
            "call {} {FLAG} {} 2>nul || {original}",
            quote(exe, true),
            quote(state, true)
        )
    } else {
        format!(
            "{} {FLAG} {} 2>/dev/null || {original}",
            quote(exe, false),
            quote(state, false)
        )
    }
}

fn read_json(p: &Path) -> Result<Option<Value>, ()> {
    match std::fs::read_to_string(p) {
        // sync-ok: the hook runs on a worker or at uninstall
        Ok(t) => serde_json::from_str::<Value>(&t)
            .ok()
            .filter(Value::is_object)
            .map(Some)
            .ok_or(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// Writes `text` to `path` through a temp file beside it and a rename; mode 0600 on Unix.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("json.flare-tmp");
    std::fs::write(&tmp, text)?; // sync-ok: the hook runs on a worker or at uninstall
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?; // sync-ok: the hook runs on a worker or at uninstall
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        // sync-ok: the hook runs on a worker or at uninstall
        let _ = std::fs::remove_file(&tmp); // sync-ok: the hook runs on a worker or at uninstall
    })
}

fn pretty(v: &Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

/// The original `statusLine` kept in Flare's state file, if any (`Some(Value::Null)`: there was none).
pub fn stored_original(state: &Path) -> Option<Value> {
    read_json(state).ok()??.get("original").cloned()
}

/// The user's original command kept in the state file (what the helper runs).
pub fn stored_command(state: &Path) -> Option<String> {
    stored_original(state)?
        .get("command")?
        .as_str()
        .map(str::to_string)
        .filter(|s| !s.trim().is_empty())
}

/// Installs or refreshes the hook in `settings` (agy's file), keeping the original in `state` (Flare's file).
pub fn install(
    settings: &Path,
    state: &Path,
    exe: &Path,
    windows: bool,
) -> std::io::Result<Outcome> {
    if !settings.parent().is_some_and(Path::is_dir) {
        return Ok(Outcome::NoAgy);
    }
    let Ok(doc) = read_json(settings) else {
        return Ok(Outcome::Unreadable);
    };
    let mut doc = doc.unwrap_or_else(|| Value::Object(Map::new()));
    let Some(obj) = doc.as_object_mut() else {
        return Ok(Outcome::Unreadable);
    };
    let current = obj.get("statusLine").cloned();
    let cmd = current
        .as_ref()
        .and_then(|s| s.get("command"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let original_cmd = match &cmd {
        Some(c) if is_ours(c) => {
            match stored_command(state).or_else(|| original_in(c).map(str::to_string)) {
                Some(o) => o,
                // Flare's line with no original after it: nothing of the user's to keep.
                None => return restore(settings, state),
            }
        }
        Some(c) if !c.trim().is_empty() => c.clone(),
        _ => {
            let _ = std::fs::remove_file(state); // sync-ok: the hook runs on a worker or at uninstall
            return Ok(Outcome::NoOriginal);
        }
    };
    let new_cmd = wrap(exe, state, &original_cmd, windows);
    if cmd.as_deref() == Some(new_cmd.as_str()) && stored_original(state).is_some() {
        return Ok(Outcome::Unchanged);
    }
    // The original object: the stored one when the line is already Flare's (a moved program), else the current one.
    let original = match (&cmd, stored_original(state)) {
        (Some(c), Some(o)) if is_ours(c) => o,
        (Some(c), None) if is_ours(c) => {
            let mut o = current.clone().unwrap_or_else(|| json!({}));
            o["command"] = Value::String(original_cmd.clone());
            o
        }
        _ => current.clone().unwrap_or(Value::Null),
    };
    if let Some(parent) = state.parent() {
        std::fs::create_dir_all(parent)?; // sync-ok: the hook runs on a worker or at uninstall
    }
    write_atomic(
        state,
        &pretty(&json!({"original": original, "installed_command": new_cmd})),
    )?;
    let sl = obj
        .entry("statusLine")
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(sl) = sl.as_object_mut() {
        sl.insert("command".into(), Value::String(new_cmd));
    }
    write_atomic(settings, &pretty(&doc))?;
    Ok(Outcome::Installed)
}

/// Puts the user's original `statusLine` back (or removes it if there was none), only if the command is still
/// Flare's; then drops the state file. A file that does not parse is never touched.
pub fn restore(settings: &Path, state: &Path) -> std::io::Result<Outcome> {
    let Ok(Some(mut doc)) = read_json(settings) else {
        let _ = std::fs::remove_file(state); // sync-ok: the hook runs on a worker or at uninstall
        return Ok(if settings.is_file() {
            Outcome::Unreadable
        } else {
            Outcome::NotOurs
        });
    };
    let Some(obj) = doc.as_object_mut() else {
        return Ok(Outcome::Unreadable);
    };
    let cmd = obj
        .get("statusLine")
        .and_then(|s| s.get("command"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let Some(cmd) = cmd.filter(|c| is_ours(c)) else {
        let _ = std::fs::remove_file(state); // sync-ok: the hook runs on a worker or at uninstall
        return Ok(Outcome::NotOurs);
    };
    let original = stored_original(state).unwrap_or_else(|| {
        // No state file (deleted): the original command after `||`, in the line's own object.
        let mut o = obj.get("statusLine").cloned().unwrap_or_else(|| json!({}));
        match original_in(&cmd) {
            Some(c) => o["command"] = Value::String(c.to_string()),
            None => o = Value::Null,
        }
        o
    });
    if original.is_null() {
        obj.shift_remove("statusLine");
    } else {
        obj.insert("statusLine".into(), original);
    }
    write_atomic(settings, &pretty(&doc))?;
    let _ = std::fs::remove_file(state); // sync-ok: the hook runs on a worker or at uninstall
    Ok(Outcome::Restored)
}

/// Flare's state file in a profile folder.
pub fn state_file(profile: &Path) -> PathBuf {
    profile.join("agy-statusline.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home {
        dir: PathBuf,
    }

    impl Home {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("flare-agy-hook-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("agy")).unwrap();
            std::fs::create_dir_all(dir.join("flare")).unwrap();
            Self { dir }
        }
        fn settings(&self) -> PathBuf {
            self.dir.join("agy").join("settings.json")
        }
        fn state(&self) -> PathBuf {
            state_file(&self.dir.join("flare"))
        }
        fn exe(&self) -> PathBuf {
            self.dir.join("A B").join("flare-mcp.exe")
        }
        fn read(&self) -> String {
            std::fs::read_to_string(self.settings()).unwrap()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    const USER: &str = r#"{
  "theme": "dark",
  "statusLine": {
    "type": "command",
    "command": "powershell -NoProfile -File \"C:\\Users\\A B\\statusline.ps1\"",
    "padding": 1
  },
  "zeta": [1, 2]
}"#;

    /// Rule 1466: every other key and the order stay; the original goes to Flare's file only.
    #[test]
    fn install_wraps_and_keeps_every_other_key_in_order() {
        let h = Home::new("wrap");
        std::fs::write(h.settings(), USER).unwrap();
        assert_eq!(
            install(&h.settings(), &h.state(), &h.exe(), true).unwrap(),
            Outcome::Installed
        );
        let v: Value = serde_json::from_str(&h.read()).unwrap();
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["theme", "statusLine", "zeta"]);
        let sl = v["statusLine"].as_object().unwrap();
        assert_eq!(
            sl.keys().collect::<Vec<_>>(),
            ["type", "command", "padding"]
        );
        let cmd = sl["command"].as_str().unwrap();
        assert!(cmd.starts_with("call \"") && is_ours(cmd), "{cmd}");
        assert!(cmd.ends_with(r#"|| powershell -NoProfile -File "C:\Users\A B\statusline.ps1""#));
        assert_eq!(v["zeta"], json!([1, 2]));
        assert!(
            !h.read().contains("original"),
            "the original is never kept in agy's file"
        );
        assert_eq!(
            stored_command(&h.state()).as_deref(),
            Some(r#"powershell -NoProfile -File "C:\Users\A B\statusline.ps1""#)
        );
        // Twice is a no-op.
        let before = h.read();
        assert_eq!(
            install(&h.settings(), &h.state(), &h.exe(), true).unwrap(),
            Outcome::Unchanged
        );
        assert_eq!(h.read(), before);
        // Rule 1468: restore puts the exact original back.
        assert_eq!(
            restore(&h.settings(), &h.state()).unwrap(),
            Outcome::Restored
        );
        let back: Value = serde_json::from_str(&h.read()).unwrap();
        assert_eq!(back, serde_json::from_str::<Value>(USER).unwrap());
        assert!(!h.state().exists());
        assert_eq!(
            restore(&h.settings(), &h.state()).unwrap(),
            Outcome::NotOurs
        );
    }

    #[test]
    fn no_original_no_folder_and_a_broken_file() {
        let h = Home::new("none");
        // A4 fallback: no command of the user's, nothing written.
        assert_eq!(
            install(&h.settings(), &h.state(), &h.exe(), true).unwrap(),
            Outcome::NoOriginal
        );
        assert!(!h.settings().exists());
        std::fs::write(h.settings(), r#"{"theme":"x","statusLine":{"command":""}}"#).unwrap();
        assert_eq!(
            install(&h.settings(), &h.state(), &h.exe(), true).unwrap(),
            Outcome::NoOriginal
        );
        // A file that does not parse is never touched.
        std::fs::write(h.settings(), "{ broken").unwrap();
        assert_eq!(
            install(&h.settings(), &h.state(), &h.exe(), true).unwrap(),
            Outcome::Unreadable
        );
        assert_eq!(h.read(), "{ broken");
        assert_eq!(
            restore(&h.settings(), &h.state()).unwrap(),
            Outcome::Unreadable
        );
        assert_eq!(h.read(), "{ broken");
        // Flare never creates agy's folder.
        let gone = h.dir.join("nope").join("settings.json");
        assert_eq!(
            install(&gone, &h.state(), &h.exe(), true).unwrap(),
            Outcome::NoAgy
        );
        assert!(!gone.parent().unwrap().exists());
    }

    #[test]
    fn enabled_false_is_kept_and_restored() {
        let h = Home::new("off");
        let user =
            r#"{"statusLine":{"command":"sh ~/sl.sh","enabled":false,"stack_with_default":true}}"#;
        std::fs::write(h.settings(), user).unwrap();
        install(&h.settings(), &h.state(), &h.exe(), false).unwrap();
        let v: Value = serde_json::from_str(&h.read()).unwrap();
        assert_eq!(v["statusLine"]["enabled"], json!(false));
        assert_eq!(v["statusLine"]["stack_with_default"], json!(true));
        let cmd = v["statusLine"]["command"].as_str().unwrap();
        assert!(
            cmd.starts_with('\'') && cmd.ends_with("2>/dev/null || sh ~/sl.sh"),
            "{cmd}"
        );
        restore(&h.settings(), &h.state()).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&h.read()).unwrap(),
            serde_json::from_str::<Value>(user).unwrap()
        );
    }

    /// The program moves on update: only the path changes. The user changes the line: it is wrapped again.
    #[test]
    fn a_moved_program_and_a_changed_line() {
        let h = Home::new("move");
        std::fs::write(h.settings(), USER).unwrap();
        install(&h.settings(), &h.state(), &h.exe(), true).unwrap();
        let moved = h.dir.join("staged").join("flare-mcp.exe");
        assert_eq!(
            install(&h.settings(), &h.state(), &moved, true).unwrap(),
            Outcome::Installed
        );
        let cmd = serde_json::from_str::<Value>(&h.read()).unwrap()["statusLine"]["command"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            cmd.contains("staged") && cmd.matches(" || ").count() == 1,
            "{cmd}"
        );
        // The user puts a new line in.
        let mut v: Value = serde_json::from_str(&h.read()).unwrap();
        v["statusLine"]["command"] = json!("node sl.js");
        std::fs::write(h.settings(), v.to_string()).unwrap();
        install(&h.settings(), &h.state(), &moved, true).unwrap();
        assert_eq!(stored_command(&h.state()).as_deref(), Some("node sl.js"));
        restore(&h.settings(), &h.state()).unwrap();
        let v: Value = serde_json::from_str(&h.read()).unwrap();
        assert_eq!(v["statusLine"]["command"], json!("node sl.js"));
        assert_eq!(v["statusLine"]["padding"], json!(1));
        // `/statusline delete` after an install: restore removes nothing of the user's.
        std::fs::write(h.settings(), r#"{"theme":"x"}"#).unwrap();
        assert_eq!(
            install(&h.settings(), &h.state(), &moved, true).unwrap(),
            Outcome::NoOriginal
        );
        assert_eq!(h.read(), r#"{"theme":"x"}"#);
    }

    /// A lost state file: restore still finds the original after `||`.
    #[test]
    fn restore_without_the_state_file() {
        let h = Home::new("lost");
        std::fs::write(h.settings(), USER).unwrap();
        install(&h.settings(), &h.state(), &h.exe(), true).unwrap();
        std::fs::remove_file(h.state()).unwrap();
        restore(&h.settings(), &h.state()).unwrap();
        let v: Value = serde_json::from_str(&h.read()).unwrap();
        assert_eq!(v, serde_json::from_str::<Value>(USER).unwrap());
    }

    #[test]
    fn the_marker() {
        assert!(is_ours(
            r#"call "C:\A B\flare-mcp.exe" --agy-status-line "s" 2>nul || x"#
        ));
        assert!(is_ours(r#""C:\x\flare-mcp.exe" --agy-status-line"#));
        assert!(is_ours(
            "'/Applications/Flare.app/flare-mcp' --agy-status-line '/s' 2>/dev/null || x"
        ));
        assert!(!is_ours("my-script --agy-status-line"));
        assert!(!is_ours("powershell -File sl.ps1"));
        assert_eq!(
            original_in(r#"call "f" --agy-status-line "s" 2>nul || a || b"#),
            Some("a || b")
        );
        assert_eq!(original_in(r#"call "f" --agy-status-line"#), None);
    }

    /// A6: the `||` fallback with the program gone runs the original with its stdin intact (a real `cmd /c` / `sh -c`).
    #[test]
    fn the_fallback_runs_the_original_when_flare_is_gone() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let h = Home::new("fallback");
        let windows = cfg!(windows);
        let original = if windows { "findstr \"^\"" } else { "cat" };
        let line = wrap(&h.exe(), &h.state(), original, windows);
        #[cfg(windows)]
        let mut child = {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            Command::new("cmd")
                .raw_arg(format!("/c {line}"))
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        };
        #[cfg(not(windows))]
        let mut child = Command::new("sh")
            .args(["-c", &line])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"{\"x\":1}\n")
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "{\"x\":1}");
    }
}
