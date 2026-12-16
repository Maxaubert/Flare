//! Limits on the programs in Flare's tabs (`limits.set` and `limits.clear`, 2026-12-16, rule 1682): a hard CPU cap for
//! all of them together, the idle priority class, low memory priority and very low I/O priority, and every one of
//! them put back as it was when the limit goes.
//!
//! - **Who.** The roots are the tabs' shells (the caller hands their pids). Every shell is already in Flare's own
//!   kill-on-close job, which lets what a shell starts break away silently (`pty.rs`), so the shells' programs are in
//!   no job of Flare's. They are put in the limit's own job: one per Flare process, made at the first limit, never
//!   kill-on-close (Flare's end must not end a program the person opened from a tab) and never nested under the shell
//!   job. What a member starts later is a member too, so a build's compilers are held from their first instruction.
//!   The shells themselves are left alone: out of the job (putting them in would nest it under the shell job and make
//!   every program in it end with Flare), and at their own priorities, because Windows hands a parent's idle class,
//!   low memory and very low I/O priority to every child, and a child no walk saw would keep them after off (tested
//!   2026-12-16). Flare's own process, its web views and the plugins' helpers are no shell's children and are never
//!   touched.
//! - **The walk.** While a limit is on, a worker walks the process table once a second: every process whose parent
//!   is a root or a process already found (and that was born after that parent, so a reused pid is no parent) joins
//!   the job and gets the priorities. A program whose parent ended before the walk saw it is missed (a daemon a
//!   build left behind); its own children are not, once it is found.
//! - **As it was.** A process that was running when the limit came on keeps a record of its own priority class,
//!   memory priority and I/O priority (by pid and start time, so a reused pid is never "restored"). When the limit
//!   goes, each recorded process gets its own back, and every other one (born while the limit was on, so it only
//!   inherited the idle class) gets the normal ones. The job stays with no limit: a process cannot leave a job, and
//!   a job with no limit holds nothing back.
//! - **Why Flare holds it.** A job's limits stay while its processes run, even after its last handle closes, and a
//!   closed job's name is gone (tested 2026-12-16), so a plugin's helper that is ended (turned off, updated, crashed)
//!   could never lift them. Flare's window holds the job for as long as it runs; if Flare itself ends, the console
//!   programs end with their tabs.
//!
//! Windows only. Elsewhere [`Limiter::set`] answers [`UNSUPPORTED`].

/// What `limits.set` answers on a system with no limiter.
pub const UNSUPPORTED: &str = "Limits on the tabs' programs are on Windows only.";

/// The lowest and highest CPU cap a caller may ask for, in percent of the whole machine.
pub const CPU_MIN: u8 = 5;
pub const CPU_MAX: u8 = 100;

/// How often the worker walks the process table while a limit is on.
pub const WALK_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// The roots of the walk: the tabs' shells, by pid.
pub type Roots = Box<dyn Fn() -> Vec<u32> + Send + Sync>;

#[cfg(windows)]
pub use imp::*;

#[cfg(not(windows))]
mod none {
    use super::{Roots, UNSUPPORTED};

    /// No limiter on this system: every set is refused with [`UNSUPPORTED`].
    pub struct Limiter;

    impl Limiter {
        pub fn new(_roots: Roots) -> Limiter {
            Limiter
        }

        pub fn set(&self, cpu: Option<u8>) -> Result<(), String> {
            match cpu {
                Some(_) => Err(UNSUPPORTED.to_string()),
                None => Ok(()),
            }
        }

        pub fn supported() -> bool {
            false
        }
    }
}

#[cfg(not(windows))]
pub use none::*;

#[cfg(windows)]
mod imp {
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Condvar, Mutex};

    use windows_sys::Win32::Foundation::{
        CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, NTSTATUS,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
        JOB_OBJECT_CPU_RATE_CONTROL_ENABLE, JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
        JOBOBJECT_CPU_RATE_CONTROL_INFORMATION, JobObjectBasicProcessIdList,
        JobObjectCpuRateControlInformation, QueryInformationJobObject, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        GetPriorityClass, GetProcessInformation, GetProcessTimes, IDLE_PRIORITY_CLASS,
        MEMORY_PRIORITY_INFORMATION, MEMORY_PRIORITY_LOW, MEMORY_PRIORITY_NORMAL,
        NORMAL_PRIORITY_CLASS, OpenProcess, PROCESS_QUERY_INFORMATION,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SET_QUOTA,
        PROCESS_TERMINATE, ProcessMemoryPriority, SetPriorityClass, SetProcessInformation,
    };

    use super::{CPU_MAX, CPU_MIN, Roots, WALK_EVERY};

    /// `ProcessIoPriority` (`PROCESSINFOCLASS` 33) and its values: very low is what background mode uses.
    const PROCESS_IO_PRIORITY: i32 = 33;
    pub const IO_VERY_LOW: u32 = 0;
    pub const IO_NORMAL: u32 = 2;
    /// The longest job process list read at once.
    const PIDS_MAX: usize = 4096;

    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn NtSetInformationProcess(
            process: HANDLE,
            class: i32,
            info: *const core::ffi::c_void,
            len: u32,
        ) -> NTSTATUS;
        fn NtQueryInformationProcess(
            process: HANDLE,
            class: i32,
            info: *mut core::ffi::c_void,
            len: u32,
            ret: *mut u32,
        ) -> NTSTATUS;
    }

    /// A process handle closed when dropped.
    pub struct Proc(HANDLE);

    impl Drop for Proc {
        fn drop(&mut self) {
            // SAFETY: the handle is ours and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    impl Proc {
        /// Opens `pid` to read and set its priorities and to put it in a job. None when it is gone or not ours.
        pub fn open(pid: u32) -> Option<Proc> {
            let access = PROCESS_QUERY_INFORMATION
                | PROCESS_SET_INFORMATION
                | PROCESS_SET_QUOTA
                | PROCESS_TERMINATE;
            // SAFETY: plain values in; a null handle is failure and is checked.
            let h = unsafe { OpenProcess(access, 0, pid) };
            (!h.is_null()).then_some(Proc(h))
        }

        pub fn raw(&self) -> HANDLE {
            self.0
        }

        /// When it started (100 ns since 1601), 0 when unknown.
        pub fn started(&self) -> u64 {
            let mut t = [FILETIME::default(); 4];
            // SAFETY: four live FILETIMEs for the four outputs.
            let ok = unsafe { GetProcessTimes(self.0, &mut t[0], &mut t[1], &mut t[2], &mut t[3]) };
            if ok == 0 {
                return 0;
            }
            (u64::from(t[0].dwHighDateTime) << 32) | u64::from(t[0].dwLowDateTime)
        }

        pub fn class(&self) -> u32 {
            // SAFETY: a live handle with query access.
            unsafe { GetPriorityClass(self.0) }
        }

        pub fn set_class(&self, class: u32) -> bool {
            // SAFETY: a live handle with set access.
            unsafe { SetPriorityClass(self.0, class) != 0 }
        }

        pub fn memory(&self) -> Option<u32> {
            let mut m = MEMORY_PRIORITY_INFORMATION { MemoryPriority: 0 };
            // SAFETY: `m` is a live struct of the size passed.
            let ok = unsafe {
                GetProcessInformation(
                    self.0,
                    ProcessMemoryPriority,
                    (&raw mut m).cast(),
                    size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
                )
            };
            (ok != 0).then_some(m.MemoryPriority)
        }

        pub fn set_memory(&self, p: u32) -> bool {
            let m = MEMORY_PRIORITY_INFORMATION { MemoryPriority: p };
            // SAFETY: `m` is a live struct of the size passed.
            unsafe {
                SetProcessInformation(
                    self.0,
                    ProcessMemoryPriority,
                    (&raw const m).cast(),
                    size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
                ) != 0
            }
        }

        pub fn io(&self) -> Option<u32> {
            let mut v: u32 = 0;
            // SAFETY: `v` is a live u32, the size passed.
            let st = unsafe {
                NtQueryInformationProcess(
                    self.0,
                    PROCESS_IO_PRIORITY,
                    (&raw mut v).cast(),
                    4,
                    std::ptr::null_mut(),
                )
            };
            (st >= 0).then_some(v)
        }

        pub fn set_io(&self, v: u32) -> bool {
            // SAFETY: `v` is a live u32, the size passed.
            let st = unsafe {
                NtSetInformationProcess(self.0, PROCESS_IO_PRIORITY, (&raw const v).cast(), 4)
            };
            st >= 0
        }

        /// Whether it is in `job`.
        pub fn in_job(&self, job: &Job) -> bool {
            let mut r = 0;
            // SAFETY: two live handles and a live out value.
            let ok = unsafe { IsProcessInJob(self.0, job.0, &mut r) };
            ok != 0 && r != 0
        }
    }

    /// The limit's own job: no kill-on-close, no breakaway, a CPU cap while a limit is on.
    pub struct Job(HANDLE);

    // SAFETY: a job handle is a kernel object; the job calls are thread-safe on one handle.
    unsafe impl Send for Job {}
    // SAFETY: as above; the struct holds nothing else.
    unsafe impl Sync for Job {}

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is ours and closed once. The cap was lifted first (see `Limiter`), and a closed job
            // never ends its processes: it has no kill-on-close.
            unsafe { CloseHandle(self.0) };
        }
    }

    impl Job {
        pub fn new() -> std::io::Result<Job> {
            // SAFETY: null attributes and name make an unnamed job with the default security and no limit.
            let h = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if h.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Job(h))
        }

        pub fn raw(&self) -> HANDLE {
            self.0
        }

        /// A hard cap of `cpu` percent of the machine for every process in the job together, or none.
        pub fn set_cap(&self, cpu: Option<u8>) -> std::io::Result<()> {
            let mut info = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION::default();
            if let Some(cpu) = cpu {
                info.ControlFlags =
                    JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP;
                // In hundredths of a percent.
                info.Anonymous.CpuRate = u32::from(cpu.clamp(CPU_MIN, CPU_MAX)) * 100;
            }
            // SAFETY: `info` is a live struct of the size passed.
            let ok = unsafe {
                SetInformationJobObject(
                    self.0,
                    JobObjectCpuRateControlInformation,
                    (&raw const info).cast(),
                    size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
                )
            };
            if ok == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }

        /// The cap in force now, in percent, None for none (tests and the answer).
        pub fn cap(&self) -> Option<u8> {
            let mut info = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION::default();
            // SAFETY: `info` is a live struct of the size passed.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.0,
                    JobObjectCpuRateControlInformation,
                    (&raw mut info).cast(),
                    size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || info.ControlFlags & JOB_OBJECT_CPU_RATE_CONTROL_ENABLE == 0 {
                return None;
            }
            // SAFETY: the hard cap writes `CpuRate`, the union's first member.
            let rate = unsafe { info.Anonymous.CpuRate };
            u8::try_from(rate / 100).ok()
        }

        /// Puts `p` in the job. False when Windows refuses (it is in a job of another tree).
        pub fn assign(&self, p: &Proc) -> bool {
            // SAFETY: both handles are live.
            unsafe { AssignProcessToJobObject(self.0, p.raw()) != 0 }
        }

        /// The processes in the job now.
        pub fn pids(&self) -> Vec<u32> {
            #[repr(C)]
            struct PidList {
                assigned: u32,
                listed: u32,
                ids: [usize; PIDS_MAX],
            }
            let mut list = Box::new(PidList {
                assigned: 0,
                listed: 0,
                ids: [0; PIDS_MAX],
            });
            // SAFETY: `list` has the layout of JOBOBJECT_BASIC_PROCESS_ID_LIST with room for PIDS_MAX ids.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.0,
                    JobObjectBasicProcessIdList,
                    std::ptr::from_mut(list.as_mut()).cast(),
                    size_of::<PidList>() as u32,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Vec::new();
            }
            let n = (list.listed as usize).min(PIDS_MAX);
            list.ids[..n]
                .iter()
                .filter_map(|&p| u32::try_from(p).ok())
                .collect()
        }
    }

    /// One row of the process table: pid and parent.
    #[derive(Clone, Copy, Debug)]
    pub struct Row {
        pub pid: u32,
        pub parent: u32,
    }

    /// When `pid` started (100 ns since 1601), 0 when it cannot be read.
    pub fn started_of(pid: u32) -> u64 {
        // SAFETY: plain values in; a null handle is failure and is checked.
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h.is_null() {
            return 0;
        }
        let p = Proc(h);
        p.started()
    }

    /// The process table now.
    pub fn table() -> Vec<Row> {
        // SAFETY: a snapshot of every process; failure is the invalid handle and is checked.
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        // SAFETY: the snapshot is live and `e` has its size set.
        let mut more = unsafe { Process32FirstW(snap, &mut e) } != 0;
        while more {
            out.push(Row {
                pid: e.th32ProcessID,
                parent: e.th32ParentProcessID,
            });
            // SAFETY: as above.
            more = unsafe { Process32NextW(snap, &mut e) } != 0;
        }
        // SAFETY: ours, closed once.
        unsafe { CloseHandle(snap) };
        out
    }

    /// The descendants of `roots` in `rows`, nearest first. A child must have started after its parent (a reused pid
    /// is no parent): `started` gives a start time, 0 when unknown (then it is taken).
    pub fn descendants(rows: &[Row], roots: &[u32], started: &dyn Fn(u32) -> u64) -> Vec<u32> {
        let mut by_parent: HashMap<u32, Vec<u32>> = HashMap::new();
        for r in rows {
            if r.pid != 0 && r.pid != r.parent {
                by_parent.entry(r.parent).or_default().push(r.pid);
            }
        }
        let mut seen: HashSet<u32> = roots.iter().copied().collect();
        let mut out = Vec::new();
        let mut queue: Vec<u32> = roots.to_vec();
        let mut i = 0;
        while i < queue.len() {
            let parent = queue[i];
            i += 1;
            let born = started(parent);
            for &child in by_parent.get(&parent).map(Vec::as_slice).unwrap_or(&[]) {
                if seen.contains(&child) {
                    continue;
                }
                let c = started(child);
                if born != 0 && c != 0 && c < born {
                    continue;
                }
                seen.insert(child);
                out.push(child);
                queue.push(child);
            }
        }
        out
    }

    /// A process's own priorities, kept to put back.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Own {
        pub started: u64,
        pub class: u32,
        pub memory: Option<u32>,
        pub io: Option<u32>,
    }

    /// What the limit holds: the job, the cap and the records, and when the limit came on.
    pub struct Hold {
        pub job: Job,
        pub cap: Option<u8>,
        /// When the limit came on (process start-time units): a process older than this is recorded.
        pub(super) on_since: u64,
        own: HashMap<u32, Own>,
        /// The processes touched while on, by pid with their start time (to put back the ones that are not recorded,
        /// and never a later process that got the pid).
        pub(super) touched: HashMap<u32, u64>,
    }

    /// Now, in the units of a process's start time.
    fn now_filetime() -> u64 {
        let d = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        // 1601 to 1970 in 100 ns units.
        11_644_473_600_u64 * 10_000_000 + u64::try_from(d.as_nanos() / 100).unwrap_or(0)
    }

    impl Hold {
        pub fn new() -> std::io::Result<Hold> {
            Ok(Hold {
                job: Job::new()?,
                cap: None,
                on_since: 0,
                own: HashMap::new(),
                touched: HashMap::new(),
            })
        }

        /// Turns the limit on (or changes its cap) and holds the roots and their trees back now.
        pub fn on(&mut self, cpu: u8, roots: &[u32]) -> std::io::Result<()> {
            if self.cap.is_none() {
                self.on_since = now_filetime();
            }
            self.job.set_cap(Some(cpu))?;
            self.cap = Some(cpu);
            self.walk(roots);
            Ok(())
        }

        /// One walk while on: every program under a root joins the job and gets the priorities; the roots are left
        /// alone. A process is recorded at its first sight if it was running before the limit came on.
        pub fn walk(&mut self, roots: &[u32]) {
            if self.cap.is_none() {
                return;
            }
            let rows = table();
            let live_roots: Vec<u32> = roots
                .iter()
                .copied()
                .filter(|r| rows.iter().any(|x| x.pid == *r))
                .collect();
            // The shells themselves are left as they are: Windows hands a parent's idle class, low memory and very
            // low I/O priority to every child it starts, so a shell held back would give them to a program no walk
            // ever sees (one that comes in the last second, or whose parent ends at once, as `code .` and `start`
            // do), and that program would keep them after off (tested 2026-12-16).
            let under = descendants(&rows, &live_roots, &started_of);
            for pid in under {
                self.hold_one(pid, true);
            }
            // The job's own members (those a member started, which no walk may see as a child of a root).
            for pid in self.job.pids() {
                self.hold_one(pid, false);
            }
        }

        fn hold_one(&mut self, pid: u32, join: bool) {
            let Some(p) = Proc::open(pid) else { return };
            let started = p.started();
            if self.touched.get(&pid) != Some(&started) {
                if started != 0 && started < self.on_since {
                    self.own.insert(
                        pid,
                        Own {
                            started,
                            class: p.class(),
                            memory: p.memory(),
                            io: p.io(),
                        },
                    );
                } else {
                    self.own.remove(&pid);
                }
                self.touched.insert(pid, started);
            }
            if join && !p.in_job(&self.job) {
                // Refused when it is in a job of another tree: it still gets the priorities.
                let _ = self.job.assign(&p);
            }
            if p.class() != IDLE_PRIORITY_CLASS {
                p.set_class(IDLE_PRIORITY_CLASS);
            }
            if p.memory() != Some(MEMORY_PRIORITY_LOW) {
                p.set_memory(MEMORY_PRIORITY_LOW);
            }
            if p.io() != Some(IO_VERY_LOW) {
                p.set_io(IO_VERY_LOW);
            }
        }

        /// Lifts the limit: no cap, and every process touched or in the job back as it was (its own record), else the
        /// normal priorities.
        pub fn off(&mut self) -> std::io::Result<()> {
            let r = self.job.set_cap(None);
            // The job's members are ours whatever their pid (0: no start time to match).
            let mut pids: HashMap<u32, u64> = std::mem::take(&mut self.touched);
            for pid in self.job.pids() {
                pids.insert(pid, 0);
            }
            for (pid, seen) in pids {
                let Some(p) = Proc::open(pid) else { continue };
                let started = p.started();
                // A touched process that ended, its pid now another's: that one is left as it is.
                if seen != 0 && started != seen {
                    continue;
                }
                let own = self.own.get(&pid).copied().filter(|o| o.started == started);
                match own {
                    Some(o) => {
                        p.set_class(o.class);
                        p.set_memory(o.memory.unwrap_or(MEMORY_PRIORITY_NORMAL));
                        p.set_io(o.io.unwrap_or(IO_NORMAL));
                    }
                    None => {
                        p.set_class(NORMAL_PRIORITY_CLASS);
                        p.set_memory(MEMORY_PRIORITY_NORMAL);
                        p.set_io(IO_NORMAL);
                    }
                }
            }
            self.own.clear();
            self.cap = None;
            r
        }
    }

    /// The window's limiter: what is asked, and a worker that does the work and walks once a second while a limit is
    /// on. Nothing is walked or set on the caller's thread: a set only notes what is wanted.
    pub struct Limiter {
        shared: Arc<Shared>,
    }

    struct Shared {
        st: Mutex<State>,
        cv: Condvar,
    }

    struct State {
        /// Given to the worker when it starts.
        roots: Option<Roots>,
        want: Option<u8>,
        running: bool,
        stop: bool,
        /// The cap the worker has put on, read back from the job.
        applied: Option<u8>,
        /// The worker could not make the job: the next set says so.
        error: Option<String>,
    }

    impl Limiter {
        pub fn new(roots: Roots) -> Limiter {
            Limiter {
                shared: Arc::new(Shared {
                    st: Mutex::new(State {
                        roots: Some(roots),
                        want: None,
                        running: false,
                        stop: false,
                        applied: None,
                        error: None,
                    }),
                    cv: Condvar::new(),
                }),
            }
        }

        pub fn supported() -> bool {
            true
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, State> {
            self.shared.st.lock().unwrap_or_else(|e| e.into_inner())
        }

        /// Asks for a cap (`Some`, clamped to 5..100) or none. Answers at once; the worker applies it within a moment.
        /// Err only when the limit's job could not be made.
        pub fn set(&self, cpu: Option<u8>) -> Result<(), String> {
            let mut st = self.lock();
            if let Some(e) = st.error.take() {
                return Err(e);
            }
            st.want = cpu.map(|c| c.clamp(CPU_MIN, CPU_MAX));
            if !st.running && st.want.is_some() {
                let Some(roots) = st.roots.take() else {
                    return Err("the limiter has stopped".into());
                };
                st.running = true;
                let shared = Arc::clone(&self.shared);
                let spawned = std::thread::Builder::new()
                    .name("flare-limits".into())
                    .spawn(move || worker(&shared, &roots));
                if let Err(e) = spawned {
                    st.running = false;
                    return Err(format!("the limiter could not start: {e}"));
                }
            }
            self.shared.cv.notify_all();
            Ok(())
        }

        /// The cap the worker has put on now.
        pub fn applied(&self) -> Option<u8> {
            self.lock().applied
        }
    }

    impl Drop for Limiter {
        /// Flare quits: the worker lifts the limit before it ends (waited for, at most 2 s), so no program the person
        /// opened from a tab stays held back.
        fn drop(&mut self) {
            let mut st = self.lock();
            st.stop = true;
            self.shared.cv.notify_all();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while st.running {
                let left = until.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    break;
                }
                st = self
                    .shared
                    .cv
                    .wait_timeout(st, left) // sync-ok: the limiter's drop at quit waits for its own worker, 2 s at most
                    .map(|(g, _)| g)
                    .unwrap_or_else(|e| e.into_inner().0);
            }
        }
    }

    fn worker(shared: &Shared, roots: &Roots) {
        let mut hold: Option<Hold> = None;
        loop {
            let (want, stop) = {
                let st = shared.st.lock().unwrap_or_else(|e| e.into_inner());
                (st.want, st.stop)
            };
            let want = if stop { None } else { want };
            if hold.is_none() && want.is_some() {
                match Hold::new() {
                    Ok(h) => hold = Some(h),
                    Err(e) => {
                        let mut st = shared.st.lock().unwrap_or_else(|e| e.into_inner());
                        st.error = Some(format!("the limit's job could not be made: {e}"));
                        st.want = None;
                        continue;
                    }
                }
            }
            if let Some(h) = hold.as_mut() {
                match (want, h.cap) {
                    (Some(c), Some(now)) if c == now => h.walk(&roots()),
                    (Some(c), _) => {
                        if let Err(e) = h.on(c, &roots()) {
                            log::warn!("limits: the cap could not be set: {e}");
                        }
                    }
                    (None, Some(_)) => {
                        if let Err(e) = h.off() {
                            log::warn!("limits: the cap could not be lifted: {e}");
                        }
                    }
                    (None, None) => {}
                }
            }
            let mut st = shared.st.lock().unwrap_or_else(|e| e.into_inner());
            st.applied = hold.as_ref().and_then(|h| h.job.cap());
            if stop {
                st.running = false;
                shared.cv.notify_all();
                return;
            }
            // Wake for a change of what is wanted, or walk again in a second while on. A stop that came while this
            // pass worked (its wake-up was missed) is taken now, not after the wait: the quit waits 2 s at most.
            if st.want == want && !st.stop {
                let wait = if want.is_some() {
                    WALK_EVERY
                } else {
                    std::time::Duration::from_secs(3600)
                };
                let _ = shared.cv.wait_timeout(st, wait); // sync-ok: the limiter's own worker thread, never the UI thread
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, MEMORY_PRIORITY_LOW,
        MEMORY_PRIORITY_NORMAL, NORMAL_PRIORITY_CLASS,
    };

    const NO_WINDOW: u32 = 0x0800_0000;

    /// A dummy tree of our own: `cmd` (the root) waiting on `ping` (its program), both headless.
    // The child is handed to the caller, which ends and waits for it in `end`.
    #[allow(clippy::zombie_processes)]
    fn tree() -> (Child, u32) {
        let mut child = Command::new("cmd.exe")
            .args(["/d", "/c", "ping -n 60 127.0.0.1 >nul"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(NO_WINDOW)
            .spawn()
            .expect("cmd starts");
        let root = child.id();
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let kids = descendants(&table(), &[root], &|_| 0);
            if let Some(&k) = kids.first() {
                return (child, k);
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait(); // sync-ok: test code only
                panic!("ping never started under cmd");
            }
            std::thread::sleep(Duration::from_millis(20)); // sync-ok: test code only
        }
    }

    /// Ends what the test started, by pid only.
    fn end(mut child: Child, kid: u32) {
        if let Some(p) = Proc::open(kid) {
            // SAFETY: a live handle to our own dummy, opened with terminate access.
            unsafe { windows_sys::Win32::System::Threading::TerminateProcess(p.raw(), 1) };
        }
        let _ = child.kill();
        let _ = child.wait(); // sync-ok: test code only
    }

    /// Rule 1682: on, the root's program gets the idle class, low memory and very low I/O and joins the job, which has
    /// the hard cap, and the root itself is left as it was; off, the cap is gone and each is as it was (the program's
    /// own below-normal class back).
    #[test]
    fn a_limit_holds_a_tree_back_and_off_puts_each_back_as_it_was() {
        let (child, kid) = tree();
        let root = child.id();
        let k = Proc::open(kid).expect("open ping");
        assert!(k.set_class(BELOW_NORMAL_PRIORITY_CLASS));
        // Its own memory and I/O priority: the test runner's (normal here, lower on a CI runner).
        let (k_mem, k_io) = (k.memory(), k.io());
        let r = Proc::open(root).expect("open cmd");
        let (root_class, root_mem, root_io) = (r.class(), r.memory(), r.io());
        // The root starts at whatever the test runner has (normal here, below normal on a CI runner).
        assert_ne!(root_class, IDLE_PRIORITY_CLASS);
        // A moment, so both started before the limit came on.
        std::thread::sleep(Duration::from_millis(20)); // sync-ok: test code only

        let mut h = Hold::new().expect("job");
        h.on(25, &[root]).expect("on");
        assert_eq!(h.job.cap(), Some(25));
        assert!(k.in_job(&h.job), "the program joins the job");
        assert!(!r.in_job(&h.job), "the root stays out of it");
        assert_eq!(k.class(), IDLE_PRIORITY_CLASS);
        assert_eq!(k.memory(), Some(MEMORY_PRIORITY_LOW));
        assert_eq!(k.io(), Some(IO_VERY_LOW));
        assert_eq!(
            (r.class(), r.memory(), r.io()),
            (root_class, root_mem, root_io),
            "the root (a tab's shell) is left as it was"
        );
        // A changed cap is the new one.
        h.on(10, &[root]).expect("on again");
        assert_eq!(h.job.cap(), Some(10));

        h.off().expect("off");
        assert_eq!(h.job.cap(), None);
        assert_eq!(k.class(), BELOW_NORMAL_PRIORITY_CLASS, "its own class back");
        assert_eq!(
            (k.memory(), k.io()),
            (k_mem, k_io),
            "its own memory and I/O back"
        );
        assert_eq!(
            (r.class(), r.memory(), r.io()),
            (root_class, root_mem, root_io)
        );
        end(child, kid);
    }

    /// A program that joins while the limit is on (a new tab's shell, a command run then) is held at the next walk,
    /// and gets the normal priorities when the limit goes, not the idle class it may have inherited.
    #[test]
    fn a_program_that_comes_while_on_is_held_and_then_gets_the_normal_priorities() {
        let mut h = Hold::new().expect("job");
        h.on(50, &[]).expect("on");
        let (child, kid) = tree();
        let root = child.id();
        h.walk(&[root]);
        let k = Proc::open(kid).expect("open ping");
        assert!(k.in_job(&h.job));
        assert_eq!(k.class(), IDLE_PRIORITY_CLASS);
        h.off().expect("off");
        assert_eq!(k.class(), NORMAL_PRIORITY_CLASS);
        assert_eq!(k.memory(), Some(MEMORY_PRIORITY_NORMAL));
        assert_eq!(k.io(), Some(IO_NORMAL));
        // Off, a walk holds nothing.
        h.walk(&[root]);
        assert_eq!(k.class(), NORMAL_PRIORITY_CLASS);
        end(child, kid);
    }

    /// Ends a dummy of ours by pid.
    fn end_pid(pid: u32) {
        if let Some(p) = Proc::open(pid) {
            // SAFETY: a live handle to our own dummy, opened with terminate access.
            unsafe { windows_sys::Win32::System::Threading::TerminateProcess(p.raw(), 1) };
        }
    }

    /// Rule 1682: a program a tab's shell starts while the limit is on, and that no walk saw before the limit went (it
    /// came in the last second, or its parent ended at once, as `code .` or `start` do), is not left at the idle class
    /// after off. Windows hands a parent's idle class to every child, so the shells themselves never take it.
    #[test]
    fn a_program_no_walk_saw_is_not_left_idle_after_off() {
        // The shell (`root`) starts an inner cmd that starts `waitfor` and ends a second later, leaving it an orphan,
        // then a last `ping`. Each is found through its parent only, so nothing but this test's own is ended.
        let tag = format!("FlareLimits{}", std::process::id());
        let mut root = Command::new("cmd.exe")
            .raw_arg(format!(
                "/d /c \"ping -n 2 127.0.0.1 >nul & cmd /d /c start \"\" /b waitfor.exe /t 30 {tag} ^& ping -n 2 127.0.0.1 ^>nul & ping -n 30 127.0.0.1 >nul\""
            ))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(NO_WINDOW)
            .spawn()
            .expect("cmd starts");
        let rid = root.id();
        // What a child of the shell gets from it when nothing holds it back (the test runner's own: normal here,
        // below normal on a CI runner).
        let shell = Proc::open(rid).map(|p| (p.class(), p.memory(), p.io()));
        std::thread::sleep(Duration::from_millis(200)); // sync-ok: test code only
        let mut h = Hold::new().expect("job");
        h.on(25, &[rid]).expect("on");
        let after = |p: u32| started_of(p) > h.on_since;
        // Polled with no walk: the inner cmd's children while it runs, then, once it has ended, the one of them still
        // running (the orphan) and the shell's last program.
        let until = Instant::now() + Duration::from_secs(20);
        let mut inner: Option<u32> = None;
        let mut its: HashSet<u32> = HashSet::new();
        let (orphan, late) = loop {
            assert!(Instant::now() < until, "the dummies never started");
            std::thread::sleep(Duration::from_millis(20)); // sync-ok: test code only
            let rows = table();
            let alive = |p: u32| rows.iter().any(|r| r.pid == p);
            if inner.is_none() {
                inner = rows
                    .iter()
                    .find(|r| {
                        r.parent == rid
                            && after(r.pid)
                            && descendants(&rows, &[r.pid], &started_of).len() >= 2
                    })
                    .map(|r| r.pid);
            }
            let Some(i) = inner else { continue };
            if alive(i) {
                its.extend(descendants(&rows, &[i], &started_of));
                continue;
            }
            let orphan = its.iter().copied().find(|&p| alive(p));
            let late = rows
                .iter()
                .find(|r| r.parent == rid && r.pid != i && after(r.pid))
                .map(|r| r.pid);
            if let (Some(o), Some(l)) = (orphan, late) {
                break (o, l);
            }
        };
        h.off().expect("off");
        let classes: Vec<(u32, Option<u32>, Option<u32>)> = [orphan, late]
            .iter()
            .map(|&p| Proc::open(p).map_or((0, None, None), |p| (p.class(), p.memory(), p.io())))
            .collect();
        end_pid(orphan);
        end_pid(late);
        let _ = root.kill();
        let _ = root.wait(); // sync-ok: test code only
        let shell = shell.expect("open the shell");
        assert_ne!(shell.0, IDLE_PRIORITY_CLASS);
        assert_eq!(
            classes, [shell; 2],
            "the orphan and the shell's late program have the shell's own priorities"
        );
    }

    /// Rule 1682: a process the limit touched ends while on and a later one, not the tabs', gets its pid (a game, say,
    /// at its own class): off leaves the later one as it is.
    #[test]
    fn off_never_resets_a_later_process_that_got_a_touched_pid() {
        let (child, kid) = tree();
        let k = Proc::open(kid).expect("open ping");
        assert!(k.set_class(BELOW_NORMAL_PRIORITY_CLASS));
        let mut h = Hold::new().expect("job");
        h.on(25, &[]).expect("on");
        // As if a process that started at time 1 had the pid when a walk touched it.
        h.touched.insert(kid, 1);
        h.off().expect("off");
        let class = k.class();
        end(child, kid);
        assert_eq!(class, BELOW_NORMAL_PRIORITY_CLASS);
    }

    /// A pid reused by a process older than the parent is no child; a child is found through its parent.
    #[test]
    fn descendants_follow_parents_and_skip_a_reused_pid() {
        let rows = [
            Row { pid: 1, parent: 0 },
            Row { pid: 2, parent: 1 },
            Row { pid: 3, parent: 2 },
            Row { pid: 4, parent: 1 },
            Row { pid: 5, parent: 9 },
        ];
        let born = |p: u32| match p {
            1 => 100,
            2 => 110,
            3 => 120,
            4 => 50,
            _ => 0,
        };
        assert_eq!(descendants(&rows, &[1], &born), [2, 3]);
        assert!(descendants(&rows, &[7], &born).is_empty());
    }

    /// The limiter's worker applies a cap and lifts it, off the caller's thread; a cap outside 5..100 is clamped.
    #[test]
    fn the_limiter_applies_and_lifts_on_its_worker() {
        let l = Limiter::new(Box::new(Vec::new));
        let wait = |want: Option<u8>| {
            let until = Instant::now() + Duration::from_secs(5);
            while l.applied() != want {
                assert!(Instant::now() < until, "never {want:?}");
                std::thread::sleep(Duration::from_millis(10)); // sync-ok: test code only
            }
        };
        l.set(Some(25)).unwrap();
        wait(Some(25));
        l.set(Some(200)).unwrap();
        wait(Some(CPU_MAX));
        l.set(None).unwrap();
        wait(None);
    }
}
