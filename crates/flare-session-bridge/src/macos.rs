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

/// The terminal apps whose window counts as the shell: (bundle, its main program, the code requirement its running
/// program must meet). Only terminals: an app that runs scripts (an editor built on Electron, which runs as `node`,
/// Hammerspoon, kitty's Python, WezTerm's Lua config) or ships an interpreter inside its bundle (Xcode's `Python.app`,
/// what `/usr/bin/python3` runs) would let any orphan pass as the shell. The path alone is not enough (security
/// 2026-12-23): `/Applications` is writable by an admin user, so a program in a tab could put its own
/// `Ghostty.app` there. The running program must be signed by the terminal's maker (Apple, or the Developer ID team
/// listed); a terminal shipped without a Developer ID signature (Alacritty) is left out.
const TERMINALS: &[(&str, &str, &str)] = &[
    (
        "Terminal.app",
        "Terminal",
        "identifier \"com.apple.Terminal\" and anchor apple",
    ),
    (
        "iTerm.app",
        "iTerm2",
        "identifier \"com.googlecode.iterm2\" and anchor apple generic and certificate leaf[subject.OU] = \"H7V7XYVQ7D\"",
    ),
    (
        "Ghostty.app",
        "ghostty",
        "identifier \"com.mitchellh.ghostty\" and anchor apple generic and certificate leaf[subject.OU] = \"24VZTF6M5V\"",
    ),
    (
        "Warp.app",
        "stable",
        "identifier \"dev.warp.Warp-Stable\" and anchor apple generic and certificate leaf[subject.OU] = \"2BBY89MBSN\"",
    ),
];

/// Whether `path` is the main program of a terminal app installed for everyone: `<bundle>.app/Contents/MacOS/<main>`
/// of one of [`TERMINALS`] in `/Applications` or `/System/Applications` (or a folder in them, not another bundle),
/// the Mac's match for Windows' shell. The path only: [`is_shell`] also checks the running program's signature.
pub fn is_terminal_app(path: &Path) -> bool {
    terminal_requirement(path).is_some()
}

/// The code requirement of the [`TERMINALS`] entry `path` is the main program of, when it is one.
fn terminal_requirement(path: &Path) -> Option<&'static str> {
    use std::path::Component;
    let rest = path
        .strip_prefix("/Applications")
        .or_else(|_| path.strip_prefix("/System/Applications"));
    let rest = rest.ok()?;
    let mut parts = Vec::new();
    for c in rest.components() {
        let Component::Normal(c) = c else {
            return None;
        };
        parts.push(c.to_str()?);
    }
    let [folders @ .., bundle, "Contents", "MacOS", main] = parts.as_slice() else {
        return None;
    };
    if folders.iter().any(|f| f.ends_with(".app")) {
        return None;
    }
    TERMINALS
        .iter()
        .find(|(b, m, _)| b == bundle && m == main)
        .map(|(_, _, req)| *req)
}

/// Whether the running process `pid` is validly signed and meets the code requirement `req` (Security framework:
/// the process's own code, as the kernel loaded it, not the file now at its path).
pub fn signed_as(pid: u32, req: &str) -> bool {
    codesign::check(pid, req)
}

mod codesign {
    use std::ffi::c_void;

    type CFTypeRef = *const c_void;
    const CF_NUMBER_SINT32: isize = 3;
    const CF_STRING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFDictionaryCreate(
            alloc: CFTypeRef,
            keys: *const CFTypeRef,
            values: *const CFTypeRef,
            n: isize,
            key_cb: *const c_void,
            value_cb: *const c_void,
        ) -> CFTypeRef;
        fn CFNumberCreate(alloc: CFTypeRef, ty: isize, value: *const c_void) -> CFTypeRef;
        fn CFStringCreateWithBytes(
            alloc: CFTypeRef,
            bytes: *const u8,
            n: isize,
            encoding: u32,
            external: u8,
        ) -> CFTypeRef;
        fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecGuestAttributePid: CFTypeRef;
        fn SecCodeCopyGuestWithAttributes(
            host: CFTypeRef,
            attributes: CFTypeRef,
            flags: u32,
            guest: *mut CFTypeRef,
        ) -> i32;
        fn SecRequirementCreateWithString(text: CFTypeRef, flags: u32, req: *mut CFTypeRef) -> i32;
        fn SecCodeCheckValidity(code: CFTypeRef, flags: u32, req: CFTypeRef) -> i32;
    }

    /// Releases a Core Foundation object it owns (none when null).
    struct Owned(CFTypeRef);
    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the object was returned by a Create/Copy call, so this reference is ours to release.
                unsafe { CFRelease(self.0) };
            }
        }
    }

    pub fn check(pid: u32, req: &str) -> bool {
        let Ok(pid) = i32::try_from(pid) else {
            return false;
        };
        let Ok(len) = isize::try_from(req.len()) else {
            return false;
        };
        // SAFETY: every pointer passed is valid for the call; each Create/Copy result is owned by an `Owned`, and the
        // framework statics are read only after the frameworks are linked.
        unsafe {
            let text = Owned(CFStringCreateWithBytes(
                std::ptr::null(),
                req.as_ptr(),
                len,
                CF_STRING_UTF8,
                0,
            ));
            if text.0.is_null() {
                return false;
            }
            let mut r: CFTypeRef = std::ptr::null();
            if SecRequirementCreateWithString(text.0, 0, &mut r) != 0 {
                return false;
            }
            let r = Owned(r);
            let num = Owned(CFNumberCreate(
                std::ptr::null(),
                CF_NUMBER_SINT32,
                (&pid as *const i32).cast(),
            ));
            if num.0.is_null() {
                return false;
            }
            let keys = [kSecGuestAttributePid];
            let values = [num.0];
            let attrs = Owned(CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                std::ptr::addr_of!(kCFTypeDictionaryKeyCallBacks),
                std::ptr::addr_of!(kCFTypeDictionaryValueCallBacks),
            ));
            if attrs.0.is_null() {
                return false;
            }
            let mut code: CFTypeRef = std::ptr::null();
            if SecCodeCopyGuestWithAttributes(std::ptr::null(), attrs.0, 0, &mut code) != 0 {
                return false;
            }
            let code = Owned(code);
            !code.0.is_null() && SecCodeCheckValidity(code.0, 0, r.0) == 0
        }
    }

    /// Whether `req` is a code requirement the Security framework reads (tests).
    #[cfg(test)]
    pub fn parses(req: &str) -> bool {
        // SAFETY: as in `check`.
        unsafe {
            let text = Owned(CFStringCreateWithBytes(
                std::ptr::null(),
                req.as_ptr(),
                req.len() as isize,
                CF_STRING_UTF8,
                0,
            ));
            let mut r: CFTypeRef = std::ptr::null();
            let ok = !text.0.is_null() && SecRequirementCreateWithString(text.0, 0, &mut r) == 0;
            drop(Owned(r));
            ok
        }
    }
}

/// The system services that start a login for a user, whose processes run as root: `sshd` and, since OpenSSH 9.8,
/// its `sshd-session`. A program in a tab cannot start them as root (they are no setuid programs).
const SYSTEM_STARTERS: &[&str] = &["/usr/sbin/sshd", "/usr/libexec/sshd-session"];

/// Whether a chain end with program `exe` is the shell: of this user, an installed terminal ([`is_terminal_app`]);
/// of another user, a system starter ([`SYSTEM_STARTERS`]). Another user alone is not enough: setuid programs such
/// as `login` (`login -f` needs no password for oneself) or `crontab` run as root for anyone, so a program in a tab
/// can leave one behind as an orphan.
pub fn end_is_shell(other_user: bool, exe: Option<&Path>) -> bool {
    end_is_shell_signed(other_user, exe, |_| true)
}

/// [`end_is_shell`], with `signed` saying whether the running terminal meets its code requirement.
fn end_is_shell_signed(
    other_user: bool,
    exe: Option<&Path>,
    signed: impl FnOnce(&str) -> bool,
) -> bool {
    let Some(exe) = exe else { return false };
    if other_user {
        SYSTEM_STARTERS.iter().any(|s| exe == Path::new(s))
    } else {
        terminal_requirement(exe).is_some_and(signed)
    }
}

/// Whether the end of a chain (a process whose starter is launchd or has ended) is the shell ([`end_is_shell`]).
pub fn is_shell(pid: u32) -> bool {
    let Some(stat) = flare_proc::stat(pid) else {
        return false;
    };
    // SAFETY: no arguments, cannot fail.
    let me = unsafe { libc::geteuid() };
    end_is_shell_signed(stat.uid != me, flare_proc::exe(pid).as_deref(), |req| {
        signed_as(pid, req)
    })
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

    /// Rule 1952 (security 2026-12-23): a terminal counts only when its running program carries its maker's
    /// signature. Every requirement reads; a real Apple program meets its own; this unsigned test program meets none.
    #[test]
    fn a_terminal_counts_only_with_its_makers_signature() {
        for (_, _, req) in TERMINALS {
            assert!(codesign::parses(req), "{req}");
        }
        let mut sleep = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .unwrap();
        assert!(signed_as(
            sleep.id(),
            "identifier \"com.apple.sleep\" and anchor apple"
        ));
        assert!(
            !signed_as(sleep.id(), TERMINALS[0].2),
            "sleep is not Terminal"
        );
        let _ = sleep.kill();
        let _ = sleep.wait();
        for (_, _, req) in TERMINALS {
            assert!(!signed_as(std::process::id(), req), "{req}");
        }
        assert!(!signed_as(u32::MAX, TERMINALS[0].2), "no such process");
        // A program at a terminal's path that fails the signature is not the shell.
        let at = Some(Path::new(
            "/Applications/Ghostty.app/Contents/MacOS/ghostty",
        ));
        assert!(!end_is_shell_signed(false, at, |_| false));
        assert!(end_is_shell_signed(false, at, |_| true));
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
            // WezTerm runs its Lua config; Alacritty ships without a Developer ID signature.
            "/Applications/WezTerm.app/Contents/MacOS/wezterm-gui",
            "/Applications/Alacritty.app/Contents/MacOS/alacritty",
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
