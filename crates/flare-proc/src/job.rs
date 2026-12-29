//! Windows: a helper program that ends with Flare (rule 1053), the Windows match for [`crate`]'s macOS `guard`.
//!
//! The helper goes into a kill-on-close job object of its own: when Flare lets the [`Guard`] go, or Flare's process
//! ends in any way (a crash included, since Windows closes a dead process's handles), the job's last handle closes and
//! Windows ends every process in it, the helper and anything it started after it joined. Lifted from
//! `flare-dictation/src/job.rs` (Android plan PR A2: the emu host is guarded this way).
//!
//! A process the helper starts with `CREATE_BREAKAWAY_FROM_JOB` leaves the job (the job allows it), for the rare child
//! that must outlive the helper.

use std::io;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, GetExitCodeProcess, OpenProcess, OpenThread,
    PROCESS_QUERY_LIMITED_INFORMATION, ResumeThread, THREAD_SUSPEND_RESUME,
};

/// `CREATE_NO_WINDOW`: a console program started with it gets no console window (rule 1370: nothing Flare starts
/// shows a window).
pub const NO_WINDOW: u32 = 0x0800_0000;
/// `CREATE_BREAKAWAY_FROM_JOB`.
pub const BREAKAWAY: u32 = 0x0100_0000;
/// `CREATE_NEW_PROCESS_GROUP`.
pub const NEW_GROUP: u32 = 0x0000_0200;

/// A kill-on-close job object. Dropping it closes the handle, which ends every process in it.
struct Job {
    handle: HANDLE,
}

// SAFETY: a job handle is a kernel object; the Win32 job calls are thread-safe on one handle.
unsafe impl Send for Job {}
// SAFETY: as above; the struct holds no other state.
unsafe impl Sync for Job {}

impl Job {
    fn new() -> io::Result<Job> {
        // SAFETY: null attributes and a null name make an unnamed job with the default security.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Job { handle };
        // SAFETY: zeroed is a valid value for this plain C struct; two flags are set below.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        // SAFETY: `job.handle` is the live job just made; the pointer and size describe `info`, which outlives the call.
        let ok = unsafe {
            SetInformationJobObject(
                job.handle,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                    .unwrap_or(0),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    fn contains(&self, pid: u32) -> bool {
        // SAFETY: OpenProcess returns a handle or null; a handle is used for one query and closed once.
        unsafe {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if p.is_null() {
                return false;
            }
            let mut inside = 0;
            let asked = IsProcessInJob(p, self.handle, &mut inside);
            CloseHandle(p);
            asked != 0 && inside != 0
        }
    }

    /// How many processes of the job have not ended. `None` when Windows does not say.
    fn active(&self) -> Option<u32> {
        // SAFETY: a zeroed accounting record is a valid buffer; its size is passed.
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: the job handle is live; the pointer and size describe `info`.
        let ok = unsafe {
            QueryInformationJobObject(
                self.handle,
                JobObjectBasicAccountingInformation,
                std::ptr::from_mut(&mut info).cast(),
                u32::try_from(std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>())
                    .unwrap_or(0),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(info.ActiveProcesses)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateJobObjectW and is closed once, here.
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

/// Flare's hold on a guarded helper. Dropping it, or [`Guard::release`], ends the helper and its job's processes; so
/// does Flare's exit, however it happens.
pub struct Guard {
    job: Option<Job>,
}

impl std::fmt::Debug for Guard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Guard")
            .field("held", &self.job.is_some())
            .finish()
    }
}

impl Guard {
    /// Lets the helper go: Windows ends every process in its job now.
    pub fn release(&mut self) {
        self.job = None;
    }

    /// Whether process `pid` is in this guard's job.
    pub fn holds(&self, pid: u32) -> bool {
        self.job.as_ref().is_some_and(|j| j.contains(pid))
    }

    /// Ends every process in the job now and keeps the job, so [`Guard::empty`] can say when they are gone. No wait.
    pub fn end(&self) {
        if let Some(j) = &self.job {
            // SAFETY: the job handle is live for as long as `j`.
            unsafe {
                TerminateJobObject(j.handle, 1);
            }
        }
    }

    /// Whether every process of the job has ended (also when Windows does not say, or once released).
    pub fn empty(&self) -> bool {
        self.job
            .as_ref()
            .and_then(Job::active)
            .is_none_or(|n| n == 0)
    }
}

/// Puts a just-started helper into a kill-on-close job of its own. Start it with [`NO_WINDOW`]. A child it started
/// before this call is not in the job (the emu host starts nothing until Flare's first request).
pub fn guard_child(child: &Child) -> io::Result<Guard> {
    join(Job::new()?, child)
}

fn join(job: Job, child: &Child) -> io::Result<Guard> {
    // SAFETY: both handles are live: the job is ours, the process handle is owned by `child`.
    let ok = unsafe { AssignProcessToJobObject(job.handle, child.as_raw_handle().cast()) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Guard { job: Some(job) })
}

/// Starts `cmd` with no window, in a kill-on-close job of its own from its first instruction on: it is made suspended,
/// joins the job and only then runs, so nothing it starts is left out. This owns the command's creation flags.
///
/// The job is made first, so a Flare that dies leaves the suspended program behind only between these two calls: its
/// start and its joining. A start inside the job (`PROC_THREAD_ATTRIBUTE_JOB_LIST`) would close that too, but the
/// standard library's way to it is not stable (rust issue 114854, Rust 1.99), and a `CreateProcessW` of our own would
/// have to do again how it quotes the arguments of a `.cmd` program.
pub fn start_held(cmd: &mut Command) -> io::Result<(Child, Guard)> {
    let job = Job::new()?;
    let mut child = cmd.creation_flags(NO_WINDOW | CREATE_SUSPENDED).spawn()?;
    let held = join(job, &child).and_then(|g| resume(child.id()).map(|()| g));
    match held {
        Ok(g) => Ok((child, g)),
        Err(e) => {
            // Still suspended, and maybe in no job.
            let _ = child.kill();
            Err(e)
        }
    }
}

/// Lets the threads of a process that was started suspended run. An error when there were none.
fn resume(pid: u32) -> io::Result<()> {
    // SAFETY: a snapshot of every thread; the handle is checked here and closed below.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snap == INVALID_HANDLE_VALUE || snap.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a zeroed THREADENTRY32 with its size set is what Thread32First expects.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = u32::try_from(std::mem::size_of::<THREADENTRY32>()).unwrap_or(0);
    let mut resumed = false;
    // SAFETY: `snap` is a live snapshot and `entry` a valid, sized buffer.
    let mut more = unsafe { Thread32First(snap, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: OpenThread returns a handle or null; a handle is used once and closed.
            unsafe {
                let t = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if !t.is_null() {
                    resumed |= ResumeThread(t) != u32::MAX;
                    CloseHandle(t);
                }
            }
        }
        // SAFETY: as for Thread32First.
        more = unsafe { Thread32Next(snap, &mut entry) } != 0;
    }
    // SAFETY: the snapshot handle is closed once.
    unsafe {
        CloseHandle(snap);
    }
    if resumed {
        Ok(())
    } else {
        Err(io::Error::other(
            "no thread of the program could be resumed",
        ))
    }
}

/// Whether process `pid` still runs.
pub fn pid_alive(pid: u32) -> bool {
    // SAFETY: OpenProcess returns a handle or null; a handle is used for one query and closed once.
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return false;
        }
        let mut code = 0u32;
        let asked = GetExitCodeProcess(p, &mut code);
        CloseHandle(p);
        asked != 0 && code == STILL_ACTIVE as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    fn ping() -> Child {
        Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .creation_flags(NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("ping starts")
    }

    fn gone_soon(c: &mut Child) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(10) {
            if c.try_wait().expect("try_wait").is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// Rule 1053 on Windows: a guarded helper ends when Flare lets it go, and only then.
    #[test]
    fn a_guarded_helper_ends_with_its_guard() {
        let mut c = ping();
        let mut g = guard_child(&c).expect("a guard");
        assert!(g.holds(c.id()));
        assert!(pid_alive(c.id()));
        std::thread::sleep(Duration::from_millis(200));
        assert!(c.try_wait().unwrap().is_none(), "it runs while held");
        g.release();
        assert!(gone_soon(&mut c), "it outlived its guard");
        assert!(!pid_alive(c.id()));
        // Dropping the guard ends it too.
        let mut c = ping();
        let g = guard_child(&c).expect("a guard");
        drop(g);
        assert!(gone_soon(&mut c));
        assert!(!pid_alive(u32::MAX - 1));
        assert!(format!("{:?}", guard_child(&ping()).unwrap()).contains("held: true"));
    }

    /// A held start takes in what the program starts at once, and the job says when all of it is gone.
    #[test]
    fn a_held_start_holds_the_whole_tree_and_says_when_it_is_gone() {
        let mut cmd = Command::new("cmd");
        cmd.args(["/c", "ping -n 60 127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut c, g) = start_held(&mut cmd).expect("a held start");
        let active = || g.job.as_ref().and_then(Job::active);
        let started = Instant::now();
        while active().is_none_or(|n| n < 2) {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "{:?}",
                active()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!g.empty());
        g.end();
        assert!(gone_soon(&mut c));
        let started = Instant::now();
        while !g.empty() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "what it started lives on"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
