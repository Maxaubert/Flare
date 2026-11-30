//! The quick view's RAM and CPU (issue #354, rule 1407): read every 2 s on a worker thread (rule 34), and only while
//! the card or the popover shows one of them. Windows: `GlobalMemoryStatusEx` and `GetSystemTimes`. macOS:
//! `host_statistics64`, `host_statistics` and `sysctl hw.memsize`. Elsewhere nothing is read and both stay "–".

use std::sync::mpsc;
use std::time::Duration;

/// How often the worker reads.
pub const EVERY: Duration = Duration::from_secs(2);

/// One reading: RAM (used, total) in bytes, and the CPU's busy share since the last reading (none on the first).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PcReading {
    pub ram: Option<(u64, u64)>,
    pub cpu: Option<f32>,
}

/// The CPU's tick counters, busy and in all, since boot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuTicks {
    pub busy: u64,
    pub total: u64,
}

/// The busy share between two tick readings, 0 to 1; none when no time passed.
pub fn cpu_share(before: CpuTicks, now: CpuTicks) -> Option<f32> {
    let total = now.total.checked_sub(before.total)?;
    let busy = now.busy.checked_sub(before.busy)?;
    (total > 0).then(|| (busy as f64 / total as f64).clamp(0.0, 1.0) as f32)
}

/// The worker, started and stopped by the window. Under `cfg(test)` no thread is started: the tests post readings.
pub struct PcSampler {
    post: std::sync::Arc<dyn Fn(PcReading) + Send + Sync>,
    stop: Option<mpsc::Sender<()>>,
    running: bool,
}

impl PcSampler {
    pub fn new(post: std::sync::Arc<dyn Fn(PcReading) + Send + Sync>) -> Self {
        Self {
            post,
            stop: None,
            running: false,
        }
    }

    /// Whether the window wants readings now.
    pub fn running(&self) -> bool {
        self.running
    }

    /// Starts the worker (it reads at once, then every 2 s) or stops it. A second call with the same value is a
    /// no-op.
    pub fn set_running(&mut self, on: bool) {
        if on == self.running {
            return;
        }
        self.running = on;
        if !on {
            // Dropping the sender wakes the worker out of its wait: it ends.
            self.stop = None;
            return;
        }
        if cfg!(test) {
            return;
        }
        let (tx, rx) = mpsc::channel::<()>();
        self.stop = Some(tx);
        let post = std::sync::Arc::clone(&self.post);
        let spawned = std::thread::Builder::new()
            .name("flare-pc-stats".into())
            .spawn(move || {
                let mut last = read_cpu_ticks();
                post(PcReading {
                    ram: read_ram(),
                    cpu: None,
                });
                while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(EVERY) {
                    let now = read_cpu_ticks();
                    let cpu = match (last, now) {
                        (Some(a), Some(b)) => cpu_share(a, b),
                        _ => None,
                    };
                    last = now;
                    post(PcReading {
                        ram: read_ram(),
                        cpu,
                    });
                }
            });
        if let Err(e) = spawned {
            log::warn!("the quick view's PC sampler did not start: {e}");
            self.stop = None;
        }
    }
}

impl Drop for PcSampler {
    fn drop(&mut self) {
        self.stop = None;
    }
}

/// RAM in use and installed, in bytes.
#[cfg(windows)]
pub fn read_ram() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: a zeroed MEMORYSTATUSEX with its length set is the documented input of the call.
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut m) == 0 || m.ullTotalPhys == 0 {
            return None;
        }
        Some((
            m.ullTotalPhys.saturating_sub(m.ullAvailPhys),
            m.ullTotalPhys,
        ))
    }
}

/// The CPU's ticks: kernel time counts idle time too, so busy is kernel plus user less idle.
#[cfg(windows)]
pub fn read_cpu_ticks() -> Option<CpuTicks> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetSystemTimes;
    let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    // SAFETY: three FILETIMEs on the stack the call writes; all zeros is a valid value.
    unsafe {
        let mut idle: FILETIME = std::mem::zeroed();
        let mut kernel: FILETIME = std::mem::zeroed();
        let mut user: FILETIME = std::mem::zeroed();
        if GetSystemTimes(&mut idle, &mut kernel, &mut user) == 0 {
            return None;
        }
        let total = ticks(kernel).saturating_add(ticks(user));
        Some(CpuTicks {
            busy: total.saturating_sub(ticks(idle)),
            total,
        })
    }
}

/// RAM in use (app memory, wired and compressed, as Activity Monitor counts it) and installed, in bytes.
#[cfg(target_os = "macos")]
pub fn read_ram() -> Option<(u64, u64)> {
    let total = flare_proc::installed_ram()?;
    // SAFETY: `vm` is plain data the call fills; `count` says how many integers it holds.
    let vm = unsafe {
        let mut vm: libc::vm_statistics64 = std::mem::zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        #[allow(deprecated)] // libc points at the mach2 crate; the call is the same
        let host = libc::mach_host_self();
        let r =
            libc::host_statistics64(host, libc::HOST_VM_INFO64, (&raw mut vm).cast(), &mut count);
        if r != libc::KERN_SUCCESS {
            return None;
        }
        vm
    };
    // SAFETY: no arguments; a negative answer is handled.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let page = u64::try_from(page).ok().filter(|p| *p > 0)?;
    let app = u64::from(vm.internal_page_count).saturating_sub(u64::from(vm.purgeable_count));
    let pages = app + u64::from(vm.wire_count) + u64::from(vm.compressor_page_count);
    Some((pages.saturating_mul(page).min(total), total))
}

/// The CPU's ticks over every core: user, system and nice are busy.
#[cfg(target_os = "macos")]
pub fn read_cpu_ticks() -> Option<CpuTicks> {
    // SAFETY: `load` is plain data the call fills; `count` says how many integers it holds.
    unsafe {
        let mut load: libc::host_cpu_load_info = std::mem::zeroed();
        let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
        #[allow(deprecated)] // libc points at the mach2 crate; the call is the same
        let host = libc::mach_host_self();
        let r = libc::host_statistics(
            host,
            libc::HOST_CPU_LOAD_INFO,
            (&raw mut load).cast(),
            &mut count,
        );
        if r != libc::KERN_SUCCESS {
            return None;
        }
        let t = |i: libc::c_int| u64::from(load.cpu_ticks[i as usize]);
        let busy = t(libc::CPU_STATE_USER) + t(libc::CPU_STATE_SYSTEM) + t(libc::CPU_STATE_NICE);
        Some(CpuTicks {
            busy,
            total: busy + t(libc::CPU_STATE_IDLE),
        })
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn read_ram() -> Option<(u64, u64)> {
    None
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn read_cpu_ticks() -> Option<CpuTicks> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn the_cpu_share_is_busy_over_all_between_two_readings() {
        let a = CpuTicks {
            busy: 100,
            total: 1000,
        };
        let b = CpuTicks {
            busy: 160,
            total: 1500,
        };
        assert_eq!(cpu_share(a, b), Some(0.12));
        assert_eq!(cpu_share(a, a), None, "no time passed");
        assert_eq!(cpu_share(b, a), None, "a counter that went back");
    }

    #[test]
    fn this_machine_reads_its_ram_and_cpu() {
        if !cfg!(any(windows, target_os = "macos")) {
            return;
        }
        let (used, total) = read_ram().expect("the RAM reads");
        assert!(
            total > (1 << 30) && used > 0 && used <= total,
            "{used} / {total}"
        );
        let t = read_cpu_ticks().expect("the CPU reads");
        assert!(t.total >= t.busy && t.total > 0);
    }

    #[test]
    fn the_sampler_runs_only_when_asked_and_starts_no_thread_in_tests() {
        let seen = Arc::new(Mutex::new(0));
        let n = Arc::clone(&seen);
        let mut s = PcSampler::new(Arc::new(move |_| *n.lock().unwrap() += 1));
        assert!(!s.running());
        s.set_running(true);
        assert!(s.running());
        s.set_running(false);
        assert!(!s.running());
        assert_eq!(*seen.lock().unwrap(), 0);
    }
}
