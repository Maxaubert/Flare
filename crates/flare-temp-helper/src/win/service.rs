//! `--service`: what Windows runs as LocalSystem. It tells the Service Control Manager it runs, serves the fixed pipe
//! with the fixed descriptor (rule 1481) and the real driver, and stops on Stop or shutdown. It reads no file and no
//! user-writable registry value and never uses the network; the only thing it writes is its own record's
//! `RestartPending` (HKLM, admin-only), cleared once the driver answers after a PawnIO restart.

use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use windows_sys::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD, RegCloseKey,
    RegOpenKeyExW, RegSetValueExW,
};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP,
    SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING,
    SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STOP_PENDING,
    SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus,
    StartServiceCtrlDispatcherW,
};

use super::driver::PawnIo;
use super::pipe;
use super::sd::SERVICE_PIPE_SDDL;
use super::wide;
use crate::frame::{Frame, Status};
use crate::sampler::Sampler;
use crate::{PIPE_NAME, RECORD_KEY, SERVICE_NAME, cpu};

static STOP: AtomicBool = AtomicBool::new(false);
static STATUS: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

fn set_state(state: SERVICE_STATUS_CURRENT_STATE, exit: u32) {
    let h = STATUS.load(Ordering::SeqCst) as SERVICE_STATUS_HANDLE;
    if h.is_null() {
        return;
    }
    let s = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: exit,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: if state == SERVICE_STOP_PENDING {
            3000
        } else {
            0
        },
    };
    // SAFETY: the status handle Windows gave this service; `s` is a filled SERVICE_STATUS.
    unsafe { SetServiceStatus(h, &s) };
}

unsafe extern "system" fn handler(
    control: u32,
    _event: u32,
    _data: *mut core::ffi::c_void,
    _ctx: *mut core::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            STOP.store(true, Ordering::SeqCst);
            set_state(SERVICE_STOP_PENDING, NO_ERROR);
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

/// Clears `RestartPending` once, after the driver answered.
fn clear_restart_pending() {
    let key = wide(RECORD_KEY);
    let mut hk: HKEY = std::ptr::null_mut();
    // SAFETY: HKLM, a NUL-ended subkey; `hk` receives the key, closed below.
    if unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            0,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            &mut hk,
        )
    } != 0
    {
        return;
    }
    let name = wide("RestartPending");
    let zero = 0u32.to_le_bytes();
    // SAFETY: an open key; a DWORD value of 4 bytes.
    unsafe {
        RegSetValueExW(hk, name.as_ptr(), 0, REG_DWORD, zero.as_ptr(), 4);
        RegCloseKey(hk);
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut windows_sys::core::PWSTR) {
    let name = wide(SERVICE_NAME);
    // SAFETY: `name` is NUL-ended; `handler` lives for the whole process.
    let h =
        unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(handler), std::ptr::null()) };
    if h.is_null() {
        return;
    }
    STATUS.store(h, Ordering::SeqCst);
    set_state(SERVICE_RUNNING, NO_ERROR);
    let mut sampler = Sampler::new(PawnIo::new(), cpu::this_plan());
    let mut cleared = false;
    let mut after = |f: &Frame| {
        if f.status == Status::Ok && !cleared {
            cleared = true;
            clear_restart_pending();
        }
    };
    let code = match pipe::serve(
        PIPE_NAME,
        SERVICE_PIPE_SDDL,
        &mut sampler,
        &STOP,
        &mut after,
    ) {
        Ok(()) => NO_ERROR,
        Err(e) => e.raw_os_error().map_or(1, |c| c as u32),
    };
    set_state(SERVICE_STOPPED, code);
}

/// Hands this process to the Service Control Manager; returns when the service has stopped. Run by hand (not by
/// Windows), the dispatcher fails at once: exit 1.
pub fn run() -> u32 {
    let mut name = wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: std::ptr::null_mut(),
            lpServiceProc: None,
        },
    ];
    // SAFETY: a table ended by a null entry; `name` outlives the call (it returns when the service stops).
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        1
    } else {
        0
    }
}
