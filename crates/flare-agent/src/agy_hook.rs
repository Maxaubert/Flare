//! The agy status line hook (provider tabs, issue #354, rules 1466 to 1468): Flare puts its helper in front of the
//! user's own `statusLine.command` in agy's `settings.json`, so agy's quota reaches the quick view while agy runs in a
//! Flare tab, and the user's own line keeps working exactly as before.
//!
//! This is the first time Flare edits another app's settings, so every step is here, pure over paths, and tested:
//! - [`install`] wraps the user's command: `call <flare-mcp> --agy-status-line <state> 2>nul || (<original>)`
//!   (Windows) or `'<flare-mcp>' --agy-status-line '<state>' 2>/dev/null || { <original>` + newline + `}` (`sh -c`).
//!   The group keeps a compound original (`a && b`, `a; b`, `a & b`) whole behind the `||`, so the helper's exit 0
//!   skips all of it. If the program is gone, or the helper has no state file and exits 1, the shell's `||` runs the
//!   original with its stdin intact. An original that the group cannot hold (an unquoted `(` or `)` under `cmd`, a
//!   trailing `\` under `sh`) is never wrapped ([`wrappable`]). The original `statusLine` object is kept in Flare's own
//!   state file, never in agy's file.
//! - The Windows line has no double quote at all (A2, run 2026-12-11 against agy 1.5.29): agy runs the line through
//!   `cmd.exe` but first turns every `"` into `\"`, so any quoted path breaks the whole line. The two paths go in as
//!   they are when they hold no space or `cmd` special character, else in their 8.3 short form ([`cmd_path`]); with no
//!   clean form, and for an original with a `"` of its own (already broken under agy), nothing is installed.
//! - With no command of the user's (none, or `/statusline delete`), nothing is installed (assumption A4 is unverified,
//!   so the spec's fallback holds).
//! - Every other key, and the key order, stays; the file is written through a temp file and a rename (mode 0600 on
//!   Unix, as agy writes it), and only when it did not change since it was read; a file that does not parse is never
//!   touched. Before Flare's first write, the file as the user had it is copied once to `settings.json.flare-bak`
//!   (never overwritten).
//! - [`restore`] puts the original command back, only while the command is still Flare's, and keeps every other
//!   `statusLine` key as it is now (the user may have changed them through agy); then it drops the state file.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

/// The helper's flag; with a path to a `flare-mcp` program before it, it marks a command as Flare's.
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
    /// The user's command cannot be grouped safely behind `||`, or (Windows) a path has no form that stands bare in the
    /// line: nothing written (a hook of Flare's was taken out).
    NotWrappable,
    /// agy changed the file between Flare's read and its write: nothing written, the next try reads again.
    Changed,
}

/// Whether `cmd` is Flare's: the flag after one path (quoted, or a bare token with no space) whose file name starts
/// with `flare-mcp`, with or without `call`. The quoted Windows form is what Flare wrote before A2; it still reads as
/// Flare's, so install rewrites it and restore takes it out.
pub fn is_ours(cmd: &str) -> bool {
    let Some(at) = cmd.find(FLAG) else {
        return false;
    };
    let head = cmd[..at].trim_end();
    let head = head.strip_prefix("call ").unwrap_or(head).trim();
    let quoted = head.len() >= 2
        && ((head.starts_with('"') && head.ends_with('"'))
            || (head.starts_with('\'') && head.ends_with('\'')));
    let path = if quoted {
        &head[1..head.len() - 1]
    } else if !head.is_empty()
        && !head.contains(char::is_whitespace)
        && !head.contains('"')
        && !head.starts_with('\'')
    {
        // A `'` inside stays: `cmd` reads it as a plain character, and [`cmd_clean`] lets it into the line (a profile
        // such as `C:\Users\O'Brien`), so the line Flare wrote there must still read as Flare's.
        head
    } else {
        return false;
    };
    path.rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
        .starts_with("flare-mcp")
}

/// The user's command inside a Flare command (after its `||`), if any, without the group [`wrap`] puts around it. An
/// older line with no group reads as it is.
pub fn original_in(cmd: &str) -> Option<&str> {
    let at = cmd.find(FLAG)?;
    let rest = &cmd[at..];
    let k = rest.find(" || ")?;
    let tail = rest[k + 4..].trim();
    let inner = if let Some(i) = tail.strip_prefix("{ ").and_then(|t| t.strip_suffix("\n}")) {
        i
    } else if let Some(i) = tail
        .strip_prefix('(')
        .and_then(|t| t.strip_suffix(')'))
        .filter(|i| !has_bare_paren(i))
    {
        i
    } else {
        tail
    };
    Some(inner.trim()).filter(|s| !s.is_empty())
}

/// Whether `s` has a `(` or `)` outside double quotes and not escaped with `^` (what ends a `cmd` group early).
fn has_bare_paren(s: &str) -> bool {
    let mut quoted = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '^' if !quoted => {
                chars.next();
            }
            '(' | ')' if !quoted => return true,
            _ => {}
        }
    }
    false
}

/// Whether `original` can sit in the group [`wrap`] makes: under `cmd`, no `"` (agy turns each into `\"` before `cmd`
/// sees it, so such a line never worked under agy; A2), no bare `(` or `)` (one would end the group early), no line
/// break and no trailing `^` (it would swallow the closing `)`); under `sh`, no trailing `\` (it would join the
/// closing `}`). One that cannot is never wrapped.
pub fn wrappable(original: &str, windows: bool) -> bool {
    let o = original.trim();
    !o.is_empty()
        && if windows {
            !o.contains('"') && !has_bare_paren(o) && !o.contains(['\r', '\n']) && !o.ends_with('^')
        } else {
            !o.ends_with('\\')
        }
}

/// Whether `s` can stand bare in a `cmd` line that agy hands over: no whitespace, no quote and nothing `cmd` reads
/// (`& | < > ^ ( ) % !`), and none of the separators `, ; =`.
fn cmd_clean(s: &str) -> bool {
    !s.is_empty()
        && !s
            .chars()
            .any(|c| c.is_whitespace() || "\"&|<>^()%!,;=".contains(c))
}

/// The 8.3 short form of an existing path (Windows; `None` elsewhere, for a missing path, or with short names off).
#[cfg(windows)]
fn short_path(p: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let w: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `w` is a live NUL-terminated wide string; a null buffer of size 0 asks for the length.
    let need = unsafe { GetShortPathNameW(w.as_ptr(), std::ptr::null_mut(), 0) };
    if need == 0 {
        return None;
    }
    let mut out = vec![0u16; need as usize];
    // SAFETY: `out` has `need` units, the size passed.
    let got = unsafe { GetShortPathNameW(w.as_ptr(), out.as_mut_ptr(), need) };
    if got == 0 || got >= need {
        return None;
    }
    out.truncate(got as usize);
    Some(PathBuf::from(std::ffi::OsString::from_wide(&out)))
}

#[cfg(not(windows))]
fn short_path(_: &Path) -> Option<PathBuf> {
    None
}

/// `p` as it can stand in the Windows line with no quotes (A2): itself when [`cmd_clean`], else the 8.3 short form of
/// its nearest existing folder with the rest (which must be clean, the file name kept long so the marker holds)
/// appended. `None`: no clean form (short names off on that volume, say), so no hook.
pub fn cmd_path(p: &Path) -> Option<String> {
    let s = p.to_str()?;
    if cmd_clean(s) {
        return Some(s.to_string());
    }
    let mut base = p;
    let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
    while !base.exists() {
        rest.push(base.file_name()?);
        base = base.parent()?;
    }
    if base == p {
        rest.push(p.file_name()?);
        base = p.parent()?;
    }
    let mut out = short_path(base)?;
    for part in rest.iter().rev() {
        out.push(part);
    }
    let s = out.to_str()?;
    cmd_clean(s).then(|| s.to_string())
}

fn token(p: &Path, windows: bool) -> String {
    let s = p.to_string_lossy();
    if windows {
        s.into_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// The command Flare writes for `original` (check [`wrappable`] first; on Windows, pass paths from [`cmd_path`], since
/// the line has no quotes). The original is grouped, so `||` skips all of it when the helper ran it: `(..)` under
/// `cmd` (no spaces inside, or `echo` would print them), `{ ..` + newline + `}` under `sh` (the newline ends a trailing
/// `#` comment before the `}`).
pub fn wrap(exe: &Path, state: &Path, original: &str, windows: bool) -> String {
    let original = original.trim();
    if windows {
        format!(
            "call {} {FLAG} {} 2>nul || ({original})",
            token(exe, true),
            token(state, true)
        )
    } else {
        format!(
            "{} {FLAG} {} 2>/dev/null || {{ {original}\n}}",
            token(exe, false),
            token(state, false)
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
    write_if(path, text, None).map(|_| ())
}

/// The file's text now; `None` when it does not exist.
fn text_now(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        // sync-ok: the hook runs on a worker or at uninstall
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Writes `text` to `path`. Off Windows a new file is made for this user alone, so nobody else can read it even before
/// the text is all there.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut how = std::fs::OpenOptions::new(); // sync-ok: the hook runs on a worker or at uninstall
    how.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        how.mode(0o600);
    }
    how.open(path)?.write_all(text.as_bytes()) // sync-ok: the hook runs on a worker or at uninstall
}

/// Like [`write_atomic`], but when `read` is `Some(before)`, only if the file still holds `before` (`None` inside:
/// it did not exist) just before the rename. False: it changed, and nothing was written.
fn write_if(path: &Path, text: &str, read: Option<&Option<String>>) -> std::io::Result<bool> {
    let tmp = path.with_extension("json.flare-tmp");
    write_private(&tmp, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // A temp file an earlier run left keeps the mode it had.
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?; // sync-ok: the hook runs on a worker or at uninstall
    }
    if let Some(before) = read
        && text_now(path).ok().as_ref() != Some(before)
    {
        let _ = std::fs::remove_file(&tmp); // sync-ok: the hook runs on a worker or at uninstall
        return Ok(false);
    }
    std::fs::rename(&tmp, path)
        .inspect_err(|_| {
            // sync-ok: the hook runs on a worker or at uninstall
            let _ = std::fs::remove_file(&tmp); // sync-ok: the hook runs on a worker or at uninstall
        })
        .map(|()| true)
}

/// The one-time copy of agy's file as the user had it, beside it: `settings.json.flare-bak`.
pub fn backup_file(settings: &Path) -> PathBuf {
    settings.with_extension("json.flare-bak")
}

/// Copies `text` (agy's file before Flare's first write) to [`backup_file`] once; an existing copy is never replaced.
fn keep_backup(settings: &Path, text: Option<&str>) -> std::io::Result<()> {
    let bak = backup_file(settings);
    match (text, bak.exists()) {
        (Some(t), false) => write_atomic(&bak, t),
        _ => Ok(()),
    }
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
    let before = text_now(settings)?;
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
    // On Windows both paths must stand bare in the line (A2); with no clean form there is no hook.
    let paths = if windows {
        cmd_path(exe)
            .zip(cmd_path(state))
            .map(|(e, s)| (PathBuf::from(e), PathBuf::from(s)))
    } else {
        Some((exe.to_path_buf(), state.to_path_buf()))
    };
    let Some((exe_in, state_in)) = paths.filter(|_| wrappable(&original_cmd, windows)) else {
        if cmd.as_deref().is_some_and(is_ours) {
            restore(settings, state)?;
        } else {
            let _ = std::fs::remove_file(state); // sync-ok: the hook runs on a worker or at uninstall
        }
        return Ok(Outcome::NotWrappable);
    };
    let new_cmd = wrap(&exe_in, &state_in, &original_cmd, windows);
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
    if !cmd.as_deref().is_some_and(is_ours) {
        keep_backup(settings, before.as_deref())?;
    }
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
    if !write_if(settings, &pretty(&doc), Some(&before))? {
        return Ok(Outcome::Changed);
    }
    Ok(Outcome::Installed)
}

/// Puts the user's original command back (or removes `statusLine` if there was none), only if the command is still
/// Flare's. The `statusLine` object as it is now stays (other keys the user changed through agy are kept); only its
/// `command` changes. Then the state file goes. A file that does not parse is never touched; a file that changed
/// between the read and the write is left as it is ([`Outcome::Changed`]).
pub fn restore(settings: &Path, state: &Path) -> std::io::Result<Outcome> {
    let before = text_now(settings)?;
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
    // The stored original's command; with no state file (deleted), the one after `||` in the line.
    let original: Option<String> = match stored_original(state) {
        Some(o) => o.get("command").and_then(Value::as_str).map(str::to_string),
        None => original_in(&cmd).map(str::to_string),
    };
    match original {
        Some(c) => {
            if let Some(sl) = obj.get_mut("statusLine").and_then(Value::as_object_mut) {
                sl.insert("command".into(), Value::String(c));
            }
        }
        None => {
            obj.shift_remove("statusLine");
        }
    }
    if !write_if(settings, &pretty(&doc), Some(&before))? {
        return Ok(Outcome::Changed);
    }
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

    /// Issue 478: the temp file is private from the moment it is made, not only after the later chmod.
    #[cfg(unix)]
    #[test]
    fn a_new_temp_file_is_private_from_the_start() {
        use std::os::unix::fs::PermissionsExt;
        let h = Home::new("private");
        let f = h.dir.join("new.json.flare-tmp");
        write_private(&f, "{}").unwrap();
        let mode = std::fs::metadata(&f).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{}");
    }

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
        /// A clean path (no space): it stands bare in the Windows line as it is.
        fn exe(&self) -> PathBuf {
            self.dir.join("bin").join("flare-mcp.exe")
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
    "command": "powershell -NoProfile -ExecutionPolicy Bypass -File C:\\Users\\A\\statusline.ps1",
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
        assert!(cmd.starts_with("call ") && is_ours(cmd), "{cmd}");
        assert!(
            !cmd.contains('"'),
            "A2: no quote in the Windows line: {cmd}"
        );
        assert!(cmd.ends_with(
            r"|| (powershell -NoProfile -ExecutionPolicy Bypass -File C:\Users\A\statusline.ps1)"
        ));
        assert_eq!(v["zeta"], json!([1, 2]));
        assert!(
            !h.read().contains("original"),
            "the original is never kept in agy's file"
        );
        assert_eq!(
            stored_command(&h.state()).as_deref(),
            Some(r"powershell -NoProfile -ExecutionPolicy Bypass -File C:\Users\A\statusline.ps1")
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
            cmd.starts_with('\'') && cmd.ends_with("2>/dev/null || { sh ~/sl.sh\n}"),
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
        // The bare Windows form (A2), and the quoted one Flare wrote before it.
        assert!(is_ours(
            r"call C:\PROGRA~1\Flare\flare-mcp.exe --agy-status-line C:\x\s.json 2>nul || (x)"
        ));
        assert!(is_ours(r"C:\x\flare-mcp.exe --agy-status-line"));
        assert!(!is_ours(r"call C:\x\my-tool.exe --agy-status-line"));
        assert!(!is_ours(r"call C:\A B\flare-mcp.exe --agy-status-line"));
        // A `'` in a bare path (a user named O'Brien): `cmd_clean` lets it in, so it must read as Flare's.
        let obrien = Path::new(r"C:\Users\O'Brien\AppData\Local\Programs\Flare\flare-mcp.exe");
        let line = wrap(
            Path::new(&cmd_path(obrien).unwrap()),
            Path::new(r"C:\Users\O'Brien\AppData\Roaming\Flare\agy-statusline.json"),
            "node sl.js",
            true,
        );
        assert!(is_ours(&line), "{line}");
        assert_eq!(original_in(&line), Some("node sl.js"));
        assert!(!is_ours("powershell -File sl.ps1"));
        assert_eq!(
            original_in(r#"call "f" --agy-status-line "s" 2>nul || a || b"#),
            Some("a || b")
        );
        assert_eq!(original_in(r#"call "f" --agy-status-line"#), None);
    }

    /// Runs `line` through the real shell (`cmd /c` with no window, or `sh -c`) with `input` on stdin: its stdout.
    fn shell(line: &str, input: &[u8]) -> String {
        use std::io::Write;
        use std::process::{Command, Stdio};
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
            .args(["-c", line])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // A helper that never reads stdin may close it first: that write error is fine.
        let _ = child.stdin.take().unwrap().write_all(input);
        let out = child.wait_with_output().unwrap();
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
    }

    /// What agy hands to `cmd` (A2, agy 1.5.29): the line with every `"` turned into `\"`.
    fn agy_escaped(line: &str) -> String {
        line.replace('"', "\\\"")
    }

    /// A6: the `||` fallback with the program gone runs the original with its stdin intact (a real `cmd /c` / `sh -c`).
    #[test]
    fn the_fallback_runs_the_original_when_flare_is_gone() {
        let h = Home::new("fallback");
        let windows = cfg!(windows);
        let original = if windows { "sort" } else { "cat" };
        let line = wrap(&h.exe(), &h.state(), original, windows);
        assert_eq!(shell(&line, b"{\"x\":1}\n").trim(), "{\"x\":1}");
    }

    /// Compound originals (`&&`, `&`, `;`, a `#` comment) stay whole behind `||`: with the helper gone they run once
    /// with stdin; with a helper that exits 0 none of them runs (a real `cmd /c` / `sh -c`).
    #[test]
    fn a_compound_original_is_grouped() {
        let h = Home::new("compound");
        let windows = cfg!(windows);
        let originals: &[&str] = if windows {
            &["sort && echo TWO", "sort & echo TWO"]
        } else {
            &[
                "cat && echo TWO",
                "cat; echo TWO",
                "cat || true; echo TWO",
                "cat; echo TWO # note",
            ]
        };
        // A stand-in helper that prints HELPER and exits 0 without reading stdin.
        let helper = h.dir.join("bin").join(if windows {
            "flare-mcp.cmd"
        } else {
            "flare-mcp"
        });
        std::fs::create_dir_all(helper.parent().unwrap()).unwrap();
        if windows {
            std::fs::write(&helper, "@echo HELPER\r\n@exit /b 0\r\n").unwrap();
        } else {
            std::fs::write(&helper, "#!/bin/sh\necho HELPER\nexit 0\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        for o in originals {
            assert!(wrappable(o, windows), "{o}");
            let gone = wrap(&h.exe(), &h.state(), o, windows);
            assert_eq!(original_in(&gone), Some(*o), "round trip");
            assert_eq!(shell(&gone, b"IN\n"), "IN\nTWO\n", "helper gone: {o}");
            let present = wrap(&helper, &h.state(), o, windows);
            assert_eq!(
                shell(&present, b"IN\n").trim(),
                "HELPER",
                "helper present: {o}"
            );
            if windows {
                // A2: agy hands every `"` to `cmd` as `\"`; a line with none runs the same either way.
                assert!(!gone.contains('"') && !present.contains('"'), "{present}");
                assert_eq!(shell(&agy_escaped(&gone), b"IN\n"), "IN\nTWO\n");
                assert_eq!(shell(&agy_escaped(&present), b"IN\n").trim(), "HELPER");
            }
        }
        if windows {
            // The control: the quoted form Flare wrote before A2 does not run its helper once agy escaped it.
            let old = format!(
                "call \"{}\" {FLAG} \"{}\" 2>nul || (echo FALLBACK)",
                helper.display(),
                h.state().display()
            );
            assert_eq!(shell(&old, b"").trim(), "HELPER", "the old line, bare");
            assert_ne!(
                shell(&agy_escaped(&old), b"").trim(),
                "HELPER",
                "the old line, as agy hands it over"
            );
        }
    }

    #[test]
    fn what_cannot_be_grouped_is_never_wrapped() {
        assert!(!wrappable("echo (x)", true));
        assert!(!wrappable("if 1==1 (echo a) else (echo b)", true));
        // A2: agy escapes every `"`, so an original with one never worked under agy; it is left alone.
        assert!(!wrappable(
            r#"powershell -Command "& { (Get-Date) }""#,
            true
        ));
        assert!(!wrappable(r#"powershell -File "C:\A B\sl.ps1""#, true));
        assert!(wrappable(r#"sh "a b.sh""#, false));
        assert!(wrappable("echo ^(x^)", true));
        assert!(!wrappable("a\nb", true));
        assert!(!wrappable(r#"echo "open"#, true));
        assert!(!wrappable("echo a^", true));
        assert!(wrappable("(echo a) && echo b", false));
        assert!(!wrappable("echo a \\", false));
        assert!(!wrappable("  ", false));
        // An older line with no group still reads; a line whose tail is not a whole group reads as it is.
        assert_eq!(
            original_in(r#"call "f" --agy-status-line "s" 2>nul || a && b"#),
            Some("a && b")
        );
        assert_eq!(
            original_in(r#"call "f" --agy-status-line "s" 2>nul || (a) && (b)"#),
            Some("(a) && (b)")
        );
        let h = Home::new("nowrap");
        std::fs::write(
            h.settings(),
            r#"{"statusLine":{"command":"if 1==1 (echo a)"}}"#,
        )
        .unwrap();
        let before = h.read();
        assert_eq!(
            install(&h.settings(), &h.state(), &h.exe(), true).unwrap(),
            Outcome::NotWrappable
        );
        assert_eq!(h.read(), before);
        assert!(!h.state().exists() && !backup_file(&h.settings()).exists());
    }

    /// Before Flare's first write the file is copied once; a later install never replaces the copy.
    #[test]
    fn the_first_write_keeps_a_backup() {
        let h = Home::new("bak");
        std::fs::write(h.settings(), USER).unwrap();
        install(&h.settings(), &h.state(), &h.exe(), true).unwrap();
        assert_eq!(
            std::fs::read_to_string(backup_file(&h.settings())).unwrap(),
            USER
        );
        let moved = h.dir.join("staged").join("flare-mcp.exe");
        install(&h.settings(), &h.state(), &moved, true).unwrap();
        restore(&h.settings(), &h.state()).unwrap();
        std::fs::write(h.settings(), r#"{"statusLine":{"command":"node x.js"}}"#).unwrap();
        install(&h.settings(), &h.state(), &h.exe(), true).unwrap();
        assert_eq!(
            std::fs::read_to_string(backup_file(&h.settings())).unwrap(),
            USER
        );
    }

    /// Restore keeps what the user changed through agy beside the command (padding, enabled).
    #[test]
    fn restore_keeps_other_keys_changed_since() {
        let h = Home::new("keys");
        std::fs::write(h.settings(), USER).unwrap();
        install(&h.settings(), &h.state(), &h.exe(), true).unwrap();
        let mut v: Value = serde_json::from_str(&h.read()).unwrap();
        v["statusLine"]["padding"] = json!(3);
        v["statusLine"]["enabled"] = json!(false);
        std::fs::write(h.settings(), v.to_string()).unwrap();
        assert_eq!(
            restore(&h.settings(), &h.state()).unwrap(),
            Outcome::Restored
        );
        let v: Value = serde_json::from_str(&h.read()).unwrap();
        assert_eq!(v["statusLine"]["padding"], json!(3));
        assert_eq!(v["statusLine"]["enabled"], json!(false));
        assert_eq!(
            v["statusLine"]["command"],
            json!(r"powershell -NoProfile -ExecutionPolicy Bypass -File C:\Users\A\statusline.ps1")
        );
    }

    /// A file that changed between the read and the write is left as it is.
    #[test]
    fn a_file_changed_since_the_read_is_not_overwritten() {
        let h = Home::new("race");
        std::fs::write(h.settings(), "one").unwrap();
        let read = Some("one".to_string());
        std::fs::write(h.settings(), "two").unwrap();
        assert!(!write_if(&h.settings(), "mine", Some(&read)).unwrap());
        assert_eq!(h.read(), "two");
        assert!(!h.settings().with_extension("json.flare-tmp").exists());
        let read = Some("two".to_string());
        assert!(write_if(&h.settings(), "mine", Some(&read)).unwrap());
        assert_eq!(h.read(), "mine");
    }

    /// A2: Flare's line from before A2 (quoted paths) is Flare's: install rewrites it with no quotes and keeps the
    /// stored original; an original with a `"` of its own is never wrapped, and the user's file stays as it was.
    #[test]
    fn the_quoted_line_from_before_a2_is_rewritten_and_quoted_originals_are_left_alone() {
        let h = Home::new("a2");
        let old = format!(
            r#"call "{}" {FLAG} "{}" 2>nul || (node sl.js)"#,
            h.exe().display(),
            h.state().display()
        );
        std::fs::write(
            h.settings(),
            json!({"statusLine": {"command": old, "padding": 2}}).to_string(),
        )
        .unwrap();
        assert!(is_ours(&old));
        assert_eq!(
            install(&h.settings(), &h.state(), &h.exe(), true).unwrap(),
            Outcome::Installed
        );
        let v: Value = serde_json::from_str(&h.read()).unwrap();
        let cmd = v["statusLine"]["command"].as_str().unwrap();
        assert!(!cmd.contains('"') && is_ours(cmd), "{cmd}");
        assert!(cmd.ends_with("|| (node sl.js)"), "{cmd}");
        assert_eq!(stored_command(&h.state()).as_deref(), Some("node sl.js"));
        restore(&h.settings(), &h.state()).unwrap();
        let v: Value = serde_json::from_str(&h.read()).unwrap();
        assert_eq!(
            v["statusLine"],
            json!({"command": "node sl.js", "padding": 2})
        );

        let quoted = r#"{"statusLine":{"command":"powershell -File \"C:\\A B\\sl.ps1\""}}"#;
        std::fs::write(h.settings(), quoted).unwrap();
        assert_eq!(
            install(&h.settings(), &h.state(), &h.exe(), true).unwrap(),
            Outcome::NotWrappable
        );
        assert_eq!(h.read(), quoted);
        assert!(!h.state().exists());
    }

    /// A2: a path with a space and no 8.3 form to stand in for it (here a folder that does not exist yet, so it has
    /// none) means no hook; the user's file stays as it was.
    #[test]
    fn a_path_with_no_clean_form_installs_nothing() {
        let h = Home::new("noclean");
        std::fs::write(h.settings(), USER).unwrap();
        let exe = h.dir.join("not here").join("flare-mcp.exe");
        assert_eq!(cmd_path(&exe), None);
        assert_eq!(
            install(&h.settings(), &h.state(), &exe, true).unwrap(),
            Outcome::NotWrappable
        );
        assert_eq!(h.read(), USER);
        assert!(!h.state().exists() && !backup_file(&h.settings()).exists());
        // A clean path stands as it is; a `cmd` character or a separator does not.
        assert_eq!(
            cmd_path(Path::new(r"C:\Flare\flare-mcp.exe")).as_deref(),
            Some(r"C:\Flare\flare-mcp.exe")
        );
        for bad in [
            "a&b", "a(b)", "a%b", "a!b", "a^b", "a,b", "a;b", "a=b", "a b",
        ] {
            assert!(!cmd_clean(bad), "{bad}");
        }
        // The pre-A2 install with that path in place is taken out.
        let ours = wrap(&h.exe(), &h.state(), "node x.js", true);
        std::fs::write(
            h.settings(),
            json!({"statusLine": {"command": ours}}).to_string(),
        )
        .unwrap();
        assert_eq!(
            install(&h.settings(), &h.state(), &exe, true).unwrap(),
            Outcome::NotWrappable
        );
        let v: Value = serde_json::from_str(&h.read()).unwrap();
        assert_eq!(v["statusLine"]["command"], json!("node x.js"));
    }

    /// A2: a Flare and a profile in folders with a space go into the line in their 8.3 short form (the file names
    /// kept), and the line runs the helper under a real `cmd /c`, bare and as agy hands it over. Skipped when the
    /// volume has 8.3 names off.
    #[cfg(windows)]
    #[test]
    fn folders_with_a_space_go_in_as_short_paths() {
        let h = Home::new("short");
        let bin = h.dir.join("Flare App");
        let prof = h.dir.join("My Profile");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&prof).unwrap();
        let helper = bin.join("flare-mcp.cmd");
        std::fs::write(&helper, "@echo HELPER\r\n@exit /b 0\r\n").unwrap();
        let state = state_file(&prof);
        match short_path(&bin) {
            Some(s) if cmd_clean(&s.to_string_lossy()) => {}
            _ => {
                eprintln!("8.3 names are off on this volume: skipped");
                return;
            }
        }
        let exe_in = cmd_path(&helper).expect("a short form");
        let state_in = cmd_path(&state).expect("a short form for a file not written yet");
        assert!(
            exe_in.ends_with(r"\flare-mcp.cmd") && cmd_clean(&exe_in),
            "{exe_in}"
        );
        assert!(
            state_in.ends_with(r"\agy-statusline.json") && cmd_clean(&state_in),
            "{state_in}"
        );
        std::fs::write(h.settings(), USER).unwrap();
        assert_eq!(
            install(&h.settings(), &state, &helper, true).unwrap(),
            Outcome::Installed
        );
        let v: Value = serde_json::from_str(&h.read()).unwrap();
        let cmd = v["statusLine"]["command"].as_str().unwrap().to_string();
        assert!(!cmd.contains('"') && is_ours(&cmd), "{cmd}");
        assert!(cmd.contains(&exe_in) && cmd.contains(&state_in), "{cmd}");
        assert_eq!(shell(&cmd, b"IN\n").trim(), "HELPER");
        assert_eq!(shell(&agy_escaped(&cmd), b"IN\n").trim(), "HELPER");
        // Twice is still a no-op.
        assert_eq!(
            install(&h.settings(), &state, &helper, true).unwrap(),
            Outcome::Unchanged
        );
        restore(&h.settings(), &state).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&h.read()).unwrap(),
            serde_json::from_str::<Value>(USER).unwrap()
        );
    }
}
