//! macOS: which `git` and `gh` the git marks run, and which folders they read.
//!
//! Flare started from Finder or the Dock gets launchd's PATH (`/usr/bin:/bin:/usr/sbin:/sbin`), with no Homebrew: the
//! login shell's PATH is read once, on the marks worker, with a timeout, and searched first, then the Homebrew folders
//! (rule 1913). `/usr/bin/git` is Apple's shim: without the Command Line Tools (or Xcode) it opens the install dialog,
//! so it is only run when `xcode-select -p` names a developer folder holding a real git (rule 1914). A folder on a
//! network volume (a mount without `MNT_LOCAL`) is skipped like a UNC path on Windows (rule 1915).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use super::{ProcRunner, RunOut};

/// The longest the login shell may take to print its PATH.
const SHELL_TIMEOUT: Duration = Duration::from_secs(5);
/// Searched after the login shell's PATH and Flare's own: Homebrew on Apple silicon, then on Intel.
const FALLBACK_DIRS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];
/// Apple's shim, which asks to install the Command Line Tools when they are missing.
const GIT_SHIM: &str = "/usr/bin/git";
/// The printed PATH follows this mark on a line of its own, so what a profile prints is never read as the PATH.
const MARK: &str = "__FLARE_PATH__=";
/// A missing developer folder is looked for again after this long (the Command Line Tools may have been installed).
const DEV_GIT_RETRY: Duration = Duration::from_secs(300);

/// Pure: the PATH a login shell printed after [`MARK`], as absolute folders; None when no line holds it.
pub fn parse_login_path(out: &str) -> Option<Vec<PathBuf>> {
    let line = out
        .lines()
        .rev()
        .find_map(|l| l.trim_end().strip_prefix(MARK))?;
    let dirs: Vec<PathBuf> = line
        .split(':')
        .filter(|d| d.starts_with('/'))
        .map(PathBuf::from)
        .collect();
    (!dirs.is_empty()).then_some(dirs)
}

/// Pure: the folders searched, in order and once each: the login shell's PATH, Flare's own, then [`FALLBACK_DIRS`].
pub fn search_dirs(login: Option<&[PathBuf]>, own: Option<&OsString>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    let own: Vec<PathBuf> = own
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .collect();
    let all = login
        .unwrap_or_default()
        .iter()
        .cloned()
        .chain(own)
        .chain(FALLBACK_DIRS.iter().map(PathBuf::from));
    for d in all {
        if d.is_absolute() && !v.contains(&d) {
            v.push(d);
        }
    }
    v
}

/// Pure: the first `prog` in `dirs` that `is_exec` accepts; Apple's git shim only when `dev_git` says a real git is
/// behind it, else the search goes on (a Homebrew git later in the PATH still counts).
pub fn pick(
    prog: &str,
    dirs: &[PathBuf],
    is_exec: &dyn Fn(&Path) -> bool,
    dev_git: &dyn Fn() -> bool,
) -> Option<PathBuf> {
    dirs.iter()
        .map(|d| d.join(prog))
        .filter(|p| is_exec(p))
        .find(|p| p != Path::new(GIT_SHIM) || dev_git())
}

/// Pure: whether `statfs`'s flags describe a local volume.
pub fn local_flags(f_flags: u32) -> bool {
    f_flags & (libc::MNT_LOCAL as u32) != 0
}

/// BLOCKING (a dead network mount can hang `statfs`): whether `folder` is on a local volume. False when it cannot be
/// asked (a folder that is gone has no marks either). Call it on the marks worker only.
pub fn on_local_volume(folder: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: zeroed is a valid value for this plain C struct, which statfs fills.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: a NUL-terminated path and an out-struct that outlives the call.
    let r = unsafe { libc::statfs(c.as_ptr(), &mut st) };
    r == 0 && local_flags(st.f_flags)
}

fn is_exec(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    // sync-ok: the git marks worker
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The login shell's PATH, read once (BLOCKING, at most [`SHELL_TIMEOUT`]); None when it could not be read.
fn login_path() -> Option<&'static [PathBuf]> {
    static LOGIN: OnceLock<Option<Vec<PathBuf>>> = OnceLock::new();
    LOGIN
        .get_or_init(|| {
            let shell = std::env::var("SHELL")
                .ok()
                .filter(|s| s.starts_with('/') && is_exec(Path::new(s)))
                .unwrap_or_else(|| "/bin/zsh".into());
            // A login shell (`.zprofile`, where Homebrew's installer puts its PATH), not an interactive one: with no
            // terminal an interactive shell may stop for job control.
            let args = [
                "-l".to_string(),
                "-c".to_string(),
                format!("printf '\\n{MARK}%s\\n' \"$PATH\""),
            ];
            match ProcRunner::run_at(Path::new(&shell), &args, None, SHELL_TIMEOUT, None) {
                RunOut::Ok(out) => parse_login_path(&out),
                _ => {
                    log::info!("git marks: the login shell's PATH could not be read");
                    None
                }
            }
        })
        .as_deref()
}

/// The folders searched for `git` and `gh`, read once.
pub fn path() -> &'static [PathBuf] {
    static DIRS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    DIRS.get_or_init(|| search_dirs(login_path(), std::env::var_os("PATH").as_ref()))
}

/// Whether the developer folder `xcode-select -p` names holds a real git (the Command Line Tools or Xcode). A yes is
/// kept; a no is asked again after [`DEV_GIT_RETRY`].
fn dev_git() -> bool {
    static SEEN: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, yes)) = *seen
        && (yes || at.elapsed() < DEV_GIT_RETRY)
    {
        return yes;
    }
    // `xcode-select` itself is no shim: it prints the folder, or fails, and never shows a dialog.
    let yes = match ProcRunner::run_at(
        Path::new("/usr/bin/xcode-select"),
        &["-p".to_string()],
        None,
        Duration::from_secs(5),
        None,
    ) {
        RunOut::Ok(out) => {
            let dir = out.trim();
            !dir.is_empty() && is_exec(&Path::new(dir).join("usr/bin/git"))
        }
        _ => false,
    };
    *seen = Some((Instant::now(), yes));
    yes
}

/// The program to run for `prog`: a path as it is, else the first found in [`path`]. None: treat it as missing.
pub fn program(prog: &str) -> Option<PathBuf> {
    if prog.contains('/') {
        return Some(PathBuf::from(prog));
    }
    pick(prog, path(), &is_exec, &dev_git)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_printed_path_is_read_after_its_mark_whatever_the_profile_printed() {
        let out = format!("Welcome!\nPATH=/nope\n\n{MARK}/opt/homebrew/bin:/usr/bin:rel:/bin\n");
        assert_eq!(
            parse_login_path(&out).unwrap(),
            ["/opt/homebrew/bin", "/usr/bin", "/bin"].map(PathBuf::from)
        );
        assert_eq!(parse_login_path("no mark here"), None);
        assert_eq!(parse_login_path(&format!("{MARK}\n")), None);
    }

    #[test]
    fn the_login_path_comes_first_then_flares_then_homebrew_once_each() {
        let login = ["/Users/a/.local/bin", "/usr/bin"].map(PathBuf::from);
        let own = OsString::from("/usr/bin:/bin:relative");
        assert_eq!(
            search_dirs(Some(&login), Some(&own)),
            [
                "/Users/a/.local/bin",
                "/usr/bin",
                "/bin",
                "/opt/homebrew/bin",
                "/usr/local/bin"
            ]
            .map(PathBuf::from)
        );
        // From the Dock with no login PATH: Homebrew is still searched.
        let launchd = OsString::from("/usr/bin:/bin:/usr/sbin:/sbin");
        assert!(search_dirs(None, Some(&launchd)).contains(&PathBuf::from("/opt/homebrew/bin")));
    }

    #[test]
    fn apples_git_shim_is_never_picked_without_the_command_line_tools() {
        let dirs = ["/usr/bin", "/opt/homebrew/bin"].map(PathBuf::from);
        let only_shim = |p: &Path| p == Path::new(GIT_SHIM);
        let both = |p: &Path| p.ends_with("git");
        assert_eq!(pick("git", &dirs, &only_shim, &|| false), None);
        assert_eq!(
            pick("git", &dirs, &only_shim, &|| true),
            Some(PathBuf::from(GIT_SHIM))
        );
        assert_eq!(
            pick("git", &dirs, &both, &|| false),
            Some(PathBuf::from("/opt/homebrew/bin/git"))
        );
        // gh is no shim: the tools do not matter.
        let gh = |p: &Path| p == Path::new("/opt/homebrew/bin/gh");
        assert_eq!(
            pick("gh", &dirs, &gh, &|| -> bool { panic!("not asked for gh") }),
            Some(PathBuf::from("/opt/homebrew/bin/gh"))
        );
    }

    /// This Mac's real answer: the login shell's PATH and where git and gh are. Runs the login shell and
    /// `xcode-select`, nothing else. By hand: `cargo nextest run -p flare --run-ignored only -E 'test(this_macs_tools)'`.
    #[test]
    #[ignore]
    fn this_macs_tools() {
        eprintln!("login: {:?}", login_path());
        eprintln!("dirs: {:?}", path());
        eprintln!("git: {:?}, gh: {:?}", program("git"), program("gh"));
        assert!(login_path().is_some());
    }

    #[test]
    fn only_a_volume_with_mnt_local_counts_as_local() {
        assert!(local_flags(libc::MNT_LOCAL as u32));
        assert!(local_flags(
            libc::MNT_LOCAL as u32 | libc::MNT_RDONLY as u32
        ));
        assert!(!local_flags(0));
        assert!(!local_flags(libc::MNT_RDONLY as u32));
        let t = tempfile::tempdir().unwrap();
        assert!(on_local_volume(t.path()));
        assert!(!on_local_volume(&t.path().join("gone")));
    }
}
