//! macOS: the process facts the helper judges a client by (rule 1952).
//!
//! launchd (pid 1) adopts every orphan, so a naive port would walk an orphan up to launchd, find a process this user
//! cannot read and serve it: exactly how a program in a tab would hide that a tab started it. Here a parent of 1
//! counts as an ended starter, so the chain ends at the orphan itself and [`crate::link::client_refusal`] judges it as
//! on Windows: served only when it started before Flare or is the shell ([`is_shell`]).
//!
//! Every process's start is read with sysctl `KERN_PROC_PID` (what `ps` reads), which answers for another user's
//! process too, so the walk goes on through root's `login` or `sudo` instead of stopping there. The table is one
//! snapshot: a process whose start cannot be read is left out of it, so the walk never meets an unreadable parent
//! (which [`crate::link::client_refusal`] would serve) and treats a parent that is not there as an ended starter.

use std::collections::HashMap;
use std::path::Path;

/// launchd, the parent of every process whose starter has ended (and of every app LaunchServices starts).
const LAUNCHD: u32 = 1;

/// One snapshot of the processes: pid to parent pid (a parent of launchd written as 0, none) and pid to start
/// (microseconds since the epoch). A process without a start is left out of both.
pub struct Snapshot {
    pub parents: HashMap<u32, u32>,
    pub born: HashMap<u32, u64>,
}

impl Snapshot {
    /// From (pid, parent pid, start) rows.
    pub fn from_rows(rows: impl IntoIterator<Item = (u32, u32, Option<u64>)>) -> Snapshot {
        let mut parents = HashMap::new();
        let mut born = HashMap::new();
        for (pid, ppid, start) in rows {
            let Some(start) = start else { continue };
            parents.insert(pid, if ppid == LAUNCHD { 0 } else { ppid });
            born.insert(pid, start);
        }
        Snapshot { parents, born }
    }

    /// Every live process now, or None when macOS gives no list.
    pub fn now() -> Option<Snapshot> {
        let snap = Snapshot::from_rows(
            flare_proc::all_pids()
                .into_iter()
                .filter_map(flare_proc::stat)
                .map(|s| (s.pid, s.ppid, start_us(s.pid))),
        );
        (!snap.parents.is_empty()).then_some(snap)
    }
}

/// The size of `struct kinfo_proc` on 64-bit macOS.
const KINFO_PROC_SIZE: usize = 648;

/// When `pid` started, microseconds since the epoch, from sysctl `KERN_PROC_PID` (`kp_proc.p_starttime`, the first
/// field of `struct kinfo_proc`): readable for every process, another user's too. None when it is gone.
pub fn start_us(pid: u32) -> Option<u64> {
    let p = libc::c_int::try_from(pid).ok().filter(|p| *p > 0)?;
    // u64 words keep the buffer aligned for the timeval at its start.
    let mut buf = [0u64; KINFO_PROC_SIZE.div_ceil(8)];
    let mut size = KINFO_PROC_SIZE;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, p];
    // SAFETY: `mib` names a 4-level sysctl; `buf` holds `size` bytes and `size` is updated to the count written.
    let ok = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            4,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 || size != KINFO_PROC_SIZE {
        return None;
    }
    // `struct timeval` at offset 0: a 64-bit `tv_sec`, then a 32-bit `tv_usec`.
    let sec = buf[0] as i64;
    let usec = buf[1] as u32 as i32;
    let us = sec.checked_mul(1_000_000)?.checked_add(i64::from(usec))?;
    u64::try_from(us).ok().filter(|t| *t > 0)
}

/// The terminal apps whose window counts as the shell: (bundle, its main program). Only terminals: an app that runs
/// scripts (an editor built on Electron, which runs as `node`, Hammerspoon, kitty's Python) or ships an interpreter
/// inside its bundle (Xcode's `Python.app`, what `/usr/bin/python3` runs) would let any orphan pass as the shell.
const TERMINALS: &[(&str, &str)] = &[
    ("Terminal.app", "Terminal"),
    ("iTerm.app", "iTerm2"),
    ("Ghostty.app", "ghostty"),
    ("WezTerm.app", "wezterm-gui"),
    ("Alacritty.app", "alacritty"),
    ("Warp.app", "stable"),
];

/// Whether `path` is the main program of a terminal app installed for everyone: `<bundle>.app/Contents/MacOS/<main>`
/// of one of [`TERMINALS`] in `/Applications` or `/System/Applications` (or a folder in them, not another bundle),
/// the Mac's match for Windows' shell.
pub fn is_terminal_app(path: &Path) -> bool {
    use std::path::Component;
    let rest = path
        .strip_prefix("/Applications")
        .or_else(|_| path.strip_prefix("/System/Applications"));
    let Ok(rest) = rest else { return false };
    let mut parts = Vec::new();
    for c in rest.components() {
        let Component::Normal(c) = c else {
            return false;
        };
        let Some(c) = c.to_str() else { return false };
        parts.push(c);
    }
    let [folders @ .., bundle, "Contents", "MacOS", main] = parts.as_slice() else {
        return false;
    };
    folders.iter().all(|f| !f.ends_with(".app"))
        && TERMINALS.iter().any(|(b, m)| b == bundle && m == main)
}

/// The system services that start a login for a user, whose processes run as root: `sshd` and, since OpenSSH 9.8,
/// its `sshd-session`. A program in a tab cannot start them as root (they are no setuid programs).
const SYSTEM_STARTERS: &[&str] = &["/usr/sbin/sshd", "/usr/libexec/sshd-session"];

/// Whether a chain end with program `exe` is the shell: of this user, an installed terminal ([`is_terminal_app`]);
/// of another user, a system starter ([`SYSTEM_STARTERS`]). Another user alone is not enough: setuid programs such
/// as `login` (`login -f` needs no password for oneself) or `crontab` run as root for anyone, so a program in a tab
/// can leave one behind as an orphan.
pub fn end_is_shell(other_user: bool, exe: Option<&Path>) -> bool {
    let Some(exe) = exe else { return false };
    if other_user {
        SYSTEM_STARTERS.iter().any(|s| exe == Path::new(s))
    } else {
        is_terminal_app(exe)
    }
}

/// Whether the end of a chain (a process whose starter is launchd or has ended) is the shell ([`end_is_shell`]).
pub fn is_shell(pid: u32) -> bool {
    let Some(stat) = flare_proc::stat(pid) else {
        return false;
    };
    // SAFETY: no arguments, cannot fail.
    let me = unsafe { libc::geteuid() };
    end_is_shell(stat.uid != me, flare_proc::exe(pid).as_deref())
}

/// Flare: the process that started this helper. None when that is launchd (Flare had already gone when the helper
/// started), so the helper does not serve: launchd's start is the oldest, and judged against it every terminal app
/// would be served whatever started it.
pub fn flare_pid() -> Option<u32> {
    Some(std::os::unix::process::parent_id()).filter(|p| *p > LAUNCHD)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rule 1952: launchd is never a parent the walk climbs to, and a process without a start is left out.
    #[test]
    fn a_parent_of_launchd_is_an_ended_starter() {
        let s = Snapshot::from_rows([
            (1, 0, Some(1)),
            (50, 1, Some(5)),
            (60, 50, Some(6)),
            (70, 1, Some(7)),
            (80, 60, None),
        ]);
        assert_eq!(s.parents[&1], 0);
        assert_eq!(s.parents[&50], 0);
        assert_eq!(s.parents[&60], 50);
        assert_eq!(s.parents[&70], 0);
        assert!(!s.parents.contains_key(&80) && !s.born.contains_key(&80));
        assert_eq!(s.born[&60], 6);
    }

    /// Rule 1952: only a terminal app installed for everyone counts as the shell, its main program only.
    #[test]
    fn only_an_installed_terminal_counts_as_the_shell() {
        for yes in [
            "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal",
            "/Applications/iTerm.app/Contents/MacOS/iTerm2",
            "/Applications/Utilities/Ghostty.app/Contents/MacOS/ghostty",
        ] {
            assert!(is_terminal_app(Path::new(yes)), "{yes}");
        }
        for no in [
            "/Users/me/x.app/Contents/MacOS/x",
            "/tmp/Applications/x.app/Contents/MacOS/x",
            "/Applications/x.app/Contents/MacOS/../../../../tmp/evil",
            "/usr/bin/python3",
            "/Applications/tool",
            // An interpreter that ships inside an installed app is no shell (`/usr/bin/python3` with Xcode).
            "/Applications/Xcode.app/Contents/Developer/Library/Frameworks/Python3.framework/Versions/3.9/Resources/Python.app/Contents/MacOS/Python",
            // Nor is an app's own program that runs scripts (Electron as node, Hammerspoon's Lua).
            "/Applications/Visual Studio Code.app/Contents/MacOS/Electron",
            "/Applications/Hammerspoon.app/Contents/MacOS/Hammerspoon",
            "/Applications/iTerm.app/Contents/MacOS/sub/iTerm2",
        ] {
            assert!(!is_terminal_app(Path::new(no)), "{no}");
        }
    }

    /// Rule 1952: another user's chain end is the shell only as sshd, never as a setuid program such as `login`.
    #[test]
    fn only_sshd_of_another_user_counts_as_the_shell() {
        let p = |s: &'static str| Some(Path::new(s));
        assert!(end_is_shell(true, p("/usr/sbin/sshd")));
        assert!(end_is_shell(true, p("/usr/libexec/sshd-session")));
        for no in [
            "/usr/bin/login",
            "/usr/bin/sudo",
            "/usr/bin/crontab",
            "/sbin/launchd",
            "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal",
        ] {
            assert!(!end_is_shell(true, p(no)), "{no}");
        }
        assert!(!end_is_shell(true, None), "a program that cannot be read");
        assert!(
            !end_is_shell(false, p("/usr/sbin/sshd")),
            "sshd of this user"
        );
        assert!(end_is_shell(
            false,
            p("/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal")
        ));
    }

    /// Rule 1952: the start sysctl gives is libproc's for this process, and it reads root's launchd too.
    #[test]
    fn every_processs_start_is_readable() {
        let me = std::process::id();
        let lib = flare_proc::stat(me).unwrap().start_us.unwrap();
        assert_eq!(start_us(me), Some(lib));
        assert!(
            start_us(1).is_some_and(|t| t < lib),
            "launchd started first"
        );
        assert!(!is_shell(me), "a test binary of this user is no shell");
        assert!(
            !is_shell(1),
            "launchd runs as root but is no system starter"
        );
        // The test runner started this test, so it is no orphan of launchd.
        assert_eq!(flare_pid(), Some(std::os::unix::process::parent_id()));
    }
}
