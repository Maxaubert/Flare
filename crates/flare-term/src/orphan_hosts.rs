//! Orphaned console hosts (#396). `conpty.dll` starts one `OpenConsole.exe` per tab as a direct child of Flare. It
//! cannot join the kill-on-close job: it would die with Flare and leave the tab's console children running. So a
//! Flare that ends without a clean quit can leave a host behind, seen running two days later. Why that host did not
//! end by itself is not known: this is a cleanup.
//!
//! [`sweep`] ends a host only when nothing in [`keep_reason`] speaks for it. What cannot be read keeps the host.

use std::path::Path;

/// The console a process is attached to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Console {
    /// No console at all.
    None,
    /// The pid of its console host.
    Host(u32),
    /// The process could not be read: it may be a client of any host.
    Unreadable,
}

/// One running process.
#[derive(Clone, Debug)]
struct Proc {
    pid: u32,
    parent: u32,
    session: u32,
    /// Creation time (FILETIME ticks), 0 when not known.
    created: u64,
    console: Console,
    /// The image path in [`compare_form`], empty when it cannot be read.
    image: String,
}

/// Why a process is not ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keep {
    /// It is not in the list, or its creation time is not known.
    Unknown,
    /// It does not run from the wanted file.
    Image,
    /// It belongs to another session.
    Session,
    /// Its parent (the pid) runs, or may run.
    Parent(u32),
    /// This process uses it as its console.
    Client(u32),
    /// This process could not be read and may use it.
    Unreadable(u32),
}

/// Pure: why the console host `pid` must stay, None when it may be ended. `procs` is every running process, `wanted`
/// the host's own file in [`compare_form`], `session` the session of the caller.
fn keep_reason(pid: u32, procs: &[Proc], wanted: &str, session: u32) -> Option<Keep> {
    let Some(host) = procs.iter().find(|p| p.pid == pid && p.created != 0) else {
        return Some(Keep::Unknown);
    };
    if host.image != wanted {
        return Some(Keep::Image);
    }
    if host.session != session {
        return Some(Keep::Session);
    }
    // A process made after the host only carries its parent's old pid. One with no known time counts as the parent.
    if procs
        .iter()
        .any(|p| p.pid == host.parent && p.created <= host.created)
    {
        return Some(Keep::Parent(host.parent));
    }
    procs
        .iter()
        .filter(|p| p.pid != pid)
        .find_map(|p| match p.console {
            Console::Host(h) if h == pid => Some(Keep::Client(p.pid)),
            // The system's own processes (csrss, winlogon, dwm) can never be read, and are older than any host.
            Console::Unreadable
                if p.session == session && (p.created == 0 || p.created >= host.created) =>
            {
                Some(Keep::Unreadable(p.pid))
            }
            _ => None,
        })
}

/// Pure: one path in the form both sides are compared in: no `\\?\` prefix, `/` as `\`, lower case.
fn compare_form(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_lowercase()
}

/// A path in [`compare_form`], resolved first when it exists (a short `ADMIN~1` folder name becomes the long one).
fn normal(p: &Path) -> String {
    // sync-ok: on the sweep's own worker thread; resolves the few paths that carry the host's file name
    compare_form(&std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
}

/// Ends the orphaned console hosts that run from exactly `open_console` (see the module text) and returns how many.
/// BLOCKING (it looks at every process): callers run it on a worker thread.
pub fn sweep(open_console: &Path) -> usize {
    let wanted = normal(open_console);
    let Some((procs, session)) = win::processes(&wanted) else {
        return 0;
    };
    procs
        .iter()
        .filter(|p| keep_reason(p.pid, &procs, &wanted, session).is_none())
        .filter(|p| win::end_if(p, &wanted))
        .count()
}

mod win {
    use super::{Console, Proc, compare_form, keep_reason, normal};
    use std::path::Path;
    use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
    use windows_sys::Wdk::System::Threading::NtQueryInformationProcess;
    use windows_sys::Win32::Foundation::{
        CloseHandle, FILETIME, HANDLE, STATUS_INFO_LENGTH_MISMATCH, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
    };

    /// A process handle, closed on drop.
    struct Handle(HANDLE);

    impl Handle {
        /// The error is the OS error code.
        fn open(pid: u32, access: u32) -> Result<Self, Option<i32>> {
            // SAFETY: plain values in; a null handle means failure and is checked.
            let h = unsafe { OpenProcess(access, 0, pid) };
            if h.is_null() {
                return Err(std::io::Error::last_os_error().raw_os_error());
            }
            Ok(Self(h))
        }

        fn created(&self) -> Option<u64> {
            let zero = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let (mut cr, mut ex, mut kr, mut us) = (zero, zero, zero, zero);
            // SAFETY: the handle is live; the four out structs are live.
            let ok = unsafe { GetProcessTimes(self.0, &mut cr, &mut ex, &mut kr, &mut us) } != 0;
            ok.then(|| (u64::from(cr.dwHighDateTime) << 32) | u64::from(cr.dwLowDateTime))
        }

        /// Has it ended? An ended process can still be opened while some handle to it is open.
        fn ended(&self) -> bool {
            let mut code = 0u32;
            // SAFETY: the handle is live and `code` is a live out value.
            unsafe { GetExitCodeProcess(self.0, &mut code) != 0 && code != STILL_ACTIVE as u32 }
        }

        /// The full image path in [`compare_form`], resolved on disk only when its file name is the wanted one (a
        /// path on a lost network share can hang). Empty when it cannot be read.
        fn image(&self, wanted: &str) -> String {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            // SAFETY: `buf` holds `len` units and `len` is updated to the count written.
            let ok =
                unsafe { QueryFullProcessImageNameW(self.0, 0, buf.as_mut_ptr(), &mut len) } != 0;
            if !ok {
                return String::new();
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            let plain = compare_form(Path::new(&path));
            if plain.rsplit('\\').next() == wanted.rsplit('\\').next() {
                normal(Path::new(&path))
            } else {
                plain
            }
        }

        fn console(&self) -> Console {
            // ProcessConsoleHostProcess (49): the pid of the console host, with flags in the two low bits.
            let mut host: usize = 0;
            // SAFETY: `host` is a live usize of the size given; the returned length is not asked for.
            let st = unsafe {
                NtQueryInformationProcess(
                    self.0,
                    49,
                    (&raw mut host).cast(),
                    std::mem::size_of::<usize>() as u32,
                    std::ptr::null_mut(),
                )
            };
            match (st >= 0, host & !3) {
                (false, _) => Console::Unreadable,
                (true, 0) => Console::None,
                (true, h) => Console::Host(h as u32),
            }
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle is ours and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Every process from one system snapshot, which needs no rights on any of them: pid, parent, session and
    /// creation time. Nothing else is filled in. Empty on failure.
    fn snapshot() -> Vec<Proc> {
        const SYSTEM_PROCESS_INFORMATION: i32 = 5;
        // u64 units keep the buffer aligned for the OS.
        let mut buf = vec![0u64; 128 * 1024];
        let mut used = 0u32;
        let mut st = STATUS_INFO_LENGTH_MISMATCH;
        for _ in 0..5 {
            // SAFETY: `buf` is live and as long as said; `used` is a live out value.
            st = unsafe {
                NtQuerySystemInformation(
                    SYSTEM_PROCESS_INFORMATION,
                    buf.as_mut_ptr().cast(),
                    (buf.len() * 8) as u32,
                    &mut used,
                )
            };
            if st != STATUS_INFO_LENGTH_MISMATCH {
                break;
            }
            buf.resize(buf.len() * 2, 0);
        }
        if st < 0 {
            return Vec::new();
        }
        // SYSTEM_PROCESS_INFORMATION on 64-bit Windows. The caller checks its own row, so another layout ends nothing.
        let word = |at: usize| buf.get(at / 8).copied();
        let half = |at: usize| word(at).map(|w| (w >> (at % 8 * 8)) as u32);
        let mut out = Vec::new();
        let mut at = 0usize;
        loop {
            let (Some(next), Some(created), Some(pid), Some(parent), Some(session)) = (
                half(at),
                word(at + 0x20),
                word(at + 0x50),
                word(at + 0x58),
                half(at + 0x64),
            ) else {
                return Vec::new();
            };
            out.push(Proc {
                pid: pid as u32,
                parent: parent as u32,
                session,
                created,
                console: Console::Unreadable,
                image: String::new(),
            });
            if next == 0 {
                return out;
            }
            at += next as usize;
        }
    }

    /// Every running process and this process's session. None when the snapshot cannot be trusted: this process
    /// must be in it with its true creation time.
    pub(super) fn processes(wanted: &str) -> Option<(Vec<Proc>, u32)> {
        let rows = snapshot();
        let me = std::process::id();
        let born = Handle::open(me, PROCESS_QUERY_LIMITED_INFORMATION)
            .ok()?
            .created()?;
        let session = rows
            .iter()
            .find(|p| p.pid == me && p.created == born)?
            .session;
        let procs = rows
            .into_iter()
            .filter_map(|mut p| {
                match Handle::open(p.pid, PROCESS_QUERY_LIMITED_INFORMATION) {
                    // Error 87: no such process any more. (The idle process, pid 0, answers this too.)
                    Err(Some(87)) if p.pid != 0 => return None,
                    Err(_) => {}
                    Ok(h) if h.ended() => return None,
                    // Another creation time is another process with the same pid: it stays unreadable.
                    Ok(h) => match h.created() {
                        Some(c) if c == p.created => {
                            p.console = h.console();
                            p.image = h.image(wanted);
                        }
                        c => p.created = c.unwrap_or(0),
                    },
                }
                Some(p)
            })
            .collect();
        Some((procs, session))
    }

    /// Ends `host` when a second look still finds nothing that speaks for it. The one handle holds the process from
    /// the check to the end, so its pid cannot become another process's.
    pub(super) fn end_if(host: &Proc, wanted: &str) -> bool {
        let Ok(h) = Handle::open(
            host.pid,
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
        ) else {
            return false;
        };
        if h.created() != Some(host.created) || h.image(wanted) != wanted {
            return false;
        }
        let Some((procs, session)) = processes(wanted) else {
            return false;
        };
        if keep_reason(host.pid, &procs, wanted, session).is_some() {
            return false;
        }
        // SAFETY: the handle is live with terminate access.
        let done = unsafe { TerminateProcess(h.0, 1) } != 0;
        if done {
            log::warn!("ended orphaned console host {} (#396)", host.pid);
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pty::{PortableSpawner, PtySpawner, SpawnSpec};
    use std::path::PathBuf;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SUSPEND_RESUME,
        PROCESS_TERMINATE, TerminateProcess,
    };

    const OURS: &str = r"c:\flare\current\openconsole.exe";

    fn row(pid: u32, parent: u32, created: u64, console: Console) -> Proc {
        Proc {
            pid,
            parent,
            session: 1,
            created,
            console,
            image: r"c:\windows\x.exe".into(),
        }
    }

    /// The host 40, made at 100 by the gone process 10, beside what every table has: a system process that cannot be
    /// read and an app with no console.
    fn table(more: &[Proc]) -> Vec<Proc> {
        let mut host = row(40, 10, 100, Console::Host(10));
        host.image = OURS.into();
        let mut t = vec![
            row(4, 0, 5, Console::Unreadable),
            row(20, 4, 50, Console::None),
            host,
        ];
        t.extend_from_slice(more);
        t
    }

    fn keep(procs: &[Proc]) -> Option<Keep> {
        keep_reason(40, procs, OURS, 1)
    }

    #[test]
    fn only_a_host_with_no_parent_and_no_client_may_end() {
        assert_eq!(keep(&table(&[])), None);
        // A client of another host does not count.
        assert_eq!(keep(&table(&[row(50, 20, 200, Console::Host(44))])), None);
        assert_eq!(
            keep(&table(&[row(50, 20, 200, Console::Host(40))])),
            Some(Keep::Client(50))
        );
        // A client in another session or older than the host still is one.
        let mut far = row(50, 20, 60, Console::Host(40));
        far.session = 2;
        assert_eq!(keep(&table(&[far])), Some(Keep::Client(50)));
    }

    #[test]
    fn a_parent_that_may_run_keeps_the_host() {
        assert_eq!(
            keep(&table(&[row(10, 4, 90, Console::None)])),
            Some(Keep::Parent(10))
        );
        assert_eq!(
            keep(&table(&[row(10, 4, 90, Console::Unreadable)])),
            Some(Keep::Parent(10)),
            "a parent that cannot be opened"
        );
        assert_eq!(
            keep(&table(&[row(10, 4, 0, Console::None)])),
            Some(Keep::Parent(10)),
            "a parent with no known creation time"
        );
        assert_eq!(
            keep(&table(&[row(10, 4, 101, Console::None)])),
            None,
            "a newer process has the parent's old pid"
        );
    }

    #[test]
    fn a_process_that_cannot_be_read_keeps_a_host_it_may_use() {
        let hidden = |created| table(&[row(50, 4, created, Console::Unreadable)]);
        assert_eq!(keep(&hidden(200)), Some(Keep::Unreadable(50)));
        assert_eq!(keep(&hidden(100)), Some(Keep::Unreadable(50)));
        assert_eq!(keep(&hidden(0)), Some(Keep::Unreadable(50)), "age unknown");
        assert_eq!(keep(&hidden(99)), None, "older than the host");
        let mut far = hidden(200);
        far.last_mut().unwrap().session = 0;
        assert_eq!(keep(&far), None, "another session");
    }

    #[test]
    fn another_file_session_or_an_empty_list_keeps_the_host() {
        let with = |f: &dyn Fn(&mut Proc)| {
            let mut t = table(&[]);
            f(&mut t[2]);
            keep(&t)
        };
        assert_eq!(
            with(&|p| p.image = r"d:\flare\current\openconsole.exe".into()),
            Some(Keep::Image)
        );
        assert_eq!(with(&|p| p.image = String::new()), Some(Keep::Image));
        assert_eq!(with(&|p| p.session = 2), Some(Keep::Session));
        assert_eq!(with(&|p| p.created = 0), Some(Keep::Unknown));
        assert_eq!(keep(&[]), Some(Keep::Unknown));
    }

    #[test]
    fn paths_compare_without_prefix_or_case() {
        assert_eq!(
            compare_form(Path::new(r"\\?\C:\Flare\Current/OpenConsole.EXE")),
            OURS
        );
    }

    /// The snapshot's byte offsets, held against what the documented calls say of this process and a child.
    #[test]
    fn the_snapshot_reads_the_true_parent_session_and_time() {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
        let me = std::process::id();
        let child = Started(
            Command::new(system32("ping.exe"))
                .creation_flags(SUSPENDED_NO_WINDOW)
                .spawn()
                .unwrap(),
        );
        // `processes` answers only when this process's own creation time is the true one.
        let (procs, session) = win::processes("").expect("a snapshot");
        let mut want = 0u32;
        // SAFETY: `want` is a live out value.
        assert!(unsafe { ProcessIdToSessionId(me, &mut want) } != 0);
        assert_eq!(session, want);
        let c = procs.iter().find(|p| p.pid == child.0.id()).unwrap();
        assert_eq!((c.parent, c.session), (me, want));
        assert_eq!(c.image, normal(&system32("ping.exe")));
        let mine = procs.iter().find(|p| p.pid == me).unwrap();
        assert!(c.created >= mine.created);
    }

    /// CREATE_SUSPENDED | CREATE_NO_WINDOW
    const SUSPENDED_NO_WINDOW: u32 = 0x4 | 0x0800_0000;

    fn system32(name: &str) -> PathBuf {
        Path::new(&std::env::var("SystemRoot").unwrap())
            .join("System32")
            .join(name)
    }

    /// A child of the test, ended whatever the outcome.
    struct Started(Child);
    impl Drop for Started {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Processes a helper of this test started, ended whatever the outcome. The handles are opened while all of them
    /// run and are held to the end, so no pid here can become another process's.
    struct EndAll(Vec<HANDLE>);
    impl EndAll {
        fn hold(pids: &[u32]) -> Self {
            let mut all = Self(Vec::new());
            for &pid in pids {
                // SAFETY: plain values in; a null handle means failure and is checked.
                let h = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
                assert!(!h.is_null(), "process {pid} of the helper runs");
                all.0.push(h);
            }
            all
        }

        fn end(&self, i: usize) {
            // SAFETY: a live handle with terminate access; an ended process only makes the call fail.
            unsafe { TerminateProcess(self.0[i], 1) };
        }
    }
    impl Drop for EndAll {
        fn drop(&mut self) {
            for i in 0..self.0.len() {
                self.end(i);
                // SAFETY: the handle is ours and closed once.
                unsafe { CloseHandle(self.0[i]) };
            }
        }
    }

    fn alive(pid: u32) -> bool {
        // SAFETY: plain values in; the handle is checked and closed once.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code);
            CloseHandle(h);
            ok != 0 && code == 259
        }
    }

    fn until(what: &str, f: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !f() {
            assert!(Instant::now() < end, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The bundled console files in a new folder: nothing but this test runs from them.
    fn temp_bundle() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("bundled/x64");
        for f in ["conpty.dll", "OpenConsole.exe"] {
            std::fs::copy(from.join(f), dir.path().join(f)).unwrap();
        }
        let exe = dir.path().join("OpenConsole.exe");
        (dir, exe)
    }

    /// Why the real process `pid` would be kept now.
    fn keep_now(pid: u32, open_console: &Path) -> Option<Keep> {
        let wanted = normal(open_console);
        let (procs, session) = win::processes(&wanted).expect("a snapshot");
        keep_reason(pid, &procs, &wanted, session)
    }

    fn helper(name: &str) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args([
            "--exact",
            &format!("orphan_hosts::tests::{name}"),
            "--nocapture",
        ]);
        c
    }

    fn pids_in(file: &Path) -> Vec<u32> {
        std::fs::read_to_string(file)
            .unwrap()
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect()
    }

    /// Writes `pids` to `out` in one step, so a reader never sees half of them.
    fn tell(out: &str, pids: &[u32]) {
        let text: Vec<String> = pids.iter().map(u32::to_string).collect();
        let part = format!("{out}.part");
        std::fs::write(&part, text.join(" ")).unwrap();
        std::fs::rename(part, out).unwrap();
    }

    /// Helper half: starts each exe in the variable (`|` between them) suspended and ends, so they are orphans.
    #[test]
    fn helper_starts_suspended_orphans() {
        use std::os::windows::process::CommandExt;
        let (Ok(exes), Ok(out)) = (
            std::env::var("FLARE_ORPHAN_EXES"),
            std::env::var("FLARE_ORPHAN_OUT"),
        ) else {
            return;
        };
        let pids: Vec<u32> = exes
            .split('|')
            .map(|e| {
                Command::new(e)
                    .creation_flags(SUSPENDED_NO_WINDOW)
                    .spawn()
                    .unwrap()
                    .id()
            })
            .collect();
        tell(&out, &pids);
    }

    #[test]
    fn an_orphaned_host_of_this_file_is_ended_and_no_other() {
        use std::os::windows::process::CommandExt;
        let (dir, ours) = temp_bundle();
        let (_other_dir, theirs) = temp_bundle();
        let out = dir.path().join("pids.txt");
        let status = helper("helper_starts_suspended_orphans")
            .env(
                "FLARE_ORPHAN_EXES",
                format!("{}|{}", ours.display(), theirs.display()),
            )
            .env("FLARE_ORPHAN_OUT", &out)
            .status()
            .unwrap();
        assert!(status.success(), "the helper ran");
        let pids = pids_in(&out);
        let _guard = EndAll::hold(&pids);
        let (orphan, other) = (pids[0], pids[1]);
        let child = Started(
            Command::new(&ours)
                .creation_flags(SUSPENDED_NO_WINDOW)
                .spawn()
                .unwrap(),
        );
        assert!(alive(orphan) && alive(other) && alive(child.0.id()));
        let why = keep_now(orphan, &ours);
        assert_eq!(sweep(&ours), 1, "the orphan was kept for {why:?}");
        until("the orphan ends", || !alive(orphan));
        assert!(alive(other), "a host of another file stays");
        assert!(alive(child.0.id()), "a host with a live parent stays");
        assert_eq!(
            keep_now(child.0.id(), &ours),
            Some(Keep::Parent(std::process::id()))
        );
    }

    /// Helper half: a real tab (host, cmd and a ping in it) from the temp bundle. Says its pids, waits for the go
    /// file, freezes the host and dies as a crash does. The frozen host cannot end by itself, and the ping is not in
    /// the kill-on-close job, so they stay as an orphaned host with a live client.
    #[test]
    fn helper_leaves_a_used_host_behind() {
        #[link(name = "ntdll", kind = "raw-dylib")]
        unsafe extern "system" {
            fn NtSuspendProcess(h: windows_sys::Win32::Foundation::HANDLE) -> i32;
        }
        let (Ok(out), Ok(dir)) = (
            std::env::var("FLARE_ORPHAN_TAB_OUT"),
            std::env::var("FLARE_CONPTY_DIR"),
        ) else {
            return;
        };
        let b = crate::conpty::verify_bundled().unwrap();
        assert_eq!(b.dir, Path::new(&dir), "only ever a temp copy");
        let p = PortableSpawner
            .spawn(&SpawnSpec {
                exe: "cmd.exe".into(),
                args: ["/k", "ping", "-n", "120", "127.0.0.1"]
                    .map(String::from)
                    .to_vec(),
                cwd: dir.clone(),
                env: std::env::vars().collect(),
                cols: 80,
                rows: 24,
                remote: None,
            })
            .unwrap();
        let shell = p.pid();
        std::mem::forget(p);
        let wanted = normal(&b.open_console);
        let find = |f: &dyn Fn(&Proc) -> bool| {
            let (procs, _) = win::processes(&wanted).unwrap();
            procs.iter().find(|p| f(p)).map(|p| p.pid)
        };
        let ping = |p: &Proc| p.parent == shell && p.image.ends_with(r"\ping.exe");
        until("ping runs", || find(&ping).is_some());
        let host = find(&|p| p.image == wanted && p.parent == std::process::id()).unwrap();
        tell(&out, &[host, shell, find(&ping).unwrap()]);
        let go = Path::new(&dir).join("go");
        until("the go file", || go.exists());
        // SAFETY: plain values in; the handle is checked, and closed by the abort.
        unsafe {
            let h = OpenProcess(PROCESS_SUSPEND_RESUME, 0, host);
            assert!(!h.is_null() && NtSuspendProcess(h) >= 0);
        }
        std::process::abort();
    }

    #[test]
    fn a_host_in_use_stays_until_its_last_client_is_gone() {
        let (dir, ours) = temp_bundle();
        let out = dir.path().join("pids.txt");
        let mut owner = Started(
            helper("helper_leaves_a_used_host_behind")
                .env("FLARE_ORPHAN_TAB_OUT", &out)
                .env("FLARE_CONPTY_DIR", dir.path())
                .spawn()
                .unwrap(),
        );
        until("the tab runs", || out.exists());
        let pids = pids_in(&out);
        let held = EndAll::hold(&pids);
        let (host, shell, ping) = (pids[0], pids[1], pids[2]);

        // A running Flare: its host has a parent, and both programs in the tab are seen as clients.
        assert_eq!(keep_now(host, &ours), Some(Keep::Parent(owner.0.id())));
        let (procs, _) = win::processes(&normal(&ours)).unwrap();
        for p in [shell, ping] {
            let console = procs.iter().find(|r| r.pid == p).map(|r| r.console);
            assert_eq!(console, Some(Console::Host(host)));
        }
        assert_eq!(sweep(&ours), 0);

        // It crashes and the host stays, with the ping still in it.
        std::fs::write(dir.path().join("go"), b"").unwrap();
        assert!(!owner.0.wait().unwrap().success(), "the owner aborts");
        until("the job ends the shell", || !alive(shell));
        assert!(alive(host) && alive(ping));
        assert_eq!(keep_now(host, &ours), Some(Keep::Client(ping)));
        assert_eq!(sweep(&ours), 0);
        // The second look alone keeps it too, as when the first look had missed the ping.
        let wanted = normal(&ours);
        let (procs, _) = win::processes(&wanted).unwrap();
        let mut row = procs.into_iter().find(|p| p.pid == host).unwrap();
        assert!(!win::end_if(&row, &wanted));
        assert!(alive(host), "a host in use is never ended");

        held.end(2);
        until("the ping ends", || !alive(ping));
        // Another creation time is another process with this pid.
        row.created += 1;
        assert!(!win::end_if(&row, &wanted));
        assert!(alive(host));
        let why = keep_now(host, &ours);
        assert_eq!(sweep(&ours), 1, "the host was kept for {why:?}");
        until("the host ends", || !alive(host));
    }
}
