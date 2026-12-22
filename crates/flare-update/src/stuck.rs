//! Stuck runs of an old build (#397). After an update, a file of the old build in `current\` was renamed aside to
//! `<name>.old`. A process that still runs from it holds the file open, so the `.old` cleanup cannot delete it. Seen
//! 2026-12-13: `flare-mcp --status-line` runs that Claude Code froze while starting them (one suspended thread, no
//! parent left) stayed alive for days.
//!
//! At start, before the `.old` cleanup, [`end_stuck`] ends only processes that match all of these:
//! - their image is exactly one of the listed `.old` files (full path, case ignored), and
//! - that file is not the main exe's `.old` (a still open window of the old build, in another profile, runs from it),
//!   nor the console host's (programs of a tab may still run in it, which this does not look for; rule 1821), and
//! - their parent is gone (an orphan). A live `flare-mcp` that an agent of an old window still talks to has a parent.
//!
//! Every other process is never touched. macOS: does nothing (a bundle aside is not locked by a run).

use std::path::{Path, PathBuf};

/// Pure: is `name` (a file name) an aside of the old build: `<x>.old` or `<x>.old<n>`?
pub fn is_old_aside(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(i) = lower.rfind(".old") else {
        return false;
    };
    i > 0 && lower[i + 4..].bytes().all(|b| b.is_ascii_digit())
}

/// Pure: the name an aside had before it was put aside (`flare-mcp.exe.old1` gives `flare-mcp.exe`).
fn before_aside(name: &str) -> &str {
    name.to_ascii_lowercase()
        .rfind(".old")
        .map_or(name, |i| &name[..i])
}

/// Pure: which of `left` (names in `current\`, as `install.json` lists them) may have stuck runs ended: the `.old`
/// asides, except the main exe's and the console host's.
pub fn candidates(left: &[String], exe_name: &str) -> Vec<String> {
    left.iter()
        .filter(|n| {
            let file = Path::new(n.as_str())
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            let was = before_aside(&file);
            is_old_aside(&file)
                && !was.eq_ignore_ascii_case(exe_name)
                && !was.eq_ignore_ascii_case("OpenConsole.exe")
        })
        .cloned()
        .collect()
}

/// Pure: one path in the form both sides are compared in: no `\\?\` prefix, `/` as `\`, lower case.
fn compare_form(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.to_lowercase()
}

/// A path in [`compare_form`], resolved first when it exists (a short `ADMIN~1` folder name becomes the long one).
fn normal(p: &Path) -> String {
    // sync-ok: at start, under the install's lock; resolves a few paths
    let resolved = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    compare_form(&resolved)
}

/// Ends the orphaned processes whose image is one of `files` (see the module text), and waits up to 2 s in all for
/// them to end, so their files can be deleted right after. Returns how many were ended.
pub fn end_stuck(files: &[PathBuf]) -> usize {
    let wanted: Vec<String> = files
        .iter()
        .filter(|f| f.is_file())
        .map(|f| normal(f))
        .collect();
    if wanted.is_empty() {
        return 0;
    }
    imp::end_matching(&|image| is_wanted(&wanted, image))
}

/// Is the process image `image` one of `wanted` (in [`normal`] form)? The image of every process is checked, so a
/// path is only resolved on disk (which can hang on a lost network share) when its file name already matches.
fn is_wanted(wanted: &[String], image: &str) -> bool {
    let plain = compare_form(Path::new(image));
    if wanted.contains(&plain) {
        return true;
    }
    let name = plain.rsplit('\\').next().unwrap_or_default();
    wanted.iter().any(|w| w.rsplit('\\').next() == Some(name))
        && wanted.contains(&normal(Path::new(image)))
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{
        CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
        WaitForSingleObject,
    };

    /// (pid, parent pid) for every process.
    fn rows() -> Vec<(u32, u32)> {
        // SAFETY: plain values in; an invalid handle is checked.
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return Vec::new();
        }
        let mut out = Vec::new();
        // SAFETY: PROCESSENTRY32W is plain data; zero is valid before dwSize is set.
        let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: `snap` is a live snapshot handle and `e` has its size set.
        let mut ok = unsafe { Process32FirstW(snap, &mut e) } != 0;
        while ok {
            out.push((e.th32ProcessID, e.th32ParentProcessID));
            // SAFETY: as above.
            ok = unsafe { Process32NextW(snap, &mut e) } != 0;
        }
        // SAFETY: `snap` is closed once.
        unsafe { CloseHandle(snap) };
        out
    }

    /// The creation time of the process behind `h`, None when it cannot be read.
    fn created(h: HANDLE) -> Option<u64> {
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut cr, mut ex, mut kr, mut us) = (zero, zero, zero, zero);
        // SAFETY: `h` is a live handle; the four out structs are live.
        let ok = unsafe { GetProcessTimes(h, &mut cr, &mut ex, &mut kr, &mut us) } != 0;
        ok.then(|| (u64::from(cr.dwHighDateTime) << 32) | u64::from(cr.dwLowDateTime))
    }

    /// The full image path of the process behind `h`.
    fn image(h: HANDLE) -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` holds `len` units and `len` is updated to the count written.
        let ok = unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) } != 0;
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }

    /// Is the parent `ppid` of a process made at `child_created` still alive? A pid that was used again by a
    /// newer process is not the parent.
    fn parent_alive(ppid: u32, child_created: Option<u64>) -> bool {
        if ppid == 0 {
            return false;
        }
        // SAFETY: plain values in; a null handle means failure and is checked.
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, ppid) };
        if h.is_null() {
            // Gone, or not ours to open: only a parent seen to be gone counts as gone.
            return std::io::Error::last_os_error().raw_os_error() != Some(87);
        }
        let p = created(h);
        // An ended process can still be opened while some handle to it is open: its exit code says it ended.
        let mut code = 0u32;
        // SAFETY: `h` is live and `code` is a live out value.
        let ended = unsafe { GetExitCodeProcess(h, &mut code) } != 0 && code != STILL_ACTIVE as u32;
        // SAFETY: `h` is ours and closed once.
        unsafe { CloseHandle(h) };
        if ended {
            return false;
        }
        match (p, child_created) {
            (Some(p), Some(c)) => p <= c,
            _ => true,
        }
    }

    pub(super) fn end_matching(wanted: &dyn Fn(&str) -> bool) -> usize {
        let me = std::process::id();
        let mut ended: Vec<HANDLE> = Vec::new();
        for (pid, ppid) in rows() {
            if pid == me || pid == 0 {
                continue;
            }
            // Every process is looked at with read access only: terminate access is asked of a match alone.
            // SAFETY: plain values in; a null handle means failure and is checked.
            let q = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if q.is_null() {
                continue;
            }
            let born = created(q);
            let hit = born.is_some()
                && image(q).is_some_and(|img| wanted(&img))
                && !parent_alive(ppid, born);
            // SAFETY: `q` is ours and closed once.
            unsafe { CloseHandle(q) };
            if !hit {
                continue;
            }
            // SAFETY: as above.
            let h = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
                    0,
                    pid,
                )
            };
            if h.is_null() {
                continue;
            }
            // The same process as checked: a pid used again in between has a later creation time. One handle for
            // this check, the end and the wait.
            let same = created(h) == born && image(h).is_some_and(|img| wanted(&img));
            // SAFETY: `h` is a live handle with terminate access.
            if same && unsafe { TerminateProcess(h, 1) } != 0 {
                log::warn!("ended stuck process {pid} of an old build (#397)");
                ended.push(h);
            } else {
                // SAFETY: `h` is ours and closed once.
                unsafe { CloseHandle(h) };
            }
        }
        // A file stays locked until its process is really gone: wait for all of them, but 2 s at most in all.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        for &h in &ended {
            let left = until.saturating_duration_since(std::time::Instant::now());
            // SAFETY: `h` is live with synchronize access, closed once after the wait.
            unsafe {
                WaitForSingleObject(h, left.as_millis() as u32);
                CloseHandle(h);
            }
        }
        ended.len()
    }
}

#[cfg(not(windows))]
mod imp {
    pub(super) fn end_matching(_wanted: &dyn Fn(&str) -> bool) -> usize {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_asides_count() {
        assert!(is_old_aside("flare-mcp.exe.old"));
        assert!(is_old_aside("flare-mcp.exe.old1"));
        assert!(is_old_aside("flare-mcp.exe.OLD12"));
        assert!(!is_old_aside("flare-mcp.exe"));
        assert!(!is_old_aside("flare-mcp.exe.bad"));
        assert!(!is_old_aside("flare-mcp.exe.older"));
        assert!(!is_old_aside(".old"));
        assert!(!is_old_aside("x.old.exe"));
    }

    #[test]
    fn the_main_exe_and_other_names_are_never_candidates() {
        let left: Vec<String> = [
            "FlareStable.exe.old",
            "flarestable.exe.old1",
            "flare-mcp.exe.old",
            "flare-mcp.exe.old2",
            "flare-mcp.exe.bad",
            "OpenConsole.exe.old",
            "openconsole.exe.old1",
            "claude-plugin\\hooks.json.old",
            "busy",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            candidates(&left, "FlareStable.exe"),
            vec![
                "flare-mcp.exe.old".to_string(),
                "flare-mcp.exe.old2".to_string(),
                "claude-plugin\\hooks.json.old".to_string(),
            ]
        );
    }

    #[test]
    fn paths_compare_without_prefix_or_case() {
        assert_eq!(
            compare_form(Path::new(r"\\?\C:\Users\A\Current\X.EXE.old")),
            compare_form(Path::new("c:/users/a/current/x.exe.OLD"))
        );
    }

    #[test]
    fn an_image_matches_only_a_wanted_path() {
        let wanted = vec![compare_form(Path::new(
            r"C:\no\such\stableflare\current\flare-mcp.exe.old",
        ))];
        assert!(is_wanted(
            &wanted,
            r"\\?\C:\No\Such\StableFlare\current\FLARE-MCP.exe.old"
        ));
        assert!(!is_wanted(
            &wanted,
            r"C:\no\such\stableflare\current\flare-mcp.exe"
        ));
        assert!(!is_wanted(&wanted, r"D:\elsewhere\flare-mcp.exe.old"));
        assert!(!is_wanted(&wanted, r"C:\Windows\System32\ping.exe"));
    }

    #[test]
    fn nothing_to_end_when_no_file_is_listed_or_none_exists() {
        assert_eq!(end_stuck(&[]), 0);
        assert_eq!(
            end_stuck(&[PathBuf::from(r"C:\no\such\flare\x.exe.old")]),
            0
        );
    }
}
