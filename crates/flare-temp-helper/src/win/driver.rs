//! The PawnIO driver client (the service's [`Smn`]): open the device, load the one pinned module, read SMN registers
//! under `Global\Access_PCI`, and close (which unloads the module). LHM's `PawnIo.cs` does the same in C#.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GENERIC_READ, GENERIC_WRITE, GetLastError,
    INVALID_HANDLE_VALUE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use super::sd::{Descriptor, PCI_MUTEX, PCI_MUTEX_SDDL};
use super::wide;
use crate::pawnio::{self, DEVICE_PATH, IOCTL_EXECUTE_FN, IOCTL_LOAD_BINARY, MODULE};
use crate::sampler::{Smn, SmnError};

/// How long the PCI bus mutex is waited for (LHM's 10 ms).
const MUTEX_WAIT_MS: u32 = 10;

#[derive(Default)]
pub struct PawnIo {
    /// The device, with the module loaded.
    dev: Option<OwnedHandle>,
    mutex: Option<OwnedHandle>,
}

impl PawnIo {
    pub fn new() -> Self {
        Self::default()
    }

    /// `Global\Access_PCI`, made with LHM's ACL or opened when another monitor made it first. None when neither
    /// works: the reads then go ahead without it, as LHM's do.
    fn mutex(&mut self) -> Option<&OwnedHandle> {
        if self.mutex.is_none() {
            let sd = Descriptor::from_sddl(PCI_MUTEX_SDDL).ok()?;
            let sa = sd.attributes();
            let name = wide(PCI_MUTEX);
            // SAFETY: `sa` points at `sd`, alive here; `name` is NUL-ended. An existing mutex is opened, not replaced.
            let h = unsafe { CreateMutexW(&sa, 0, name.as_ptr()) };
            if !h.is_null() {
                // SAFETY: a fresh handle this struct now owns.
                self.mutex = Some(unsafe { OwnedHandle::from_raw_handle(h) });
            }
        }
        self.mutex.as_ref()
    }

    /// Opens the device and loads the module. Refuses a module that does not match its pin.
    fn open(&mut self) -> Result<(), SmnError> {
        if self.dev.is_some() {
            return Ok(());
        }
        if !pawnio::module_ok() {
            return Err(SmnError::Refused);
        }
        let path = wide(DEVICE_PATH);
        // SAFETY: `path` is NUL-ended; no security attributes, no template.
        let h = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            // SAFETY: the last error of the call above.
            let e = unsafe { GetLastError() };
            return Err(match e {
                ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => SmnError::NoDriver,
                // Access denied (not SYSTEM or admin), a blocked driver, anything else.
                _ => SmnError::Refused,
            });
        }
        // SAFETY: a fresh device handle, owned from here.
        let dev = unsafe { OwnedHandle::from_raw_handle(h) };
        let mut got = 0u32;
        // SAFETY: the module's bytes are the input; there is no output buffer.
        let ok = unsafe {
            DeviceIoControl(
                dev.as_raw_handle(),
                IOCTL_LOAD_BINARY,
                MODULE.as_ptr().cast(),
                MODULE.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut got,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(SmnError::Refused);
        }
        self.dev = Some(dev);
        Ok(())
    }

    fn read_one(dev: &OwnedHandle, offset: u32) -> Option<u32> {
        let input = pawnio::read_smn_request(offset);
        let mut out = [0u8; 8];
        let mut got = 0u32;
        // SAFETY: `input` and `out` are live buffers of the sizes given.
        let ok = unsafe {
            DeviceIoControl(
                dev.as_raw_handle(),
                IOCTL_EXECUTE_FN,
                input.as_ptr().cast(),
                input.len() as u32,
                out.as_mut_ptr().cast(),
                out.len() as u32,
                &mut got,
                std::ptr::null_mut(),
            )
        };
        (ok != 0 && got as usize == out.len()).then(|| pawnio::smn_value(out))
    }
}

impl Smn for PawnIo {
    fn read_all(&mut self, offsets: &[u32]) -> Result<Vec<u32>, SmnError> {
        self.open()?;
        let held = match self.mutex() {
            Some(m) => {
                // SAFETY: a live mutex handle; a bounded wait.
                let w = unsafe { WaitForSingleObject(m.as_raw_handle(), MUTEX_WAIT_MS) };
                if w != WAIT_OBJECT_0 && w != WAIT_ABANDONED {
                    return Err(SmnError::Busy);
                }
                true
            }
            None => false,
        };
        let dev = self.dev.as_ref().ok_or(SmnError::NoDriver)?;
        let got: Option<Vec<u32>> = offsets.iter().map(|o| Self::read_one(dev, *o)).collect();
        if held && let Some(m) = &self.mutex {
            // SAFETY: this thread holds the mutex (the wait above returned it).
            unsafe { ReleaseMutex(m.as_raw_handle()) };
        }
        match got {
            Some(v) => Ok(v),
            None => {
                self.dev = None;
                Err(SmnError::Refused)
            }
        }
    }

    fn close(&mut self) {
        self.dev = None;
    }
}
