//! The quick view's PC readers (rule 1417), one per system, each read on the sampler's worker thread only (never the
//! UI thread) and only for what the window wants. Flare itself uses no admin rights and no driver; the one exception
//! is read from outside: the CPU temperature helper's pipe (rule 1485), a service the user chose to install.
//!
//! Windows: RAM `GlobalMemoryStatusEx`; CPU `GetSystemTimes`; each core `NtQuerySystemInformation`
//! (SystemProcessorPerformanceInformation, the processor group Flare runs in: 64 logical CPUs at most); GPU load, VRAM
//! and GPU temperature from NVML (`nvml.dll`, loaded at run time from System32 only, so a PC without NVIDIA's driver
//! simply has none), else the GPU load from PDH "GPU Engine" and VRAM used from PDH "GPU Adapter Memory" with the total
//! from DXGI (each PDH query made once and reused; the wildcard is expanded by PDH on the worker); the system drive
//! `GetDiskFreeSpaceExW`; disk rates PDH `PhysicalDisk(_Total)`; network `GetIfTable2` (hardware adapters, no filter
//! rows, no loopback); battery `GetSystemPowerStatus`; uptime `GetTickCount64`; CPU temperature (rule 1460) from
//! Flare's helper's pipe (rule 1485), else LibreHardwareMonitor's WMI namespace, else HWiNFO's shared memory, else the
//! ACPI thermal zone through PDH (parsing in
//! `cpu_temp.rs`; each source looked for on first ask and again while absent, the WMI connect and every WMI read
//! bounded by a timeout; rule 1461).
//!
//! macOS: RAM `host_statistics64`; CPU `host_statistics`; each core `host_processor_info`; the data volume `statvfs`;
//! network `getifaddrs` (the `en` adapters); battery IOKit `IOPSCopyPowerSourcesInfo`; uptime `sysctl kern.boottime`;
//! GPU load and VRAM from each `IOAccelerator`'s "PerformanceStatistics" in the I/O Registry (rule 1941); disk rates
//! from each `IOBlockStorageDriver`'s "Statistics", as `iostat` (rule 1942). No temperatures (only private interfaces
//! read them).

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
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{FILETIME, FreeLibrary, HANDLE, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows_sys::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS;
    use windows_sys::Win32::System::Performance::{
        PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
        PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery,
        PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhGetFormattedCounterValue,
        PdhOpenQueryW,
    };

    use super::{Caps, PcReading, Reader};
    use crate::cpu_temp::{self, LhmRow};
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
        std::thread::sleep(std::time::Duration::from_millis(500)); // sync-ok: a test-only measurement
        let t = Instant::now();
        q.collect();
        let engines = q.array(0);
        let first = t.elapsed().as_secs_f64() * 1e3;
        std::thread::sleep(std::time::Duration::from_millis(500)); // sync-ok: a test-only measurement
        let t = Instant::now();
        q.collect();
        let engines2 = q.array(0);
        let _ = q.array(1);
        let tick = t.elapsed().as_secs_f64() * 1e3;
        let _ = engines;
        let load = gpu_from_engines(engines2.iter().map(|(n, v)| (n.as_str(), *v)));
        Some((open, first, tick, load, engines2.len()))
    }

    // ---- CPU temperature (rule 1460) ----

    /// COM in the multithreaded apartment for this thread, left again when dropped.
    pub(super) struct Com(bool);

    impl Com {
        fn init() -> Self {
            use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
            // SAFETY: no pointers; S_OK and S_FALSE both need the CoUninitialize in `drop`, a refused call does not.
            Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: pairs the successful CoInitializeEx of this thread.
                unsafe { windows::Win32::System::Com::CoUninitialize() };
            }
        }
    }

    /// The WMI connect may take this long (it runs on a helper thread; past it the source is given up).
    const WMI_CONNECT: Duration = Duration::from_secs(3);
    /// Each step of a WMI result may take this long.
    const WMI_NEXT_MS: i32 = 1000;
    /// A whole WMI query may take this long.
    const WMI_QUERY: Duration = Duration::from_secs(3);

    /// Why a WMI query gave no rows.
    #[derive(Debug, PartialEq)]
    pub(super) enum WmiFail {
        /// The provider did not answer within `WMI_NEXT_MS`: the source is given up for the run.
        TimedOut,
        /// Any other failure (the provider went away, a bad query).
        Failed,
    }

    /// A WMI namespace's services.
    pub(super) struct Wmi(windows::Win32::System::Wmi::IWbemServices);

    // SAFETY: the proxy is made in the multithreaded apartment, which every thread that holds a `Wmi` joins first
    // (`Com`), and an MTA proxy may be called from any thread of that apartment.
    unsafe impl Send for Wmi {}

    impl Wmi {
        /// Connects to `namespace` on a helper thread, waiting `WMI_CONNECT` at most. `com` proves the caller's thread
        /// joined the multithreaded apartment, so the proxy outlives the helper; a thread that could not join gets none.
        /// A connect past `WMI_CONNECT` is `TimedOut`; a missing namespace (the monitor does not run) is `Failed`.
        pub(super) fn connect(com: &Com, namespace: &str) -> Result<Wmi, WmiFail> {
            if !com.0 {
                return Err(WmiFail::Failed);
            }
            let ns = namespace.to_string();
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new()
                .name("flare-wmi-connect".into())
                .spawn(move || {
                    let com = Com::init();
                    // A late answer is dropped here, inside the apartment.
                    let _ = tx.send(com.0.then(|| Wmi::connect_here(&ns)).flatten());
                    drop(com);
                })
                .map_err(|_| WmiFail::Failed)?;
            // sync-ok: the probe or sampler worker, never the UI thread
            match rx.recv_timeout(WMI_CONNECT) {
                Ok(w) => w.ok_or(WmiFail::Failed),
                Err(mpsc::RecvTimeoutError::Timeout) => Err(WmiFail::TimedOut),
                Err(mpsc::RecvTimeoutError::Disconnected) => Err(WmiFail::Failed),
            }
        }

        fn connect_here(namespace: &str) -> Option<Wmi> {
            use windows::Win32::System::Com::{
                CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE,
                RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
            };
            use windows::Win32::System::Wmi::{
                IWbemContext, IWbemLocator, WBEM_FLAG_CONNECT_USE_MAX_WAIT, WbemLocator,
            };
            use windows::core::{BSTR, PCWSTR};
            const RPC_C_AUTHN_WINNT: u32 = 10;
            const RPC_C_AUTHZ_NONE: u32 = 0;
            // SAFETY: COM calls on this thread, which joined the MTA; every argument is a live BSTR or a null.
            unsafe {
                let loc: IWbemLocator =
                    CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
                let none = BSTR::new();
                let svc = loc
                    .ConnectServer(
                        &BSTR::from(namespace),
                        &none,
                        &none,
                        &none,
                        WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                        &none,
                        None::<&IWbemContext>,
                    )
                    .ok()?;
                CoSetProxyBlanket(
                    &svc,
                    RPC_C_AUTHN_WINNT,
                    RPC_C_AUTHZ_NONE,
                    PCWSTR::null(),
                    RPC_C_AUTHN_LEVEL_CALL,
                    RPC_C_IMP_LEVEL_IMPERSONATE,
                    None,
                    EOAC_NONE,
                )
                .ok()?;
                Some(Wmi(svc))
            }
        }

        /// The rows of a WQL query, read as LHM's `Sensor` (a property the class lacks reads empty, or 0).
        pub(super) fn rows(&self, wql: &str) -> Result<Vec<LhmRow>, WmiFail> {
            use windows::Win32::System::Wmi::{
                IWbemClassObject, IWbemContext, WBEM_FLAG_FORWARD_ONLY,
                WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WBEM_S_TIMEDOUT,
            };
            use windows::core::{BSTR, HRESULT};
            let flags =
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0);
            // SAFETY: a live services proxy and live BSTRs; the semisynchronous call returns at once.
            let en = unsafe {
                self.0.ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from(wql),
                    flags,
                    None::<&IWbemContext>,
                )
            }
            .map_err(|_| WmiFail::Failed)?;
            let mut out = Vec::new();
            // A provider that answers each step just inside `WMI_NEXT_MS` still gives up the worker after this.
            let deadline = Instant::now() + WMI_QUERY;
            // 64 steps of 16 rows at most: LHM lists a few hundred sensors.
            for _ in 0..64 {
                if Instant::now() > deadline {
                    return Err(WmiFail::TimedOut);
                }
                let mut objs: [Option<IWbemClassObject>; 16] = Default::default();
                let mut n = 0u32;
                // SAFETY: `objs` is the out array of the call; `n` receives how many it filled.
                let hr = unsafe { en.Next(WMI_NEXT_MS, &mut objs, &mut n) };
                if hr == HRESULT(WBEM_S_TIMEDOUT.0) {
                    return Err(WmiFail::TimedOut);
                }
                if hr.is_err() {
                    return Err(WmiFail::Failed);
                }
                for o in objs.iter().take(n as usize).flatten() {
                    out.push(LhmRow {
                        name: wmi_text(o, "Name"),
                        identifier: wmi_text(o, "Identifier"),
                        parent: wmi_text(o, "Parent"),
                        sensor_type: wmi_text(o, "SensorType"),
                        value: wmi_number(o, "Value").unwrap_or(f64::NAN),
                    });
                }
                if (n as usize) < objs.len() {
                    break;
                }
            }
            Ok(out)
        }
    }

    /// A property as a VARIANT, cleared after `f` reads it.
    fn wmi_prop<T>(
        o: &windows::Win32::System::Wmi::IWbemClassObject,
        name: &str,
        f: impl FnOnce(&windows::Win32::System::Variant::VARIANT) -> Option<T>,
    ) -> Option<T> {
        use windows::Win32::System::Variant::{VARIANT, VariantClear};
        use windows::core::PCWSTR;
        let n = wide(name);
        let mut v = VARIANT::default();
        // SAFETY: `n` is NUL-terminated and alive for the call; `v` is written by it and cleared below.
        unsafe {
            o.Get(PCWSTR(n.as_ptr()), 0, &mut v, None, None).ok()?;
            let out = f(&v);
            let _ = VariantClear(&mut v);
            out
        }
    }

    fn wmi_text(o: &windows::Win32::System::Wmi::IWbemClassObject, name: &str) -> String {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::System::Variant::VariantToStringAlloc;
        wmi_prop(o, name, |v| {
            // SAFETY: `v` is a live VARIANT; the string is allocated by the call and freed here.
            unsafe {
                let p = VariantToStringAlloc(v).ok()?;
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as *const c_void));
                s
            }
        })
        .unwrap_or_default()
    }

    fn wmi_number(o: &windows::Win32::System::Wmi::IWbemClassObject, name: &str) -> Option<f64> {
        wmi_prop(o, name, variant_number)
    }

    /// A VARIANT as a number (LHM's Value is a VT_R4); a text or an empty VARIANT reads none.
    fn variant_number(v: &windows::Win32::System::Variant::VARIANT) -> Option<f64> {
        use windows::Win32::System::Variant::{VT_EMPTY, VT_NULL, VariantToDouble};
        // SAFETY: `v` is a live VARIANT, only read.
        let vt = unsafe { v.Anonymous.Anonymous.vt };
        if vt == VT_EMPTY || vt == VT_NULL {
            return None;
        }
        // SAFETY: as above.
        unsafe { VariantToDouble(v) }.ok()
    }

    /// HWiNFO's shared memory, mapped read-only.
    pub(super) struct HwInfo {
        map: HANDLE,
        view: MEMORY_MAPPED_VIEW_ADDRESS,
        size: usize,
    }

    // SAFETY: a handle and a read-only view of this process, used by one thread at a time.
    unsafe impl Send for HwInfo {}

    impl HwInfo {
        pub(super) fn open() -> Option<Self> {
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::Memory::{
                FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW,
                UnmapViewOfFile, VirtualQuery,
            };
            let name = wide("Global\\HWiNFO_SENS_SM2");
            // SAFETY: a NUL-terminated name; read access only. The handle and the view are released in `drop`, or
            // here when a step fails.
            unsafe {
                let map = OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr());
                if map.is_null() {
                    return None;
                }
                let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, 0);
                if view.Value.is_null() {
                    CloseHandle(map);
                    return None;
                }
                let mut mbi: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
                let got = VirtualQuery(view.Value, &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>());
                if got == 0 || mbi.RegionSize < cpu_temp::HWINFO_HEADER {
                    UnmapViewOfFile(view);
                    CloseHandle(map);
                    return None;
                }
                Some(HwInfo {
                    map,
                    view,
                    size: mbi.RegionSize,
                })
            }
        }

        /// A copy of the header and the readings (as long as the header says, within the view), parsed; none while the
        /// poll time stands still (`watch`).
        pub(super) fn read(&self, watch: &mut cpu_temp::PollWatch) -> Option<f32> {
            let base = self.view.Value as *const u8;
            let mut head = [0u8; cpu_temp::HWINFO_HEADER];
            // SAFETY: the view holds `self.size` bytes, at least the header.
            unsafe { std::ptr::copy_nonoverlapping(base, head.as_mut_ptr(), head.len()) };
            let len = cpu_temp::hwinfo_len(&head)?;
            if len > self.size {
                return None;
            }
            let mut buf = vec![0u8; len];
            // SAFETY: `len` bytes lie inside the view (checked above).
            unsafe { std::ptr::copy_nonoverlapping(base, buf.as_mut_ptr(), len) };
            if !watch.fresh(cpu_temp::hwinfo_poll(&buf)?, Instant::now()) {
                return None;
            }
            cpu_temp::pick_hwinfo(&buf)
        }
    }

    impl Drop for HwInfo {
        fn drop(&mut self) {
            // SAFETY: mapped and opened in `open`, released once.
            unsafe {
                windows_sys::Win32::System::Memory::UnmapViewOfFile(self.view);
                windows_sys::Win32::Foundation::CloseHandle(self.map);
            }
        }
    }

    /// The ACPI thermal zones (Kelvin).
    const ACPI: [&str; 1] = ["\\Thermal Zone Information(*)\\Temperature"];
    /// LibreHardwareMonitor's namespace.
    pub(super) const LHM_NS: &str = "root\\LibreHardwareMonitor";

    /// While LHM is not connected it is looked for again this often (it may start after Flare, or list no CPU sensor
    /// yet). A timeout gives it up for the run instead.
    const LHM_RETRY: Duration = Duration::from_secs(30);

    /// The CPU temperature's sources, asked in `cpu_temp::Order` each tick. Nothing is opened up front: LHM is looked
    /// for on the first ask (then every `LHM_RETRY` while absent), HWiNFO on every ask while absent (one call that
    /// fails at once), and the ACPI zone only when no monitor answered.
    pub(super) struct CpuTemp {
        order: cpu_temp::Order,
        /// When the helper's pipe may be asked again (while it is absent or not the helper's: every `LHM_RETRY`).
        helper_next: Instant,
        /// LHM's services and the CPU package sensor's identifier.
        lhm: Option<(Wmi, String)>,
        /// When LHM may be looked for again; none once it timed out.
        lhm_next: Option<Instant>,
        hw: Option<HwInfo>,
        poll: cpu_temp::PollWatch,
        acpi: Option<Pdh>,
        acpi_tried: bool,
        /// Last, so the COM objects above are released before the thread leaves the apartment.
        com: Com,
    }

    impl CpuTemp {
        pub(super) fn open() -> Self {
            CpuTemp {
                order: cpu_temp::Order::default(),
                helper_next: Instant::now(),
                lhm: None,
                lhm_next: Some(Instant::now()),
                hw: None,
                poll: cpu_temp::PollWatch::default(),
                acpi: None,
                acpi_tried: false,
                com: Com::init(),
            }
        }

        fn lhm_gone(&mut self, why: &WmiFail) {
            self.lhm = None;
            self.lhm_next = match why {
                WmiFail::TimedOut => {
                    log::warn!(
                        "LibreHardwareMonitor did not answer in time; CPU temp stops reading it"
                    );
                    None
                }
                WmiFail::Failed => Some(Instant::now() + LHM_RETRY),
            };
        }

        /// LHM's namespace and its CPU package sensor, looked for when the retry time has come.
        fn find_lhm(&mut self) {
            if self.lhm.is_some() || !self.lhm_next.is_some_and(|t| Instant::now() >= t) {
                return;
            }
            let found = Wmi::connect(&self.com, LHM_NS).and_then(|w| {
                let rows = w.rows(cpu_temp::LHM_LIST)?;
                cpu_temp::pick_lhm(&rows)
                    .map(|id| (w, id))
                    .ok_or(WmiFail::Failed)
            });
            match found {
                Ok(l) => self.lhm = Some(l),
                Err(e) => self.lhm_gone(&e),
            }
        }

        /// The CPU temperature now, in the sources' order.
        pub(super) fn read(&mut self) -> Option<f32> {
            let mut order = std::mem::take(&mut self.order);
            let v = order.read(self);
            self.order = order;
            v
        }
    }

    impl cpu_temp::Sources for CpuTemp {
        /// The helper's frame (rule 1485): one pipe read of 32 bytes, bounded by 200 ms, trusted only from a
        /// SYSTEM-owned pipe served from session 0. While there is no such pipe it is asked every `LHM_RETRY`.
        fn helper(&mut self) -> Option<f32> {
            if Instant::now() < self.helper_next {
                return None;
            }
            match flare_temp_helper::win::client::read(Duration::from_millis(200)) {
                Ok(f) => f.celsius().and_then(cpu_temp::plausible),
                Err(_) => {
                    self.helper_next = Instant::now() + LHM_RETRY;
                    None
                }
            }
        }

        fn lhm(&mut self) -> Option<f32> {
            self.find_lhm();
            let (w, id) = self.lhm.as_ref()?;
            match w.rows(&cpu_temp::lhm_one(id)?) {
                Ok(rows) => rows.first().and_then(|r| cpu_temp::plausible(r.value)),
                // A failed query (LHM closed or restarted) drops the connection; it is looked for again next tick,
                // then every `LHM_RETRY`.
                Err(e) => {
                    self.lhm_gone(&e);
                    if e == WmiFail::Failed {
                        self.lhm_next = Some(Instant::now());
                    }
                    None
                }
            }
        }

        /// HWiNFO's reading; a failed or stale read lets go of the view, and the next ask opens it again (one cheap call
        /// that fails at once while HWiNFO is closed), so a restarted HWiNFO is found.
        fn hwinfo(&mut self) -> Option<f32> {
            if self.hw.is_none() {
                self.hw = HwInfo::open();
            }
            let v = self.hw.as_ref()?.read(&mut self.poll);
            if v.is_none() {
                self.hw = None;
            }
            v
        }

        fn acpi(&mut self) -> Option<f32> {
            if !self.acpi_tried {
                self.acpi_tried = true;
                self.acpi = Pdh::open(&ACPI);
            }
            let q = self.acpi.as_ref()?;
            if !q.collect() {
                return None;
            }
            cpu_temp::pick_acpi(q.array(0).into_iter().map(|(_, k)| k))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// LHM's `Value` is a 32-bit float (VT_R4): Flare's number path reads it; an empty property reads none.
        #[test]
        fn a_float_variant_reads_as_a_number() {
            use windows::Win32::System::Variant::{VARIANT, VT_R4};
            let mut v = VARIANT::default();
            assert_eq!(variant_number(&v), None, "VT_EMPTY");
            // SAFETY: a VT_R4 VARIANT with its float member set; nothing to free.
            unsafe {
                (*v.Anonymous.Anonymous).vt = VT_R4;
                (*v.Anonymous.Anonymous).Anonymous.fltVal = 52.5;
            }
            assert_eq!(variant_number(&v), Some(52.5));
        }
    }

    /// Each CPU temperature source on this PC, alone, with its cost; and the WMI path proved on namespaces every
    /// Windows has. Run with `--ignored --nocapture`.
    #[cfg(test)]
    mod live {
        use super::*;

        fn ms(t: Instant) -> f64 {
            t.elapsed().as_secs_f64() * 1e3
        }

        /// Rule 1485: what the CPU temperature helper's pipe gives on this PC (absent until the helper is installed).
        /// Read only: it opens the pipe like Flare does, with the server check, and installs nothing.
        #[test]
        #[ignore = "reads this PC's CPU temperature helper pipe and prints what it gives"]
        fn the_cpu_temp_helper_on_this_pc() {
            let t = Instant::now();
            let r = flare_temp_helper::win::client::read(Duration::from_millis(500));
            eprintln!("0. Flare's helper pipe: {r:?} in {:.1} ms", ms(t));
            if let Ok(f) = r {
                eprintln!("   celsius: {:?}, CCDs: {:?}", f.celsius(), f.ccds);
            }
        }

        #[test]
        #[ignore = "reads this PC's hardware monitors and prints what each source gives"]
        fn each_cpu_temp_source_on_this_pc() {
            let com = Com::init();
            let t = Instant::now();
            let cim = Wmi::connect(&com, "root\\cimv2")
                .map(|w| w.rows("SELECT Name FROM Win32_Processor"))
                .map(|r| r.map(|v| v.into_iter().map(|x| x.name).collect::<Vec<_>>()));
            eprintln!(
                "WMI path, root\\cimv2 Win32_Processor: {cim:?} in {:.1} ms",
                ms(t)
            );
            let t = Instant::now();
            let acpi_wmi = Wmi::connect(&com, "root\\wmi")
                .map(|w| w.rows("SELECT InstanceName FROM MSAcpi_ThermalZoneTemperature"))
                .map(|r| r.map(|v| v.len()));
            eprintln!(
                "root\\wmi MSAcpi_ThermalZoneTemperature rows: {acpi_wmi:?} in {:.1} ms",
                ms(t)
            );
            let t = Instant::now();
            let lhm = Wmi::connect(&com, LHM_NS);
            eprintln!(
                "1. LibreHardwareMonitor namespace: {} in {:.1} ms",
                if lhm.is_ok() { "connected" } else { "none" },
                ms(t)
            );
            if let Ok(w) = &lhm {
                let rows = w.rows(cpu_temp::LHM_LIST);
                eprintln!("   temperatures: {rows:?}");
                if let Ok(rows) = rows {
                    eprintln!("   picked: {:?}", cpu_temp::pick_lhm(&rows));
                }
            }
            let t = Instant::now();
            let hw = HwInfo::open();
            eprintln!(
                "2. HWiNFO shared memory: {} ({:?}) in {:.2} ms",
                if hw.is_some() { "mapped" } else { "none" },
                hw.as_ref()
                    .and_then(|h| h.read(&mut cpu_temp::PollWatch::default())),
                ms(t)
            );
            let t = Instant::now();
            let acpi = Pdh::open(&ACPI);
            let zones = acpi.as_ref().map(|q| q.array(0));
            eprintln!(
                "3. ACPI thermal zones (K): {zones:?} -> {:?} in {:.2} ms",
                zones
                    .as_ref()
                    .and_then(|z| cpu_temp::pick_acpi(z.iter().map(|(_, k)| *k))),
                ms(t)
            );
            let t = Instant::now();
            let mut all = CpuTemp::open();
            let first = all.read();
            let open = ms(t);
            let mut worst: f64 = 0.0;
            for _ in 0..5 {
                let t = Instant::now();
                let _ = all.read();
                worst = worst.max(ms(t));
            }
            eprintln!(
                "All in order: {first:?}; open and first read {open:.1} ms, a tick at most {worst:.3} ms"
            );
        }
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
        cpu_temp: Option<CpuTemp>,
    }

    impl WinReader {
        /// The CPU temperature's sources, made on first use (on the probe's or the worker's thread).
        fn cpu_temp(&mut self) -> &mut CpuTemp {
            self.cpu_temp.get_or_insert_with(CpuTemp::open)
        }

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
            // CPU temp is found apart (`cpu_temp_found`), so a slow monitor does not hold up the other items.
            c
        }

        fn cpu_temp_found(&mut self) -> bool {
            self.cpu_temp().read().is_some()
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
            if want("pc.cpu_temp") {
                r.cpu_temp = self.cpu_temp().read();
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
    use crate::pc_stats::{CpuTicks, bit, core_shares, cpu_share, rate};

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

    // ---- GPU and disk activity from the I/O Registry (public IOKit, no root, no entitlement) ----

    type IoObject = u32;
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOServiceMatching(name: *const libc::c_char) -> CFTypeRef;
        fn IOServiceGetMatchingServices(
            main_port: u32,
            matching: CFTypeRef,
            existing: *mut IoObject,
        ) -> i32;
        fn IOIteratorNext(iterator: IoObject) -> IoObject;
        fn IOObjectRelease(object: IoObject) -> i32;
        fn IORegistryEntryCreateCFProperty(
            entry: IoObject,
            key: CFTypeRef,
            allocator: CFTypeRef,
            options: u32,
        ) -> CFTypeRef;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFDictionaryGetTypeID() -> usize;
        fn CFNumberGetTypeID() -> usize;
    }
    /// `kCFNumberSInt64Type`: the byte counters pass 2^31.
    const I64: isize = 4;

    /// A CF string for `s`, released when dropped.
    struct CfStr(CFTypeRef);

    impl CfStr {
        fn new(s: &str) -> Option<Self> {
            let c = CString::new(s).ok()?;
            // SAFETY: `c` is NUL-terminated and UTF-8; the new string is owned here.
            let k = unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8) };
            (!k.is_null()).then_some(CfStr(k))
        }
    }

    impl Drop for CfStr {
        fn drop(&mut self) {
            // SAFETY: created in `new`, released once.
            unsafe { CFRelease(self.0) };
        }
    }

    /// For every registry entry of the IOKit `class`, its dictionary property `prop`, handed to `each` as a lookup of
    /// integer values by key. False when no entry has the dictionary (a Mac or VM without that driver).
    fn each_dict(
        class: &str,
        prop: &str,
        mut each: impl FnMut(&dyn Fn(&str) -> Option<i64>),
    ) -> bool {
        let (Ok(cls), Some(prop)) = (CString::new(class), CfStr::new(prop)) else {
            return false;
        };
        let mut found = false;
        // SAFETY: the matching dictionary is consumed by IOServiceGetMatchingServices; each entry and the iterator are
        // released once; the property is a copy released here, its values borrowed from it while it lives.
        unsafe {
            let matching = IOServiceMatching(cls.as_ptr());
            if matching.is_null() {
                return false;
            }
            let mut it: IoObject = 0;
            // Port 0 is kIOMainPortDefault.
            if IOServiceGetMatchingServices(0, matching, &mut it) != 0 {
                return false;
            }
            loop {
                let entry = IOIteratorNext(it);
                if entry == 0 {
                    break;
                }
                let d = IORegistryEntryCreateCFProperty(entry, prop.0, std::ptr::null(), 0);
                if !d.is_null() {
                    if CFGetTypeID(d) == CFDictionaryGetTypeID() {
                        found = true;
                        let get = |k: &str| {
                            let k = CfStr::new(k)?;
                            let v = CFDictionaryGetValue(d, k.0);
                            if v.is_null() || CFGetTypeID(v) != CFNumberGetTypeID() {
                                return None;
                            }
                            let mut n: i64 = 0;
                            (CFNumberGetValue(v, I64, (&raw mut n).cast()) != 0).then_some(n)
                        };
                        each(&get);
                    }
                    CFRelease(d);
                }
                IOObjectRelease(entry);
            }
            IOObjectRelease(it);
        }
        found
    }

    /// One GPU's "PerformanceStatistics" (the keys are not documented; as `ioreg -c IOAccelerator` shows them).
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub(super) struct GpuStat {
        /// The load, 0 to 1.
        load: Option<f32>,
        /// Memory the GPU uses, in bytes.
        used: Option<u64>,
        /// Its own memory in all (a GPU with VRAM); none for one that shares the Mac's RAM.
        total: Option<u64>,
    }

    /// Reads one GPU's statistics. Load: "Device Utilization %" (Apple silicon, measured), else "GPU Activity(%)".
    /// Memory: "vramUsedBytes" with "vramFreeBytes" for a GPU with VRAM, else "In use system memory" (Apple silicon,
    /// measured; unified memory, so the total is the Mac's RAM).
    pub(super) fn gpu_stat(get: &dyn Fn(&str) -> Option<i64>) -> GpuStat {
        let n = |k: &str| get(k).and_then(|v| u64::try_from(v).ok());
        let load = n("Device Utilization %")
            .or_else(|| n("GPU Activity(%)"))
            .map(|p| (p.min(100) as f32) / 100.0);
        let (used, total) = match (n("vramUsedBytes"), n("vramFreeBytes")) {
            (Some(u), Some(f)) if u.saturating_add(f) > 0 => (Some(u), Some(u.saturating_add(f))),
            _ => (n("In use system memory"), None),
        };
        GpuStat { load, used, total }
    }

    /// The busiest GPU's load, and VRAM: a GPU with its own memory first, else the first that shares `ram` (the Mac's
    /// RAM in bytes).
    pub(super) fn gpu_reading(
        gpus: &[GpuStat],
        ram: Option<u64>,
    ) -> (Option<f32>, Option<(u64, u64)>) {
        let load = gpus.iter().filter_map(|g| g.load).reduce(f32::max);
        let own = gpus
            .iter()
            .find_map(|g| g.used.zip(g.total))
            .map(|(u, t)| (u.min(t), t));
        let shared = || {
            let ram = ram.filter(|r| *r > 0)?;
            gpus.iter().find_map(|g| g.used).map(|u| (u.min(ram), ram))
        };
        (load, own.or_else(shared))
    }

    /// Every GPU's statistics (IOAccelerator); none when no GPU has them.
    fn gpus() -> Option<Vec<GpuStat>> {
        let mut out = Vec::new();
        each_dict("IOAccelerator", "PerformanceStatistics", |get| {
            out.push(gpu_stat(get))
        });
        (!out.is_empty()).then_some(out)
    }

    /// Bytes read and written since boot over every block storage driver (the "Statistics" `iostat` reads); none when
    /// no driver has them.
    pub(super) fn disk_bytes_of(drives: &[(Option<i64>, Option<i64>)]) -> Option<(u64, u64)> {
        let n = |v: Option<i64>| v.and_then(|v| u64::try_from(v).ok()).unwrap_or(0);
        (!drives.is_empty()).then(|| {
            drives.iter().fold((0u64, 0u64), |(r, w), d| {
                (r.saturating_add(n(d.0)), w.saturating_add(n(d.1)))
            })
        })
    }

    fn disk_bytes() -> Option<(u64, u64)> {
        let mut drives = Vec::new();
        each_dict("IOBlockStorageDriver", "Statistics", |get| {
            drives.push((get("Bytes (Read)"), get("Bytes (Write)")))
        });
        disk_bytes_of(&drives)
    }

    /// Disk (read, write) bytes a second between two totals `secs` apart; none when a total went back (a drive was
    /// ejected) or no time passed.
    pub(super) fn disk_rates(before: (u64, u64), now: (u64, u64), secs: f64) -> Option<(f64, f64)> {
        rate(before.0, now.0, secs).zip(rate(before.1, now.1, secs))
    }

    #[derive(Default)]
    pub struct MacReader {
        cpu: Option<CpuTicks>,
        cores: Option<Vec<CpuTicks>>,
        net: Option<(u32, u32, Instant)>,
        disk_io: Option<(u64, u64, Instant)>,
    }

    impl Reader for MacReader {
        fn caps(&mut self) -> Caps {
            let mut c = Caps::basic();
            c.battery = battery().is_some();
            let (load, vram) =
                gpu_reading(&gpus().unwrap_or_default(), flare_proc::installed_ram());
            c.gpu = load.is_some();
            c.vram = vram.is_some();
            c.disk_io = disk_bytes().is_some();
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
            if want("pc.gpu") || want("pc.vram") {
                let (load, vram) =
                    gpu_reading(&gpus().unwrap_or_default(), flare_proc::installed_ram());
                r.gpu = load.filter(|_| want("pc.gpu"));
                r.vram = vram.filter(|_| want("pc.vram"));
            }
            if want("pc.disk_io") {
                let now = disk_bytes().map(|(rd, wr)| (rd, wr, Instant::now()));
                r.disk_io = match (self.disk_io, now) {
                    (Some((r0, w0, t0)), Some((r1, w1, t1))) => {
                        disk_rates((r0, w0), (r1, w1), t1.duration_since(t0).as_secs_f64())
                    }
                    _ => None,
                };
                self.disk_io = now;
            } else {
                self.disk_io = None;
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

    #[cfg(test)]
    mod tests {
        use std::collections::HashMap;

        use super::*;

        /// A fixed "PerformanceStatistics" or "Statistics" dictionary.
        fn dict(pairs: &[(&str, i64)]) -> impl Fn(&str) -> Option<i64> {
            let m: HashMap<String, i64> = pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect();
            move |k| m.get(k).copied()
        }

        /// Rule 1941: Apple silicon's keys as `ioreg -c IOAccelerator` showed them on an M5 Pro (2026-12-22).
        #[test]
        fn apple_silicon_gpu_statistics_read_load_and_shared_memory() {
            let g = gpu_stat(&dict(&[
                ("Device Utilization %", 54),
                ("Renderer Utilization %", 53),
                ("In use system memory", 1_752_432_640),
                ("Alloc system memory", 5_524_324_352),
            ]));
            assert_eq!(g.load, Some(0.54));
            assert_eq!(g.used, Some(1_752_432_640));
            assert_eq!(g.total, None, "unified memory has no VRAM total of its own");
            let ram = 25_769_803_776;
            let (load, vram) = gpu_reading(&[g], Some(ram));
            assert_eq!(load, Some(0.54));
            assert_eq!(vram, Some((1_752_432_640, ram)));
            // No RAM figure: no VRAM, the load still.
            assert_eq!(gpu_reading(&[g], None), (Some(0.54), None));
        }

        /// Rule 1941: a GPU with its own memory wins for VRAM; the busiest GPU gives the load; odd values are kept in
        /// range, and a GPU without statistics gives nothing.
        #[test]
        fn gpu_statistics_with_vram_the_busiest_gpu_and_odd_values() {
            let igpu = gpu_stat(&dict(&[
                ("GPU Activity(%)", 5),
                ("In use system memory", 100),
            ]));
            let dgpu = gpu_stat(&dict(&[
                ("Device Utilization %", 140),
                ("vramUsedBytes", 3 << 30),
                ("vramFreeBytes", 5 << 30),
            ]));
            assert_eq!(igpu.load, Some(0.05));
            assert_eq!(dgpu.load, Some(1.0), "a load past 100% is 100%");
            assert_eq!(
                gpu_reading(&[igpu, dgpu], Some(1 << 34)),
                (Some(1.0), Some((3 << 30, 8 << 30)))
            );
            let none = gpu_stat(&dict(&[("Device Utilization %", -1)]));
            assert_eq!(none, GpuStat::default());
            assert_eq!(gpu_reading(&[none], Some(1 << 34)), (None, None));
            assert_eq!(gpu_reading(&[], Some(1 << 34)), (None, None));
        }

        /// Rule 1942: the drives' byte counters are summed (one without statistics counts 0), and the rate is the
        /// delta over the time; a counter that went back gives no rate.
        #[test]
        fn disk_activity_is_the_summed_counters_delta() {
            let a = dict(&[
                ("Bytes (Read)", 69_822_468_096),
                ("Bytes (Write)", 41_884_295_168),
            ]);
            let b = dict(&[("Bytes (Read)", 0), ("Bytes (Write)", 0)]);
            let c = dict(&[("Operations (Read)", 7)]);
            let drives: Vec<_> = [&a as &dyn Fn(&str) -> Option<i64>, &b, &c]
                .iter()
                .map(|g| (g("Bytes (Read)"), g("Bytes (Write)")))
                .collect();
            let t0 = disk_bytes_of(&drives).unwrap();
            assert_eq!(t0, (69_822_468_096, 41_884_295_168));
            assert_eq!(
                disk_bytes_of(&[]),
                None,
                "no driver: disk activity is left out"
            );
            let t1 = (t0.0 + 4_000_000, t0.1 + 1_000_000);
            assert_eq!(disk_rates(t0, t1, 2.0), Some((2_000_000.0, 500_000.0)));
            assert_eq!(
                disk_rates(t1, t0, 2.0),
                None,
                "an ejected drive takes its bytes away"
            );
            assert_eq!(disk_rates(t0, t1, 0.0), None);
        }

        /// Rules 1941 and 1942 on this Mac: the probe finds GPU, VRAM and disk activity, and two readings give values.
        /// On CI's virtual Mac a stat the VM lacks may be absent; the probe and the readings must still agree.
        #[test]
        fn this_mac_reads_its_gpu_vram_and_disk_activity() {
            let mut r = MacReader::default();
            let caps = r.caps();
            if std::env::var_os("CI").is_none() {
                assert!(caps.gpu && caps.vram && caps.disk_io, "{caps:?}");
            }
            let w = bit("pc.gpu") | bit("pc.vram") | bit("pc.disk_io");
            let first = r.read(w);
            assert_eq!(first.disk_io, None, "a rate needs two readings");
            std::thread::sleep(std::time::Duration::from_millis(200)); // sync-ok: a test on the real machine
            let next = r.read(w);
            assert_eq!(next.gpu.is_some(), caps.gpu, "{next:?}");
            assert_eq!(next.vram.is_some(), caps.vram, "{next:?}");
            assert_eq!(next.disk_io.is_some(), caps.disk_io, "{next:?}");
            assert!(next.gpu.is_none_or(|g| (0.0..=1.0).contains(&g)));
            assert!(next.vram.is_none_or(|(u, t)| u <= t && t > 0));
            // Only what is wanted is read.
            let only = r.read(bit("pc.gpu"));
            assert_eq!((only.vram, only.disk_io), (None, None));
        }
    }
}
