//! The quick view's PC numbers (issue #354, rules 1407 and 1417): read every 2 s on a worker thread (rule 34), and only
//! what an item on screen needs: what the card shows, or everything the popover lists while it is open. The window
//! says what it wants (`set_wants`) without restarting the worker, so the CPU and rate deltas carry on.
//!
//! What a machine can read at all (an NVIDIA GPU, a battery) is found once by a probe on its own thread, when the card
//! first shows; an item a machine cannot read is left out of the popover. The readers are in `pc_read_win.rs` and
//! `pc_read_mac.rs`; elsewhere nothing is read. Under `cfg(test)` no thread starts: the tests post readings and caps.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// How often the worker reads.
pub const EVERY: Duration = Duration::from_secs(2);

/// One reading. A field is `None` when it was not wanted, could not be read, or (a rate, a share) on the first tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PcReading {
    /// RAM (used, total) in bytes.
    pub ram: Option<(u64, u64)>,
    /// The CPU's busy share since the last reading, 0 to 1.
    pub cpu: Option<f32>,
    /// Each logical core's busy share since the last reading, 0 to 1.
    pub cores: Option<Vec<f32>>,
    /// The GPU's load, 0 to 1.
    pub gpu: Option<f32>,
    /// VRAM (used, total) in bytes.
    pub vram: Option<(u64, u64)>,
    /// The GPU's temperature in °C.
    pub gpu_temp: Option<f32>,
    /// The CPU's package temperature in °C, from a hardware monitor (rule 1460).
    pub cpu_temp: Option<f32>,
    /// The system drive (used, total) in bytes.
    pub disk: Option<(u64, u64)>,
    /// Disk (read, write) in bytes per second.
    pub disk_io: Option<(f64, f64)>,
    /// Network (down, up) in bytes per second, real adapters only.
    pub net: Option<(f64, f64)>,
    /// Battery percent and whether it charges.
    pub battery: Option<(f32, bool)>,
    /// Seconds since boot.
    pub uptime: Option<u64>,
}

/// What this machine can read beyond the basics (CPU, cores, RAM, disk use, uptime).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    /// The basics read on this system (Windows and macOS).
    pub basic: bool,
    pub gpu: bool,
    pub vram: bool,
    pub gpu_temp: bool,
    /// A hardware monitor (or the board's ACPI zone) reads the CPU's temperature (rule 1460).
    pub cpu_temp: bool,
    pub disk_io: bool,
    pub net: bool,
    pub battery: bool,
}

impl Caps {
    /// What every supported system reads before (and without) the probe.
    pub fn basic() -> Self {
        let on = cfg!(any(windows, target_os = "macos"));
        Caps {
            basic: on,
            net: on,
            disk_io: cfg!(windows),
            ..Caps::default()
        }
    }

    /// Whether the item `id` can be read here.
    pub fn has(&self, id: &str) -> bool {
        match id {
            "pc.cpu" | "pc.cores" | "pc.ram" | "pc.disk" | "pc.uptime" => self.basic,
            "pc.gpu" => self.gpu,
            "pc.vram" => self.vram,
            "pc.gpu_temp" => self.gpu_temp,
            "pc.cpu_temp" => self.cpu_temp,
            "pc.disk_io" => self.disk_io,
            "pc.net" => self.net,
            "pc.battery" => self.battery,
            _ => false,
        }
    }
}

/// The worker's wish list: one bit per PC item.
pub fn bit(id: &str) -> u32 {
    match id {
        "pc.cpu" => 1,
        "pc.cores" => 1 << 1,
        "pc.ram" => 1 << 2,
        "pc.gpu" => 1 << 3,
        "pc.vram" => 1 << 4,
        "pc.gpu_temp" => 1 << 5,
        "pc.disk" => 1 << 6,
        "pc.disk_io" => 1 << 7,
        "pc.net" => 1 << 8,
        "pc.battery" => 1 << 9,
        "pc.uptime" => 1 << 10,
        "pc.cpu_temp" => 1 << 11,
        _ => 0,
    }
}

/// Tick counters, busy and in all, since boot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

/// Each core's share between two readings; none when the core count changed or no time passed on any core.
pub fn core_shares(before: &[CpuTicks], now: &[CpuTicks]) -> Option<Vec<f32>> {
    if before.len() != now.len() || now.is_empty() {
        return None;
    }
    let out: Vec<f32> = before
        .iter()
        .zip(now)
        .map(|(a, b)| cpu_share(*a, *b).unwrap_or(0.0))
        .collect();
    Some(out)
}

/// A rate from two counter readings `secs` apart; none for a counter that went back (an adapter reset) or no time.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "the macOS counters are 32-bit and wrap")
)]
pub fn rate(before: u64, now: u64, secs: f64) -> Option<f64> {
    let d = now.checked_sub(before)?;
    (secs > 0.0).then(|| d as f64 / secs)
}

/// The GPU's load from PDH "GPU Engine" instances (`pid_..._engtype_3D` and their percent): summed per engine type,
/// the busiest type, as Task Manager reads it. 0 to 1.
#[cfg_attr(not(windows), allow(dead_code, reason = "PDH is Windows'"))]
pub fn gpu_from_engines<'a>(items: impl Iterator<Item = (&'a str, f64)>) -> Option<f32> {
    let mut sums: Vec<(&str, f64)> = Vec::new();
    let mut any = false;
    for (name, v) in items {
        any = true;
        let ty = name.rsplit("engtype_").next().unwrap_or("");
        match sums.iter_mut().find(|(t, _)| *t == ty) {
            Some((_, s)) => *s += v,
            None => sums.push((ty, v)),
        }
    }
    any.then(|| {
        let top = sums.iter().map(|(_, s)| *s).fold(0.0, f64::max);
        (top / 100.0).clamp(0.0, 1.0) as f32
    })
}

/// What a platform's reader does: probe once, then read what is wanted each tick.
pub trait Reader {
    fn caps(&mut self) -> Caps;
    fn read(&mut self, wants: u32) -> PcReading;
}

/// The worker and the probe, started and stopped by the window. Under `cfg(test)` no thread is started.
pub struct PcSampler {
    post: Arc<dyn Fn(PcReading) + Send + Sync>,
    post_caps: Arc<dyn Fn(Caps) + Send + Sync>,
    stop: Option<mpsc::Sender<()>>,
    wants: Arc<AtomicU32>,
    probed: bool,
}

impl PcSampler {
    pub fn new(
        post: Arc<dyn Fn(PcReading) + Send + Sync>,
        post_caps: Arc<dyn Fn(Caps) + Send + Sync>,
    ) -> Self {
        Self {
            post,
            post_caps,
            stop: None,
            wants: Arc::new(AtomicU32::new(0)),
            probed: false,
        }
    }

    /// Whether the window wants readings now.
    pub fn running(&self) -> bool {
        self.wants.load(Ordering::Relaxed) != 0
    }

    /// What the worker reads now.
    #[cfg(test)]
    pub fn wants(&self) -> u32 {
        self.wants.load(Ordering::Relaxed)
    }

    /// Finds what this machine can read, once per run, on its own thread (loading the GPU library can take a moment).
    pub fn probe(&mut self) {
        if self.probed {
            return;
        }
        self.probed = true;
        if cfg!(test) {
            return;
        }
        let post = Arc::clone(&self.post_caps);
        let spawned = std::thread::Builder::new()
            .name("flare-pc-probe".into())
            .spawn(move || post(crate::pc_read::reader().caps()));
        if let Err(e) = spawned {
            log::warn!("the quick view's PC probe did not start: {e}");
        }
    }

    /// The items to read (`bit`s); none stops the worker, and some starts it (it reads at once, then every 2 s). A
    /// change while it runs takes effect at its next tick, without a restart.
    pub fn set_wants(&mut self, wants: u32) {
        let was = self.wants.swap(wants, Ordering::Relaxed);
        if wants == 0 {
            // Dropping the sender wakes the worker out of its wait: it ends.
            self.stop = None;
            return;
        }
        if was != 0 || cfg!(test) {
            return;
        }
        let (tx, rx) = mpsc::channel::<()>();
        self.stop = Some(tx);
        let post = Arc::clone(&self.post);
        let wants = Arc::clone(&self.wants);
        let spawned = std::thread::Builder::new()
            .name("flare-pc-stats".into())
            .spawn(move || {
                let mut r = crate::pc_read::reader();
                loop {
                    let w = wants.load(Ordering::Relaxed);
                    if w == 0 {
                        break;
                    }
                    post(r.read(w));
                    // sync-ok: the sampler's own worker thread waits for its next tick
                    if !matches!(rx.recv_timeout(EVERY), Err(mpsc::RecvTimeoutError::Timeout)) {
                        break;
                    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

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
        assert_eq!(core_shares(&[a, a], &[b, a]), Some(vec![0.12, 0.0]));
        assert_eq!(core_shares(&[a], &[b, b]), None, "the cores changed");
    }

    #[test]
    fn rates_and_the_gpu_engines() {
        assert_eq!(rate(1000, 5000, 2.0), Some(2000.0));
        assert_eq!(rate(5000, 1000, 2.0), None, "an adapter reset");
        let engines = [
            ("pid_1_luid_0x1_phys_0_eng_0_engtype_3D", 20.0),
            ("pid_2_luid_0x1_phys_0_eng_0_engtype_3D", 15.0),
            ("pid_2_luid_0x1_phys_0_eng_3_engtype_VideoDecode", 50.0),
            ("pid_3_luid_0x1_phys_0_eng_1_engtype_Copy", 5.0),
        ];
        assert_eq!(gpu_from_engines(engines.iter().copied()), Some(0.5));
        assert_eq!(gpu_from_engines(std::iter::empty()), None);
    }

    #[test]
    fn every_pc_item_has_a_bit_and_a_cap() {
        for d in crate::quick_items::ITEMS
            .iter()
            .filter(|d| d.section == "perf")
        {
            assert_ne!(bit(d.id), 0, "{}", d.id);
            let all = Caps {
                basic: true,
                gpu: true,
                vram: true,
                gpu_temp: true,
                cpu_temp: true,
                disk_io: true,
                net: true,
                battery: true,
            };
            assert!(all.has(d.id), "{}", d.id);
            assert!(!Caps::default().has(d.id), "{}", d.id);
        }
    }

    #[test]
    fn the_sampler_runs_only_when_asked_and_starts_no_thread_in_tests() {
        let seen = Arc::new(Mutex::new(0));
        let n = Arc::clone(&seen);
        let c = Arc::clone(&seen);
        let mut s = PcSampler::new(
            Arc::new(move |_| *n.lock().unwrap() += 1),
            Arc::new(move |_| *c.lock().unwrap() += 1),
        );
        assert!(!s.running());
        s.set_wants(bit("pc.cpu"));
        assert!(s.running());
        s.set_wants(bit("pc.cpu") | bit("pc.net"));
        assert_eq!(s.wants(), 1 | (1 << 8));
        s.probe();
        s.set_wants(0);
        assert!(!s.running());
        assert_eq!(*seen.lock().unwrap(), 0);
    }

    /// This machine reads its basics; run with `--ignored --nocapture` to see each reader's cost (rule 1417's budget:
    /// well under 5 ms a sample).
    #[test]
    #[ignore = "reads the real machine and prints timings"]
    fn the_readers_cost_on_this_machine() {
        use std::time::Instant;
        let t = Instant::now();
        let mut r = crate::pc_read::reader();
        let caps = r.caps();
        eprintln!(
            "probe: {:?} in {:.2} ms",
            caps,
            t.elapsed().as_secs_f64() * 1e3
        );
        for id in [
            "pc.cpu",
            "pc.cores",
            "pc.ram",
            "pc.gpu",
            "pc.vram",
            "pc.gpu_temp",
            "pc.cpu_temp",
            "pc.disk",
            "pc.disk_io",
            "pc.net",
            "pc.battery",
            "pc.uptime",
        ] {
            // The first read sets up (and primes the deltas); the next ones are the 2 s cost.
            let t = Instant::now();
            let _ = r.read(bit(id));
            let first = t.elapsed().as_secs_f64() * 1e3;
            std::thread::sleep(Duration::from_millis(250));
            let mut worst: f64 = 0.0;
            let mut last = PcReading::default();
            for _ in 0..5 {
                let t = Instant::now();
                last = r.read(bit(id));
                worst = worst.max(t.elapsed().as_secs_f64() * 1e3);
                std::thread::sleep(Duration::from_millis(100));
            }
            eprintln!("{id:12} first {first:7.2} ms, then at most {worst:6.3} ms  {last:?}");
        }
        #[cfg(windows)]
        if let Some((open, first, tick, load, n)) = crate::pc_read::pdh_gpu_cost() {
            eprintln!(
                "PDH GPU fallback: open {open:.2} ms, first collect {first:.2} ms, a tick {tick:.2} ms, {n} engine instances, load {load:?}"
            );
        }
        let t = Instant::now();
        let all = r.read(u32::MAX);
        eprintln!(
            "everything: {:.2} ms  {all:?}",
            t.elapsed().as_secs_f64() * 1e3
        );
    }
}
