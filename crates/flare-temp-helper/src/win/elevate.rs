//! Admin rights: whether this process has them, and running the helper with the `runas` verb so Windows shows its own
//! UAC prompt and the person decides (as `flare-emu-host/src/hyperv.rs` does for dism). Flare uses [`run_elevated`]
//! for Install and Remove; the helper uses it on itself when Windows' Apps list starts `--uninstall` unelevated.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;

use windows_sys::Win32::Foundation::{GetLastError, WAIT_OBJECT_0};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use super::wide;

/// The person said no at the UAC prompt (`ERROR_CANCELLED`).
pub const DECLINED: u32 = 1223;

/// Whether this process runs elevated.
pub fn is_elevated() -> bool {
    let mut tok = std::ptr::null_mut();
    // SAFETY: this process's own token, opened for query.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) } == 0 {
        return false;
    }
    // SAFETY: a fresh token handle, owned from here.
    let tok = unsafe { OwnedHandle::from_raw_handle(tok) };
    let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut len = 0u32;
    // SAFETY: `e` is a TOKEN_ELEVATION of the size given.
    let ok = unsafe {
        GetTokenInformation(
            tok.as_raw_handle(),
            TokenElevation,
            (&mut e as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    ok != 0 && e.TokenIsElevated != 0
}

/// How an elevated run went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Elevated {
    /// It ran; its exit code.
    Exit(u32),
    /// The person said no at the UAC prompt.
    Declined,
    /// It could not start.
    Failed(String),
}

/// BLOCKING until it ends (the person may wait at the UAC prompt): runs `exe` with `args` through the `runas` verb,
/// its window hidden.
pub fn run_elevated(exe: &Path, args: &str) -> Elevated {
    let file = wide(exe.as_os_str());
    let params = wide(args);
    let verb = wide("runas");
    // SAFETY: an all-zero SHELLEXECUTEINFOW is a valid empty one (null pointers and handles, zero flags).
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    info.nShow = SW_HIDE;
    // SAFETY: `info` is filled as above and its strings outlive the call.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        // SAFETY: this thread's last error, right after the failed call.
        let e = unsafe { GetLastError() };
        return if e == DECLINED {
            Elevated::Declined
        } else {
            Elevated::Failed(format!("the helper could not start (error {e})"))
        };
    }
    if info.hProcess.is_null() {
        return Elevated::Failed("the helper started without a process to wait for".into());
    }
    // SAFETY: the live process handle SEE_MASK_NOCLOSEPROCESS gave, owned (and closed) from here.
    let p = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let mut code = 0u32;
    // SAFETY: a live process handle; `code` outlives the call.
    let got = unsafe {
        WaitForSingleObject(p.as_raw_handle(), INFINITE) == WAIT_OBJECT_0
            && GetExitCodeProcess(p.as_raw_handle(), &mut code) != 0
    };
    if got {
        Elevated::Exit(code)
    } else {
        Elevated::Failed("the helper's result could not be read".into())
    }
}

/// A path as one argument for the helper's command line. Paths with a quote are refused (Windows paths have none).
pub fn quoted(p: &Path) -> Option<String> {
    let s = p.to_str()?;
    (!s.contains('"')).then(|| format!("\"{s}\""))
}
