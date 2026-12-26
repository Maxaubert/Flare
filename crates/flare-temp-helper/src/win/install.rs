//! The Windows [`Sys`] for `--install` and `--uninstall` (run elevated). Places come from the known-folder API and
//! `GetSystemDirectoryW`, never from environment variables the unelevated caller could have set.
//!
//! Rule 1480: the service runs only from `<Program Files>\Flare Helper\flare-temp-helper.exe`. Before the service is
//! pointed at it, the folder's and the exe's owner and DACL are checked: only SYSTEM, Administrators and
//! TrustedInstaller may write. A LocalSystem service whose exe a user can replace would give any program SYSTEM.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_CANNOT_ACCEPT_CTRL,
    ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE, GetLastError, HLOCAL, LocalFree,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_TYPE_DISK, GetFileType, MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE,
    REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegCloseKey, RegCreateKeyExW,
    RegDeleteKeyExW, RegGetValueW, RegSetValueExW,
};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_ACTION,
    SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE,
    SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS,
    SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, SERVICE_CONTROL_STOP, SERVICE_DELAYED_AUTO_START_INFO,
    SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW, SERVICE_QUERY_STATUS,
    SERVICE_REQUIRED_PRIVILEGES_INFOW, SERVICE_START, SERVICE_STATUS, SERVICE_STOP,
    SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS, StartServiceW,
};
use windows_sys::Win32::System::Services::{
    QueryServiceStatusEx, SC_STATUS_PROCESS_INFO, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
    SERVICE_FAILURE_ACTIONS_FLAG, SERVICE_STATUS_PROCESS,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, GetExitCodeProcess, OpenProcess, PROCESS_INFORMATION,
    PROCESS_SYNCHRONIZE, STARTUPINFOW, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

use super::sd::{Ace, admin_only, dacl_aces, sid_text};
use super::wide;
use crate::install_plan::{PawnIoFail, Record, Sys, record_from};
use crate::pins;
use crate::{
    APPS_KEY, APPS_NAME, EXE_NAME, INSTALL_DIR, PAWNIO_KEY, RECORD_KEY, SERVICE_DISPLAY,
    SERVICE_NAME,
};

/// How long PawnIO's installer or uninstaller may take.
const SETUP_WAIT: Duration = Duration::from_secs(600);
/// How long a stopping service is waited for.
const STOP_WAIT: Duration = Duration::from_secs(20);
/// The service's privileges: only these two (NUL-separated, double NUL at the end).
const PRIVILEGES: &str = "SeChangeNotifyPrivilege\0SeCreateGlobalPrivilege\0";
const DESCRIPTION: &str = "Reads the AMD CPU temperature through the PawnIO driver for Flare's quick view. Read only; one fixed pipe.";

/// `C:\Program Files` from the known-folder API.
pub fn program_files() -> Result<PathBuf, String> {
    let mut p: *mut u16 = std::ptr::null_mut();
    // SAFETY: a known folder id; `p` receives a CoTaskMemAlloc'd string, freed below.
    let hr = unsafe {
        SHGetKnownFolderPath(
            &FOLDERID_ProgramFiles,
            KF_FLAG_DEFAULT as u32,
            std::ptr::null_mut(),
            &mut p,
        )
    };
    if hr != 0 || p.is_null() {
        return Err(format!("no Program Files folder ({hr:#x})"));
    }
    // SAFETY: `p` is a NUL-ended string from the call above, read up to its NUL, then freed once.
    let s = unsafe {
        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        CoTaskMemFree(p as *const _);
        s
    };
    Ok(PathBuf::from(s))
}

/// The installed helper's folder and exe.
pub fn installed_exe() -> Result<PathBuf, String> {
    Ok(program_files()?.join(INSTALL_DIR).join(EXE_NAME))
}

/// The owner and the allow and deny ACEs of a file or folder.
fn file_acl(path: &Path) -> Result<(String, Option<Vec<Ace>>), String> {
    let w = wide(path.as_os_str());
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `w` is NUL-ended; `owner` and `dacl` point into `sd`, freed below.
    let e = unsafe {
        GetNamedSecurityInfoW(
            w.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if e != 0 {
        return Err(format!(
            "could not read the ACL of {} ({e})",
            path.display()
        ));
    }
    // SAFETY: `owner` and `dacl` point into `sd`, which lives until the free below.
    let out = unsafe {
        let o = sid_text(owner).unwrap_or_default();
        let aces = if dacl.is_null() {
            Ok(None)
        } else {
            dacl_aces(dacl).map(Some)
        };
        LocalFree(sd as HLOCAL);
        aces.map(|a| (o, a))
    };
    out.map_err(|e| format!("{}: {e}", path.display()))
}

/// Rule 1480: Err unless only SYSTEM, Administrators and TrustedInstaller may write `path` and one of them owns it.
pub fn check_admin_only(path: &Path) -> Result<(), String> {
    let (owner, aces) = file_acl(path)?;
    admin_only(&owner, aces.as_deref()).map_err(|e| format!("{}: {e}", path.display()))
}

/// A service manager or service handle, closed on drop.
struct Sc(SC_HANDLE);

impl Drop for Sc {
    fn drop(&mut self) {
        // SAFETY: a handle from OpenSCManagerW, OpenServiceW or CreateServiceW, closed once.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn scm(access: u32) -> Result<Sc, String> {
    // SAFETY: the local machine's active database.
    let h = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), access) };
    if h.is_null() {
        Err(super::last_error("OpenSCManager"))
    } else {
        Ok(Sc(h))
    }
}

/// The service, or none when it does not exist.
fn service(m: &Sc, access: u32) -> Result<Option<Sc>, String> {
    let name = wide(SERVICE_NAME);
    // SAFETY: a live manager handle; a NUL-ended name.
    let h = unsafe { OpenServiceW(m.0, name.as_ptr(), access) };
    if !h.is_null() {
        return Ok(Some(Sc(h)));
    }
    // SAFETY: the last error of the call above.
    if unsafe { GetLastError() } == ERROR_SERVICE_DOES_NOT_EXIST {
        Ok(None)
    } else {
        Err(super::last_error("OpenService"))
    }
}

/// The running service's process, for a wait on its exit (none when it is not running or cannot be opened).
fn service_process(s: &Sc) -> Option<OwnedHandle> {
    // SAFETY: an all-zero SERVICE_STATUS_PROCESS is valid for the out-parameter.
    let mut sp: SERVICE_STATUS_PROCESS = unsafe { std::mem::zeroed() };
    let mut need = 0u32;
    // SAFETY: a live service handle opened with SERVICE_QUERY_STATUS; `sp` holds the size given.
    let ok = unsafe {
        QueryServiceStatusEx(
            s.0,
            SC_STATUS_PROCESS_INFO,
            (&mut sp as *mut SERVICE_STATUS_PROCESS).cast(),
            std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut need,
        )
    };
    if ok == 0 || sp.dwProcessId == 0 {
        return None;
    }
    // SAFETY: a process id from the service manager; only SYNCHRONIZE is asked for.
    let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, sp.dwProcessId) };
    // SAFETY: a fresh process handle, owned from here.
    (!h.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(h) })
}

/// Stops the service and waits until it has, and until its process has exited: Windows reports STOPPED a moment
/// before the process is gone, and a copy over (or a delete of) its exe in that moment fails.
fn stop_and_wait(s: &Sc) -> Result<(), String> {
    let until = Instant::now() + STOP_WAIT;
    let process = service_process(s);
    stop_service_only(s, until)?;
    if let Some(p) = process {
        let left = until.saturating_duration_since(Instant::now());
        // SAFETY: a live process handle opened with SYNCHRONIZE; a bounded wait.
        if unsafe { WaitForSingleObject(p.as_raw_handle(), left.as_millis() as u32) }
            != WAIT_OBJECT_0
        {
            return Err("the service's process did not exit".into());
        }
    }
    Ok(())
}

/// What a refused stop means for the wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StopRefused {
    /// It does not run: done.
    NotRunning,
    /// It takes no control right now, as while it is already stopping: wait for STOPPED.
    Wait,
    Failed,
}

/// Pure: [`StopRefused`] for the error `ControlService` left.
fn stop_refused(error: u32) -> StopRefused {
    match error {
        ERROR_SERVICE_NOT_ACTIVE => StopRefused::NotRunning,
        ERROR_SERVICE_CANNOT_ACCEPT_CTRL => StopRefused::Wait,
        _ => StopRefused::Failed,
    }
}

/// Stops the service and waits until it reports STOPPED (before `until`).
fn stop_service_only(s: &Sc, until: Instant) -> Result<(), String> {
    // SAFETY: an all-zero SERVICE_STATUS is valid for the out-parameter.
    let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    // SAFETY: a live service handle opened with SERVICE_STOP.
    if unsafe { ControlService(s.0, SERVICE_CONTROL_STOP, &mut st) } == 0 {
        // SAFETY: the last error of the call above.
        let e = unsafe { GetLastError() };
        match stop_refused(e) {
            StopRefused::NotRunning => return Ok(()),
            StopRefused::Wait => {}
            StopRefused::Failed => return Err(format!("could not stop the service ({e})")),
        }
    }
    while Instant::now() < until {
        // SAFETY: a live service handle opened with SERVICE_QUERY_STATUS.
        if unsafe { QueryServiceStatus(s.0, &mut st) } != 0 && st.dwCurrentState == SERVICE_STOPPED
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200)); // sync-ok: the elevated installer waits for the service to stop
    }
    Err("the service did not stop".into())
}

/// Runs `exe args` with no window and waits: its exit code.
fn run_wait(exe: &Path, args: &str) -> Result<u32, String> {
    let mut cmd = wide(format!("\"{}\" {args}", exe.display()));
    let app = wide(exe.as_os_str());
    // SAFETY: an all-zero STARTUPINFOW with its size set is a valid empty one.
    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    // SAFETY: an all-zero PROCESS_INFORMATION is valid for the out-parameter.
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the application name is the full path (no search), the command line is writable and NUL-ended.
    let ok = unsafe {
        CreateProcessW(
            app.as_ptr(),
            cmd.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_NO_WINDOW,
            std::ptr::null(),
            std::ptr::null(),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(super::last_error("CreateProcess"));
    }
    // SAFETY: fresh process and thread handles, owned (and closed) from here.
    let (p, _t) = unsafe {
        (
            OwnedHandle::from_raw_handle(pi.hProcess),
            OwnedHandle::from_raw_handle(pi.hThread),
        )
    };
    let mut code = 0u32;
    // SAFETY: a live process handle; a bounded wait.
    let done = unsafe {
        WaitForSingleObject(p.as_raw_handle(), SETUP_WAIT.as_millis() as u32) == WAIT_OBJECT_0
            && GetExitCodeProcess(p.as_raw_handle(), &mut code) != 0
    };
    if done {
        Ok(code)
    } else {
        Err(format!("{} did not finish", exe.display()))
    }
}

/// An open HKLM key (64-bit view), closed on drop.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: a key from RegCreateKeyExW, closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn create(path: &str) -> Result<Key, String> {
        let w = wide(path);
        let mut hk: HKEY = std::ptr::null_mut();
        // SAFETY: HKLM; a NUL-ended subkey; default security (inherited: users read, admins write).
        let e = unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                w.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE | KEY_WOW64_64KEY,
                std::ptr::null(),
                &mut hk,
                std::ptr::null_mut(),
            )
        };
        if e != 0 {
            Err(format!("could not create HKLM\\{path} ({e})"))
        } else {
            Ok(Key(hk))
        }
    }

    fn set_str(&self, name: &str, value: &str) -> Result<(), String> {
        let n = wide(name);
        let v = wide(value);
        // SAFETY: an open key; the value is NUL-ended UTF-16 of the byte length given.
        let e = unsafe {
            RegSetValueExW(
                self.0,
                n.as_ptr(),
                0,
                REG_SZ,
                v.as_ptr().cast(),
                (v.len() * 2) as u32,
            )
        };
        if e != 0 {
            Err(format!("could not write {name} ({e})"))
        } else {
            Ok(())
        }
    }

    fn set_dword(&self, name: &str, value: u32) -> Result<(), String> {
        let n = wide(name);
        let v = value.to_le_bytes();
        // SAFETY: an open key; a 4-byte DWORD.
        let e = unsafe { RegSetValueExW(self.0, n.as_ptr(), 0, REG_DWORD, v.as_ptr(), 4) };
        if e != 0 {
            Err(format!("could not write {name} ({e})"))
        } else {
            Ok(())
        }
    }
}

/// A string value under HKLM (64-bit view).
pub fn read_str(path: &str, name: &str) -> Option<String> {
    let (k, n) = (wide(path), wide(name));
    let mut buf = [0u16; 512];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: NUL-ended names; `buf` holds `len` bytes.
    let e = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            k.as_ptr(),
            n.as_ptr(),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if e != 0 {
        return None;
    }
    let chars = (len as usize / 2).min(buf.len());
    let end = buf[..chars].iter().position(|c| *c == 0).unwrap_or(chars);
    Some(String::from_utf16_lossy(&buf[..end]))
}

/// A DWORD value under HKLM (64-bit view).
pub fn read_dword(path: &str, name: &str) -> Option<u32> {
    let (k, n) = (wide(path), wide(name));
    let mut v = 0u32;
    let mut len = 4u32;
    // SAFETY: NUL-ended names; `v` holds 4 bytes.
    let e = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            k.as_ptr(),
            n.as_ptr(),
            RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY,
            std::ptr::null_mut(),
            (&mut v as *mut u32).cast(),
            &mut len,
        )
    };
    (e == 0).then_some(v)
}

/// The record, as Flare and the installer read it (users may read it; only admins write it).
pub fn read_record() -> Option<Record> {
    record_from(
        read_str(RECORD_KEY, "Version").as_deref(),
        read_dword(RECORD_KEY, "InstalledPawnIO"),
        read_dword(RECORD_KEY, "RestartPending"),
    )
}

/// PawnIO's installed version, from its own Apps entry.
pub fn pawnio_version() -> Option<String> {
    read_str(PAWNIO_KEY, "DisplayVersion")
}

fn delete_key(path: &str) -> Result<(), String> {
    let w = wide(path);
    // SAFETY: HKLM; a NUL-ended subkey; the 64-bit view.
    let e = unsafe { RegDeleteKeyExW(HKEY_LOCAL_MACHINE, w.as_ptr(), KEY_WOW64_64KEY, 0) };
    if e == 0 || e == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("could not delete HKLM\\{path} ({e})"))
    }
}

/// Reads at most `max` bytes of `file`, a file on a local drive (`C:\...`): a share (`\\host\...`), a device or a
/// pipe path is refused, so the elevated process never logs in to a host the caller chose or reads without end. One
/// handle: the size cannot change between a check and the read. A file over `max` is not the pinned installer.
pub(crate) fn read_local_bounded(file: &Path, max: u64) -> Result<Vec<u8>, PawnIoFail> {
    use std::io::Read;
    use std::path::{Component, Prefix};
    let on_a_drive = matches!(
        file.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    );
    if !on_a_drive {
        return Err(PawnIoFail::Other(format!(
            "{} is not on a local drive",
            file.display()
        )));
    }
    let f = std::fs::File::open(file).map_err(|e| PawnIoFail::Other(e.to_string()))?; // sync-ok: elevated installer
    // SAFETY: a live file handle.
    if unsafe { GetFileType(f.as_raw_handle()) } != FILE_TYPE_DISK {
        return Err(PawnIoFail::Other(format!(
            "{} is not a file",
            file.display()
        )));
    }
    let mut bytes = Vec::new();
    f.take(max + 1)
        .read_to_end(&mut bytes) // sync-ok: elevated installer
        .map_err(|e| PawnIoFail::Other(e.to_string()))?;
    if bytes.len() as u64 > max {
        return Err(PawnIoFail::Hash);
    }
    Ok(bytes)
}

pub struct WinSys {
    dir: PathBuf,
    exe: PathBuf,
}

impl WinSys {
    pub fn new() -> Result<WinSys, String> {
        let dir = program_files()?.join(INSTALL_DIR);
        Ok(WinSys {
            exe: dir.join(EXE_NAME),
            dir,
        })
    }

    fn running_installed_copy(&self) -> bool {
        let me = std::env::current_exe()
            .ok()
            .and_then(|p| p.canonicalize().ok()); // sync-ok: the elevated installer
        let it = self.exe.canonicalize().ok(); // sync-ok: the elevated installer
        me.is_some() && me == it
    }
}

impl Sys for WinSys {
    fn stop_service(&mut self) -> Result<(), String> {
        let m = scm(SC_MANAGER_CONNECT)?;
        match service(&m, SERVICE_STOP | SERVICE_QUERY_STATUS)? {
            Some(s) => stop_and_wait(&s),
            None => Ok(()),
        }
    }

    fn copy_self(&mut self) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?; // sync-ok: elevated installer
        check_admin_only(&self.dir)?;
        if !self.running_installed_copy() {
            let me = std::env::current_exe().map_err(|e| e.to_string())?;
            std::fs::copy(&me, &self.exe).map_err(|e| format!("{}: {e}", self.exe.display()))?; // sync-ok: elevated installer
        }
        check_admin_only(&self.exe)
    }

    fn pawnio_version(&self) -> Option<String> {
        pawnio_version()
    }

    fn install_pawnio(&mut self, file: &Path) -> Result<u32, PawnIoFail> {
        let bytes = read_local_bounded(file, pins::PAWNIO_SETUP_MAX)?;
        // The copy lives in the admin-only folder; it is hashed there, so no user process can swap it after the check.
        let copy = self.dir.join("PawnIO_setup.exe");
        std::fs::write(&copy, &bytes).map_err(|e| PawnIoFail::Other(e.to_string()))?; // sync-ok: elevated installer
        let there = std::fs::read(&copy).map_err(|e| PawnIoFail::Other(e.to_string()))?; // sync-ok: elevated installer
        if !pins::setup_ok(&there) {
            let _ = std::fs::remove_file(&copy); // sync-ok: elevated installer
            return Err(PawnIoFail::Hash);
        }
        let code = run_wait(&copy, pins::PAWNIO_SETUP_ARGS).map_err(PawnIoFail::Other);
        let _ = std::fs::remove_file(&copy); // sync-ok: elevated installer
        code
    }

    fn create_service(&mut self) -> Result<(), String> {
        let m = scm(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
        let bin = wide(format!("\"{}\" --service", self.exe.display()));
        let display = wide(SERVICE_DISPLAY);
        let s = match service(&m, SERVICE_ALL_ACCESS)? {
            Some(s) => {
                // SAFETY: a live service handle with SERVICE_CHANGE_CONFIG; NUL-ended strings; nulls keep the rest.
                let ok = unsafe {
                    ChangeServiceConfigW(
                        s.0,
                        SERVICE_WIN32_OWN_PROCESS,
                        SERVICE_AUTO_START,
                        SERVICE_ERROR_NORMAL,
                        bin.as_ptr(),
                        std::ptr::null(),
                        std::ptr::null_mut(),
                        std::ptr::null(),
                        std::ptr::null(),
                        std::ptr::null(),
                        display.as_ptr(),
                    )
                };
                if ok == 0 {
                    return Err(super::last_error("ChangeServiceConfig"));
                }
                s
            }
            None => {
                let name = wide(SERVICE_NAME);
                // SAFETY: a live manager handle with SC_MANAGER_CREATE_SERVICE; NUL-ended strings; a null account
                // is LocalSystem.
                let h = unsafe {
                    CreateServiceW(
                        m.0,
                        name.as_ptr(),
                        display.as_ptr(),
                        SERVICE_ALL_ACCESS,
                        SERVICE_WIN32_OWN_PROCESS,
                        SERVICE_AUTO_START,
                        SERVICE_ERROR_NORMAL,
                        bin.as_ptr(),
                        std::ptr::null(),
                        std::ptr::null_mut(),
                        std::ptr::null(),
                        std::ptr::null(),
                        std::ptr::null(),
                    )
                };
                if h.is_null() {
                    return Err(super::last_error("CreateService"));
                }
                Sc(h)
            }
        };
        let mut desc = wide(DESCRIPTION);
        let d = SERVICE_DESCRIPTIONW {
            lpDescription: desc.as_mut_ptr(),
        };
        let delayed = SERVICE_DELAYED_AUTO_START_INFO {
            fDelayedAutostart: 1,
        };
        let mut actions = [SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 5000,
        }; 3];
        let failure = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 86_400,
            lpRebootMsg: std::ptr::null_mut(),
            lpCommand: std::ptr::null_mut(),
            cActions: actions.len() as u32,
            lpsaActions: actions.as_mut_ptr(),
        };
        // A stop with an error code (a squatter on the pipe name, a failed pipe instance) restarts the service too,
        // not only a crash. The last action repeats for every later failure, so it keeps trying every 5 s.
        let non_crash = SERVICE_FAILURE_ACTIONS_FLAG {
            fFailureActionsOnNonCrashFailures: 1,
        };
        let mut privs: Vec<u16> = PRIVILEGES.encode_utf16().chain([0]).collect();
        let p = SERVICE_REQUIRED_PRIVILEGES_INFOW {
            pmszRequiredPrivileges: privs.as_mut_ptr(),
        };
        // SAFETY: a live service handle with SERVICE_CHANGE_CONFIG; each info struct and what it points at outlives
        // its call.
        let ok = unsafe {
            ChangeServiceConfig2W(
                s.0,
                SERVICE_CONFIG_DESCRIPTION,
                (&d as *const SERVICE_DESCRIPTIONW).cast(),
            ) != 0
                && ChangeServiceConfig2W(
                    s.0,
                    SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                    (&delayed as *const SERVICE_DELAYED_AUTO_START_INFO).cast(),
                ) != 0
                && ChangeServiceConfig2W(
                    s.0,
                    SERVICE_CONFIG_FAILURE_ACTIONS,
                    (&failure as *const SERVICE_FAILURE_ACTIONSW).cast(),
                ) != 0
                && ChangeServiceConfig2W(
                    s.0,
                    SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
                    (&non_crash as *const SERVICE_FAILURE_ACTIONS_FLAG).cast(),
                ) != 0
                && ChangeServiceConfig2W(
                    s.0,
                    SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
                    (&p as *const SERVICE_REQUIRED_PRIVILEGES_INFOW).cast(),
                ) != 0
        };
        if ok {
            Ok(())
        } else {
            Err(super::last_error("ChangeServiceConfig2"))
        }
    }

    fn record(&self) -> Option<Record> {
        read_record()
    }

    fn write_record(&mut self, r: Record) -> Result<(), String> {
        let k = Key::create(RECORD_KEY)?;
        k.set_str("Version", &crate::version_text(r.version))?;
        k.set_dword("InstalledPawnIO", u32::from(r.installed_pawnio))?;
        k.set_dword("RestartPending", u32::from(r.restart_pending))
    }

    fn write_apps_entry(&mut self) -> Result<(), String> {
        let k = Key::create(APPS_KEY)?;
        let exe = self.exe.display().to_string();
        k.set_str("DisplayName", APPS_NAME)?;
        k.set_str(
            "DisplayVersion",
            &crate::version_text(crate::HELPER_VERSION),
        )?;
        k.set_str("Publisher", "Flare")?;
        k.set_str("DisplayIcon", &exe)?;
        k.set_str("InstallLocation", &self.dir.display().to_string())?;
        k.set_str("UninstallString", &format!("\"{exe}\" --uninstall"))?;
        k.set_dword("NoModify", 1)?;
        k.set_dword("NoRepair", 1)?;
        let kb = std::fs::metadata(&self.exe)
            .map(|m| m.len() / 1024)
            .unwrap_or(0); // sync-ok: elevated installer
        k.set_dword("EstimatedSize", kb as u32)
    }

    fn start_service(&mut self) -> Result<(), String> {
        let m = scm(SC_MANAGER_CONNECT)?;
        let s = service(&m, SERVICE_START)?.ok_or("the service is missing")?;
        // SAFETY: a live service handle with SERVICE_START; no arguments.
        if unsafe { StartServiceW(s.0, 0, std::ptr::null()) } == 0 {
            // SAFETY: the last error of the call above.
            let e = unsafe { GetLastError() };
            if e != ERROR_SERVICE_ALREADY_RUNNING {
                return Err(format!("could not start the service ({e})"));
            }
        }
        Ok(())
    }

    fn delete_service(&mut self) -> Result<(), String> {
        let m = scm(SC_MANAGER_CONNECT)?;
        let Some(s) = service(&m, SERVICE_STOP | SERVICE_QUERY_STATUS | 0x0001_0000)? else {
            return Ok(());
        };
        stop_and_wait(&s)?;
        // SAFETY: a live service handle opened with DELETE (0x10000).
        if unsafe { DeleteService(s.0) } == 0 {
            return Err(super::last_error("DeleteService"));
        }
        Ok(())
    }

    fn remove_apps_entry(&mut self) -> Result<(), String> {
        delete_key(APPS_KEY)
    }

    fn uninstall_pawnio(&mut self) -> Result<u32, String> {
        let exe = program_files()?.join(pins::PAWNIO_UNINSTALL);
        run_wait(&exe, pins::PAWNIO_UNINSTALL_ARGS)
    }

    fn remove_record(&mut self) -> Result<(), String> {
        delete_key(RECORD_KEY)?;
        // The parent goes only when nothing else of Flare's is under it (a key with subkeys is not deleted).
        let _ = delete_key(r"SOFTWARE\Flare");
        Ok(())
    }

    fn remove_files(&mut self) -> Result<(), String> {
        let _ = std::fs::remove_file(self.dir.join("PawnIO_setup.exe")); // sync-ok: elevated uninstaller
        if self.running_installed_copy() {
            // A running exe cannot be deleted, but it can be renamed: it goes at the next restart, with the folder,
            // and a new install before then is not touched by that.
            let old = self
                .dir
                .join(format!("{EXE_NAME}.{}.old", std::process::id()));
            std::fs::rename(&self.exe, &old).map_err(|e| e.to_string())?; // sync-ok: elevated uninstaller
            let (o, d) = (wide(old.as_os_str()), wide(self.dir.as_os_str()));
            // SAFETY: NUL-ended paths; a null target means delete at the next restart.
            unsafe {
                MoveFileExW(o.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
                MoveFileExW(d.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
            }
            return Ok(());
        }
        match std::fs::remove_file(&self.exe) {
            // sync-ok: elevated uninstaller
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        let _ = std::fs::remove_dir(&self.dir); // sync-ok: elevated uninstaller
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "flare-temp-helper-test-{tag}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Rule 1480 on real folders, read only: Program Files passes the check, a folder the user made fails it.
    #[test]
    fn program_files_is_admin_only_and_a_user_folder_is_not() {
        let pf = program_files().unwrap();
        assert_eq!(check_admin_only(&pf), Ok(()), "{}", pf.display());
        let mine = scratch("acl");
        let err = check_admin_only(&mine).unwrap_err();
        assert!(err.contains(&mine.display().to_string()), "{err}");
        let _ = std::fs::remove_dir_all(&mine);
    }

    /// A service that is already stopping refuses the stop with 1061: that is waited out, not a failure.
    #[test]
    fn a_service_that_is_already_stopping_is_waited_for() {
        assert_eq!(stop_refused(1061), StopRefused::Wait);
        assert_eq!(stop_refused(1062), StopRefused::NotRunning);
        assert_eq!(stop_refused(5), StopRefused::Failed);
    }

    /// The elevated read of `--pawnio` stays on a local drive and stops at the cap.
    #[test]
    fn the_pawnio_file_is_read_bounded_and_only_from_a_local_drive() {
        let d = scratch("read");
        let f = d.join("setup.exe");
        std::fs::write(&f, [7u8; 10]).unwrap();
        assert_eq!(read_local_bounded(&f, 10).unwrap().len(), 10);
        assert_eq!(
            read_local_bounded(&f, 9),
            Err(PawnIoFail::Hash),
            "over the cap"
        );
        for p in [
            r"\\attacker-host\share\PawnIO_setup.exe",
            r"\\.\pipe\flare-temp-helper-test",
            r"\\?\UNC\attacker-host\share\PawnIO_setup.exe",
            r"relative\PawnIO_setup.exe",
        ] {
            assert!(
                matches!(
                    read_local_bounded(Path::new(p), 10),
                    Err(PawnIoFail::Other(_))
                ),
                "{p}"
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The installer copy is hashed inside the folder it runs from; a file that is not the pinned one is refused there,
    /// the copy is deleted and nothing runs.
    #[test]
    fn a_wrong_installer_is_refused_after_the_copy_and_the_copy_goes() {
        let dir = scratch("copy");
        let mut sys = WinSys {
            exe: dir.join(EXE_NAME),
            dir: dir.clone(),
        };
        let given = dir.join("given.exe");
        std::fs::write(&given, b"MZ not PawnIO").unwrap();
        assert_eq!(sys.install_pawnio(&given), Err(PawnIoFail::Hash));
        assert!(!dir.join("PawnIO_setup.exe").exists(), "the copy is gone");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
