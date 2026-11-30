//! The quick view's PC readers (rule 1417), one per system, each read on the sampler's worker thread only (never the
//! UI thread) and only for what the window wants. No admin rights and no driver anywhere.
//!
//! Windows: RAM `GlobalMemoryStatusEx`; CPU `GetSystemTimes`; each core `NtQuerySystemInformation`
//! (SystemProcessorPerformanceInformation, the processor group Flare runs in: 64 logical CPUs at most); GPU load, VRAM
//! and GPU temperature from NVML (`nvml.dll`, loaded at run time from System32 only, so a PC without NVIDIA's driver
//! simply has none), else the GPU load from PDH "GPU Engine" and VRAM used from PDH "GPU Adapter Memory" with the total
//! from DXGI (each PDH query made once and reused; the wildcard is expanded by PDH on the worker); the system drive
//! `GetDiskFreeSpaceExW`; disk rates PDH `PhysicalDisk(_Total)`; network `GetIfTable2` (hardware adapters, no filter
//! rows, no loopback); battery `GetSystemPowerStatus`; uptime `GetTickCount64`.
//!
//! macOS: RAM `host_statistics64`; CPU `host_statistics`; each core `host_processor_info`; the data volume `statvfs`;
//! network `getifaddrs` (the `en` adapters); battery IOKit `IOPSCopyPowerSourcesInfo`; uptime `sysctl kern.boottime`.
//! No GPU, VRAM or temperatures (only private interfaces read them) and no disk rates.

use crate::pc_stats::{Caps, PcReading, Reader};

#[cfg(all(windows, test))]
pub use win::pdh_gpu_cost;

/// The reader for this system.
pub fn reader() -> Box<dyn Reader> {
    #[cfg(windows)]
    return Box::new(win::WinReader::default());
    #[cfg(target_os = "macos")]
    return Box::new(mac::MacReader::default());
    #[cfg(not(any(windows, target_os = "macos")))]
    return Box::new(NoReader);
}

#[cfg(not(any(windows, target_os = "macos")))]
struct NoReader;

#[cfg(not(any(windows, target_os = "macos")))]
impl Reader for NoReader {
    fn caps(&mut self) -> Caps {
        Caps::default()
    }
    fn read(&mut self, _wants: u32) -> PcReading {
        PcReading::default()
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::time::Instant;

    use windows_sys::Win32::Foundation::{FILETIME, FreeLibrary, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows_sys::Win32::System::Performance::{
        PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
        PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery,
        PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhGetFormattedCounterValue,
        PdhOpenQueryW,
    };

    use super::{Caps, PcReading, Reader};
    use crate::pc_stats::{CpuTicks, bit, core_shares, cpu_share, gpu_from_engines, rate};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// One PDH query, made once and collected each tick.
    struct Pdh {
        q: PDH_HQUERY,
        counters: Vec<PDH_HCOUNTER>,
    }

    impl Pdh {
        /// A query over the English counter paths; `None` when any of them is missing.
        fn open(paths: &[&str]) -> Option<Self> {
            let mut q: PDH_HQUERY = std::ptr::null_mut();
            // SAFETY: a null data source is the live machine; `q` receives the new query.
            if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut q) } != 0 {
                return None;
            }
            let mut me = Pdh {
                q,
                counters: Vec::new(),
            };
            for p in paths {
                let path = wide(p);
                let mut c: PDH_HCOUNTER = std::ptr::null_mut();
                // SAFETY: `path` is a NUL-terminated wide string alive for the call; `c` receives the counter.
                if unsafe { PdhAddEnglishCounterW(me.q, path.as_ptr(), 0, &mut c) } != 0 {
                    return None;
                }
                me.counters.push(c);
            }
            me.collect().then_some(me)
        }

        fn collect(&self) -> bool {
            // SAFETY: `self.q` is a live query owned here.
            unsafe { PdhCollectQueryData(self.q) == 0 }
        }

        /// A single counter's value (a rate needs two collects; the first gives none).
        fn value(&self, i: usize) -> Option<f64> {
            let mut v = PDH_FMT_COUNTERVALUE::default();
            // SAFETY: the counter belongs to this live query; `v` is written by the call.
            let r = unsafe {
                PdhGetFormattedCounterValue(
                    self.counters[i],
                    PDH_FMT_DOUBLE,
                    std::ptr::null_mut(),
                    &mut v,
                )
            };
            if r != 0 || v.CStatus != PDH_CSTATUS_VALID_DATA {
                return None;
            }
            // SAFETY: PDH_FMT_DOUBLE asks for the double member of the union.
            Some(unsafe { v.Anonymous.doubleValue })
        }

        /// A wildcard counter's instances and values.
        fn array(&self, i: usize) -> Vec<(String, f64)> {
            let (mut size, mut count) = (0u32, 0u32);
            // SAFETY: a null buffer with size 0 asks for the size needed.
            let r = unsafe {
                PdhGetFormattedCounterArrayW(
                    self.counters[i],
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    std::ptr::null_mut(),
                )
            };
            if r != PDH_MORE_DATA || size == 0 {
                return Vec::new();
            }
            // u64 words keep the items aligned; the names live in the same buffer after them.
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            // SAFETY: `buf` holds `size` bytes, as the first call asked.
            let r = unsafe {
                PdhGetFormattedCounterArrayW(
                    self.counters[i],
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    buf.as_mut_ptr().cast(),
                )
            };
            if r != 0 {
                return Vec::new();
            }
            let items = buf.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            (0..count as usize)
                .filter_map(|k| {
                    // SAFETY: the call wrote `count` items at the start of `buf`; each name is NUL-terminated
                    // inside `buf`.
                    unsafe {
                        let it = &*items.add(k);
                        if it.FmtValue.CStatus != PDH_CSTATUS_VALID_DATA || it.szName.is_null() {
                            return None;
                        }
                        let mut n = 0;
                        while *it.szName.add(n) != 0 {
                            n += 1;
                        }
                        let name =
                            String::from_utf16_lossy(std::slice::from_raw_parts(it.szName, n));
                        Some((name, it.FmtValue.Anonymous.doubleValue))
                    }
                })
                .collect()
        }
    }

    impl Drop for Pdh {
        fn drop(&mut self) {
            // SAFETY: the query is owned here and closed once.
            unsafe { PdhCloseQuery(self.q) };
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct NvmlUtil {
        gpu: u32,
        memory: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct NvmlMemory {
        total: u64,
        free: u64,
        used: u64,
    }

    type Dev = *mut c_void;
    type FnVoid = unsafe extern "system" fn() -> i32;
    type FnCount = unsafe extern "system" fn(*mut u32) -> i32;
    type FnHandle = unsafe extern "system" fn(u32, *mut Dev) -> i32;
    type FnUtil = unsafe extern "system" fn(Dev, *mut NvmlUtil) -> i32;
    type FnMem = unsafe extern "system" fn(Dev, *mut NvmlMemory) -> i32;
    type FnTemp = unsafe extern "system" fn(Dev, u32, *mut u32) -> i32;

    /// NVIDIA's management library, loaded at run time; the first GPU (index 0) is read. Signatures from `nvml.h`
    /// (nvmlInit_v2, nvmlDeviceGetCount_v2, nvmlDeviceGetHandleByIndex_v2, nvmlDeviceGetUtilizationRates,
    /// nvmlDeviceGetMemoryInfo, nvmlDeviceGetTemperature with NVML_TEMPERATURE_GPU = 0; NVML_SUCCESS = 0).
    struct Nvml {
        lib: HMODULE,
        dev: Dev,
        util: FnUtil,
        mem: FnMem,
        temp: FnTemp,
        shutdown: FnVoid,
    }

    impl Nvml {
        fn load() -> Option<Self> {
            let name = wide("nvml.dll");
            // SAFETY: a NUL-terminated name; System32 only, so no other folder can plant a copy.
            let lib = unsafe {
                LoadLibraryExW(
                    name.as_ptr(),
                    std::ptr::null_mut(),
                    LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            };
            if lib.is_null() {
                return None;
            }
            /// A symbol of the library as the function type `nvml.h` declares for it.
            fn sym<F: Copy>(lib: HMODULE, name: &[u8]) -> Option<F> {
                // SAFETY: `name` is a NUL-terminated symbol name; `lib` is the loaded nvml.dll.
                let p = unsafe { GetProcAddress(lib, name.as_ptr()) }?;
                // SAFETY: `F` is always an `unsafe extern "system" fn` of the signature `nvml.h` gives this symbol,
                // the same size as the pointer.
                Some(unsafe { std::mem::transmute_copy::<_, F>(&p) })
            }
            let found = (|| {
                let init: FnVoid = sym(lib, b"nvmlInit_v2\0")?;
                let shutdown: FnVoid = sym(lib, b"nvmlShutdown\0")?;
                let count: FnCount = sym(lib, b"nvmlDeviceGetCount_v2\0")?;
                let handle: FnHandle = sym(lib, b"nvmlDeviceGetHandleByIndex_v2\0")?;
                let util: FnUtil = sym(lib, b"nvmlDeviceGetUtilizationRates\0")?;
                let mem: FnMem = sym(lib, b"nvmlDeviceGetMemoryInfo\0")?;
                let temp: FnTemp = sym(lib, b"nvmlDeviceGetTemperature\0")?;
                // SAFETY: the library's own entry points, called as documented.
                unsafe {
                    if init() != 0 {
                        return None;
                    }
                    let mut n = 0u32;
                    let mut dev: Dev = std::ptr::null_mut();
                    if count(&mut n) != 0 || n == 0 || handle(0, &mut dev) != 0 {
                        shutdown();
                        return None;
                    }
                    Some(Nvml {
                        lib,
                        dev,
                        util,
                        mem,
                        temp,
                        shutdown,
                    })
                }
            })();
            if found.is_none() {
                // SAFETY: loaded above and not used again.
                unsafe { FreeLibrary(lib) };
            }
            found
        }

        fn load_pct(&self) -> Option<f32> {
            let mut u = NvmlUtil::default();
            // SAFETY: a live device handle and a struct the call fills.
            (unsafe { (self.util)(self.dev, &mut u) } == 0)
                .then(|| (u.gpu as f32 / 100.0).clamp(0.0, 1.0))
        }

        fn memory(&self) -> Option<(u64, u64)> {
            let mut m = NvmlMemory::default();
            // SAFETY: as above.
            (unsafe { (self.mem)(self.dev, &mut m) } == 0 && m.total > 0)
                .then_some((m.used, m.total))
        }

        fn temp(&self) -> Option<f32> {
            let mut t = 0u32;
            // SAFETY: as above; sensor 0 is the GPU die.
            (unsafe { (self.temp)(self.dev, 0, &mut t) } == 0).then_some(t as f32)
        }
    }

    impl Drop for Nvml {
        fn drop(&mut self) {
            // SAFETY: initialised in `load`, shut down and unloaded once.
            unsafe {
                (self.shutdown)();
                FreeLibrary(self.lib);
            }
        }
    }

    /// The largest dedicated VRAM of the hardware adapters (DXGI), for PDH's used figure.
    fn dxgi_vram_total() -> Option<u64> {
        use windows::Win32::Graphics::Dxgi::{
            CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
        };
        // SAFETY: CreateDXGIFactory1 takes no pointers from us; it returns a new factory or an error.
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.ok()?;
        let mut best = 0u64;
        let mut i = 0;
        // SAFETY: `factory` is a live IDXGIFactory1; EnumAdapters1 fails past the last adapter.
        while let Ok(a) = unsafe { factory.EnumAdapters1(i) } {
            // SAFETY: `a` is a live adapter; GetDesc1 only writes its own descriptor.
            if let Ok(d) = unsafe { a.GetDesc1() }
                && d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0
            {
                best = best.max(d.DedicatedVideoMemory as u64);
            }
            i += 1;
        }
        (best > 0).then_some(best)
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CorePerf {
        idle: i64,
        kernel: i64,
        user: i64,
        dpc: i64,
        interrupt: i64,
        interrupts: u32,
    }

    /// Each logical core's ticks (kernel time includes idle time, as for the whole CPU).
    fn core_ticks() -> Option<Vec<CpuTicks>> {
        use windows_sys::Wdk::System::SystemInformation::{
            NtQuerySystemInformation, SystemProcessorPerformanceInformation,
        };
        let mut buf = vec![CorePerf::default(); 64];
        let mut got = 0u32;
        // SAFETY: `buf` holds 64 entries of the documented layout; the call writes at most its length.
        let st = unsafe {
            NtQuerySystemInformation(
                SystemProcessorPerformanceInformation,
                buf.as_mut_ptr().cast(),
                (buf.len() * size_of::<CorePerf>()) as u32,
                &mut got,
            )
        };
        if st < 0 {
            return None;
        }
        let n = got as usize / size_of::<CorePerf>();
        Some(
            buf[..n.min(buf.len())]
                .iter()
                .map(|c| {
                    let total = (c.kernel as u64).saturating_add(c.user as u64);
                    CpuTicks {
                        busy: total.saturating_sub(c.idle as u64),
                        total,
                    }
                })
                .collect(),
        )
    }

    fn cpu_ticks() -> Option<CpuTicks> {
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

    fn ram() -> Option<(u64, u64)> {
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

    fn disk() -> Option<(u64, u64)> {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let root = wide(&format!("{}\\", drive.trim_end_matches('\\')));
        let (mut free, mut total, mut all_free) = (0u64, 0u64, 0u64);
        // SAFETY: a NUL-terminated root path and three u64s the call writes.
        let ok =
            unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, &mut all_free) };
        (ok != 0 && total > 0).then(|| (total.saturating_sub(all_free), total))
    }

    /// Bytes in and out over the hardware adapters that are up (not loopback, not the filter layers' copies of an
    /// adapter, not virtual ones such as Hyper-V's or a VPN's).
    fn net_octets() -> Option<(u64, u64)> {
        use windows_sys::Win32::NetworkManagement::IpHelper::{
            FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, MIB_IF_TABLE2,
        };
        use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
        let mut t: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        // SAFETY: the call allocates the table; it is freed below with FreeMibTable.
        if unsafe { GetIfTable2(&mut t) } != 0 || t.is_null() {
            return None;
        }
        let (mut down, mut up) = (0u64, 0u64);
        // SAFETY: the table holds NumEntries rows after its count.
        unsafe {
            let n = (*t).NumEntries as usize;
            let rows = std::ptr::addr_of!((*t).Table)
                .cast::<windows_sys::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2>();
            for k in 0..n {
                let r = &*rows.add(k);
                let flags = r.InterfaceAndOperStatusFlags._bitfield;
                let hardware = flags & 1 != 0;
                let filter = flags & 2 != 0;
                if hardware
                    && !filter
                    && r.Type != IF_TYPE_SOFTWARE_LOOPBACK
                    && r.OperStatus == IfOperStatusUp
                {
                    down = down.saturating_add(r.InOctets);
                    up = up.saturating_add(r.OutOctets);
                }
            }
            FreeMibTable(t.cast());
        }
        Some((down, up))
    }

    fn battery() -> Option<(f32, bool)> {
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut s = SYSTEM_POWER_STATUS::default();
        // SAFETY: a struct the call fills.
        if unsafe { GetSystemPowerStatus(&mut s) } == 0 {
            return None;
        }
        // 128: no system battery; 255: unknown.
        if s.BatteryFlag & 128 != 0 || s.BatteryFlag == 255 || s.BatteryLifePercent > 100 {
            return None;
        }
        Some((f32::from(s.BatteryLifePercent), s.BatteryFlag & 8 != 0))
    }

    fn uptime() -> u64 {
        // SAFETY: no arguments.
        unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() / 1000 }
    }

    const DISK: [&str; 2] = [
        "\\PhysicalDisk(_Total)\\Disk Read Bytes/sec",
        "\\PhysicalDisk(_Total)\\Disk Write Bytes/sec",
    ];
    const GPU: [&str; 2] = [
        "\\GPU Engine(*)\\Utilization Percentage",
        "\\GPU Adapter Memory(*)\\Dedicated Usage",
    ];

    /// The PDH GPU fallback's cost on this machine (used where NVML is missing): opening the query (PDH expands the
    /// wildcards), then one collect and read of every instance, as each 2 s tick does. Milliseconds, and the load.
    #[cfg(test)]
    pub fn pdh_gpu_cost() -> Option<(f64, f64, f64, Option<f32>, usize)> {
        let t = Instant::now();
        let q = Pdh::open(&GPU)?;
        let open = t.elapsed().as_secs_f64() * 1e3;
        std::thread::sleep(std::time::Duration::from_millis(500));
        let t = Instant::now();
        q.collect();
        let engines = q.array(0);
        let first = t.elapsed().as_secs_f64() * 1e3;
        std::thread::sleep(std::time::Duration::from_millis(500));
        let t = Instant::now();
        q.collect();
        let engines2 = q.array(0);
        let _ = q.array(1);
        let tick = t.elapsed().as_secs_f64() * 1e3;
        let _ = engines;
        let load = gpu_from_engines(engines2.iter().map(|(n, v)| (n.as_str(), *v)));
        Some((open, first, tick, load, engines2.len()))
    }

    #[derive(Default)]
    pub struct WinReader {
        cpu: Option<CpuTicks>,
        cores: Option<Vec<CpuTicks>>,
        net: Option<(u64, u64, Instant)>,
        nvml: Option<Nvml>,
        nvml_tried: bool,
        disk_q: Option<Pdh>,
        disk_tried: bool,
        gpu_q: Option<Pdh>,
        gpu_tried: bool,
        vram_total: Option<u64>,
    }

    impl WinReader {
        fn nvml(&mut self) -> Option<&Nvml> {
            if !self.nvml_tried {
                self.nvml_tried = true;
                self.nvml = Nvml::load();
            }
            self.nvml.as_ref()
        }

        fn gpu_q(&mut self) -> Option<&Pdh> {
            if !self.gpu_tried {
                self.gpu_tried = true;
                self.gpu_q = Pdh::open(&GPU);
                self.vram_total = dxgi_vram_total();
            }
            self.gpu_q.as_ref()
        }

        fn disk_q(&mut self) -> Option<&Pdh> {
            if !self.disk_tried {
                self.disk_tried = true;
                self.disk_q = Pdh::open(&DISK);
            }
            self.disk_q.as_ref()
        }
    }

    impl Reader for WinReader {
        fn caps(&mut self) -> Caps {
            let mut c = Caps::basic();
            c.battery = battery().is_some();
            c.disk_io = self.disk_q().is_some();
            if let Some(n) = self.nvml() {
                c.gpu = n.load_pct().is_some();
                c.vram = n.memory().is_some();
                c.gpu_temp = n.temp().is_some();
            } else if let Some(q) = self.gpu_q() {
                c.gpu = !q.array(0).is_empty();
                let used = !q.array(1).is_empty();
                c.vram = used && self.vram_total.is_some();
            }
            c
        }

        fn read(&mut self, w: u32) -> PcReading {
            let want = |id| w & bit(id) != 0;
            let mut r = PcReading::default();
            if want("pc.ram") {
                r.ram = ram();
            }
            if want("pc.cpu") {
                let now = cpu_ticks();
                r.cpu = self.cpu.zip(now).and_then(|(a, b)| cpu_share(a, b));
                self.cpu = now;
            } else {
                self.cpu = None;
            }
            if want("pc.cores") {
                let now = core_ticks();
                r.cores = match (&self.cores, &now) {
                    (Some(a), Some(b)) => core_shares(a, b),
                    _ => None,
                };
                self.cores = now;
            } else {
                self.cores = None;
            }
            if want("pc.disk") {
                r.disk = disk();
            }
            if want("pc.net") {
                let now = net_octets().map(|(d, u)| (d, u, Instant::now()));
                r.net = match (self.net, now) {
                    (Some((d0, u0, t0)), Some((d1, u1, t1))) => {
                        let s = t1.duration_since(t0).as_secs_f64();
                        rate(d0, d1, s).zip(rate(u0, u1, s))
                    }
                    _ => None,
                };
                self.net = now;
            } else {
                self.net = None;
            }
            if want("pc.battery") {
                r.battery = battery();
            }
            if want("pc.uptime") {
                r.uptime = Some(uptime());
            }
            if want("pc.disk_io")
                && let Some(q) = self.disk_q()
                && q.collect()
            {
                r.disk_io = q.value(0).zip(q.value(1));
            }
            let gpu_bits = bit("pc.gpu") | bit("pc.vram") | bit("pc.gpu_temp");
            if w & gpu_bits != 0 {
                if let Some(n) = self.nvml() {
                    if want("pc.gpu") {
                        r.gpu = n.load_pct();
                    }
                    if want("pc.vram") {
                        r.vram = n.memory();
                    }
                    if want("pc.gpu_temp") {
                        r.gpu_temp = n.temp();
                    }
                } else if (want("pc.gpu") || want("pc.vram"))
                    && let Some(q) = self.gpu_q()
                    && q.collect()
                {
                    if want("pc.gpu") {
                        let engines = q.array(0);
                        r.gpu = gpu_from_engines(engines.iter().map(|(n, v)| (n.as_str(), *v)));
                    }
                    if want("pc.vram") {
                        let used = q.array(1).iter().map(|(_, v)| *v as u64).max();
                        r.vram = used.zip(self.vram_total);
                    }
                }
            }
            r
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{CString, c_void};
    use std::time::Instant;

    use super::{Caps, PcReading, Reader};
    use crate::pc_stats::{CpuTicks, bit, core_shares, cpu_share};

    /// RAM in use (app memory, wired and compressed, as Activity Monitor counts it) and installed, in bytes.
    fn ram() -> Option<(u64, u64)> {
        let total = flare_proc::installed_ram()?;
        // SAFETY: `vm` is plain data the call fills; `count` says how many integers it holds.
        let vm = unsafe {
            let mut vm: libc::vm_statistics64 = std::mem::zeroed();
            let mut count = libc::HOST_VM_INFO64_COUNT;
            #[allow(deprecated)] // libc points at the mach2 crate; the call is the same
            let host = libc::mach_host_self();
            let r = libc::host_statistics64(
                host,
                libc::HOST_VM_INFO64,
                (&raw mut vm).cast(),
                &mut count,
            );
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

    fn ticks(t: &[libc::c_uint]) -> CpuTicks {
        let v = |i: libc::c_int| u64::from(t[i as usize]);
        let busy = v(libc::CPU_STATE_USER) + v(libc::CPU_STATE_SYSTEM) + v(libc::CPU_STATE_NICE);
        CpuTicks {
            busy,
            total: busy + v(libc::CPU_STATE_IDLE),
        }
    }

    /// The CPU's ticks over every core: user, system and nice are busy.
    fn cpu_ticks() -> Option<CpuTicks> {
        // SAFETY: `load` is plain data the call fills; `count` says how many integers it holds.
        unsafe {
            let mut load: libc::host_cpu_load_info = std::mem::zeroed();
            let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
            #[allow(deprecated)]
            let host = libc::mach_host_self();
            let r = libc::host_statistics(
                host,
                libc::HOST_CPU_LOAD_INFO,
                (&raw mut load).cast(),
                &mut count,
            );
            (r == libc::KERN_SUCCESS).then(|| ticks(&load.cpu_ticks))
        }
    }

    /// Each core's ticks (`host_processor_info`); the kernel's array is handed back with `vm_deallocate`.
    fn core_ticks() -> Option<Vec<CpuTicks>> {
        // SAFETY: the call allocates `info` (`info_count` integers) in this task; it is read, then deallocated.
        unsafe {
            let mut n: libc::natural_t = 0;
            let mut info: libc::processor_info_array_t = std::ptr::null_mut();
            let mut info_count: libc::mach_msg_type_number_t = 0;
            #[allow(deprecated)]
            let host = libc::mach_host_self();
            let r = libc::host_processor_info(
                host,
                libc::PROCESSOR_CPU_LOAD_INFO,
                &mut n,
                &mut info,
                &mut info_count,
            );
            if r != libc::KERN_SUCCESS || info.is_null() {
                return None;
            }
            let per = libc::CPU_STATE_MAX as usize;
            let all = std::slice::from_raw_parts(info as *const libc::c_uint, info_count as usize);
            let out = (0..n as usize)
                .filter(|k| (k + 1) * per <= all.len())
                .map(|k| ticks(&all[k * per..(k + 1) * per]))
                .collect();
            #[allow(deprecated)]
            let me = libc::mach_task_self();
            libc::vm_deallocate(
                me,
                info as libc::vm_address_t,
                info_count as libc::vm_size_t * size_of::<libc::c_int>() as libc::vm_size_t,
            );
            Some(out)
        }
    }

    /// The data volume (where the files are on APFS), else the root.
    fn disk() -> Option<(u64, u64)> {
        for path in ["/System/Volumes/Data", "/"] {
            let c = CString::new(path).ok()?;
            // SAFETY: `statvfs` is plain data; all zeros is a valid value.
            let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
            // SAFETY: `c` is NUL-terminated and `s` is written by the call.
            if unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0 {
                let frag = s.f_frsize as u64;
                let total = (s.f_blocks as u64).saturating_mul(frag);
                let avail = (s.f_bavail as u64).saturating_mul(frag);
                if total > 0 {
                    return Some((total.saturating_sub(avail), total));
                }
            }
        }
        None
    }

    /// Bytes in and out of the `en` adapters that are up (Wi-Fi and Ethernet; not loopback, VPN tunnels or AirDrop).
    /// The counters are 32-bit and wrap; the caller takes a wrap as one.
    fn net_octets() -> Option<(u32, u32)> {
        // SAFETY: getifaddrs allocates the list, read here and freed with freeifaddrs.
        unsafe {
            let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
            if libc::getifaddrs(&mut head) != 0 {
                return None;
            }
            let (mut down, mut up) = (0u32, 0u32);
            let mut p = head;
            while !p.is_null() {
                let a = &*p;
                p = a.ifa_next;
                if a.ifa_addr.is_null()
                    || i32::from((*a.ifa_addr).sa_family) != libc::AF_LINK
                    || a.ifa_data.is_null()
                {
                    continue;
                }
                let up_flag = a.ifa_flags & libc::IFF_UP as u32 != 0;
                let lo = a.ifa_flags & libc::IFF_LOOPBACK as u32 != 0;
                let name = std::ffi::CStr::from_ptr(a.ifa_name).to_string_lossy();
                if !up_flag || lo || !name.starts_with("en") {
                    continue;
                }
                let d = &*(a.ifa_data as *const libc::if_data);
                down = down.wrapping_add(d.ifi_ibytes);
                up = up.wrapping_add(d.ifi_obytes);
            }
            libc::freeifaddrs(head);
            Some((down, up))
        }
    }

    type CFTypeRef = *const c_void;
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
        fn IOPSCopyPowerSourcesList(blob: CFTypeRef) -> CFTypeRef;
        fn IOPSGetPowerSourceDescription(blob: CFTypeRef, ps: CFTypeRef) -> CFTypeRef;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFArrayGetCount(a: CFTypeRef) -> isize;
        fn CFArrayGetValueAtIndex(a: CFTypeRef, i: isize) -> CFTypeRef;
        fn CFDictionaryGetValue(d: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
        fn CFNumberGetValue(n: CFTypeRef, ty: isize, out: *mut c_void) -> u8;
        fn CFBooleanGetValue(b: CFTypeRef) -> u8;
        fn CFStringCreateWithCString(
            alloc: CFTypeRef,
            s: *const libc::c_char,
            enc: u32,
        ) -> CFTypeRef;
        fn CFRelease(cf: CFTypeRef);
    }
    const UTF8: u32 = 0x0800_0100;
    const INT: isize = 9;

    /// The internal battery's charge and whether it charges (IOKit's power sources: "Current Capacity" of "Max
    /// Capacity", "Is Charging"); none on a Mac without one.
    fn battery() -> Option<(f32, bool)> {
        // SAFETY: CF objects from the Copy calls are released here; the Get results are borrowed from them.
        unsafe {
            let key = |s: &str| {
                let c = CString::new(s).ok()?;
                let k = CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8);
                (!k.is_null()).then_some(k)
            };
            let int = |d: CFTypeRef, k: CFTypeRef| {
                let v = CFDictionaryGetValue(d, k);
                let mut n: i32 = 0;
                (!v.is_null() && CFNumberGetValue(v, INT, (&raw mut n).cast()) != 0).then_some(n)
            };
            let blob = IOPSCopyPowerSourcesInfo();
            if blob.is_null() {
                return None;
            }
            let list = IOPSCopyPowerSourcesList(blob);
            let keys = [
                key("Current Capacity"),
                key("Max Capacity"),
                key("Is Charging"),
            ];
            let mut out = None;
            if !list.is_null() && keys.iter().all(Option::is_some) {
                let [cur, max, chg] = keys.map(Option::unwrap);
                for i in 0..CFArrayGetCount(list) {
                    let d = IOPSGetPowerSourceDescription(blob, CFArrayGetValueAtIndex(list, i));
                    if d.is_null() {
                        continue;
                    }
                    if let (Some(c), Some(m)) = (int(d, cur), int(d, max))
                        && m > 0
                    {
                        let b = CFDictionaryGetValue(d, chg);
                        let charging = !b.is_null() && CFBooleanGetValue(b) != 0;
                        out = Some(((c as f32 * 100.0 / m as f32).clamp(0.0, 100.0), charging));
                        break;
                    }
                }
            }
            for k in keys.into_iter().flatten() {
                CFRelease(k);
            }
            if !list.is_null() {
                CFRelease(list);
            }
            CFRelease(blob);
            out
        }
    }

    fn uptime() -> Option<u64> {
        let name = CString::new("kern.boottime").ok()?;
        // SAFETY: `timeval` is plain data; all zeros is a valid value.
        let mut tv: libc::timeval = unsafe { std::mem::zeroed() };
        let mut len = size_of::<libc::timeval>();
        // SAFETY: `tv` is plain data of the size passed in `len`.
        let r = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                (&raw mut tv).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if r != 0 {
            return None;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        now.checked_sub(tv.tv_sec as u64)
    }

    #[derive(Default)]
    pub struct MacReader {
        cpu: Option<CpuTicks>,
        cores: Option<Vec<CpuTicks>>,
        net: Option<(u32, u32, Instant)>,
    }

    impl Reader for MacReader {
        fn caps(&mut self) -> Caps {
            let mut c = Caps::basic();
            c.battery = battery().is_some();
            c
        }

        fn read(&mut self, w: u32) -> PcReading {
            let want = |id| w & bit(id) != 0;
            let mut r = PcReading::default();
            if want("pc.ram") {
                r.ram = ram();
            }
            if want("pc.cpu") {
                let now = cpu_ticks();
                r.cpu = self.cpu.zip(now).and_then(|(a, b)| cpu_share(a, b));
                self.cpu = now;
            } else {
                self.cpu = None;
            }
            if want("pc.cores") {
                let now = core_ticks();
                r.cores = match (&self.cores, &now) {
                    (Some(a), Some(b)) => core_shares(a, b),
                    _ => None,
                };
                self.cores = now;
            } else {
                self.cores = None;
            }
            if want("pc.disk") {
                r.disk = disk();
            }
            if want("pc.net") {
                let now = net_octets().map(|(d, u)| (d, u, Instant::now()));
                r.net = match (self.net, now) {
                    (Some((d0, u0, t0)), Some((d1, u1, t1))) => {
                        let s = t1.duration_since(t0).as_secs_f64();
                        (s > 0.0).then(|| {
                            (
                                f64::from(d1.wrapping_sub(d0)) / s,
                                f64::from(u1.wrapping_sub(u0)) / s,
                            )
                        })
                    }
                    _ => None,
                };
                self.net = now;
            } else {
                self.net = None;
            }
            if want("pc.battery") {
                r.battery = battery();
            }
            if want("pc.uptime") {
                r.uptime = uptime();
            }
            r
        }
    }
}
