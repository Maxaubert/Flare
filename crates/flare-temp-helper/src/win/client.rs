//! Flare's side of the pipe (rule 1481): connect read-only, at identification level, check the server before trusting
//! anything, then read the one frame with a deadline.
//!
//! The server check: the pipe object's owner is SYSTEM (read from Flare's own handle), and the process serving it runs
//! in session 0 (where services run). A program of the user that made the pipe name first can set neither, so its
//! pipe is refused before a byte is read. (`flare-ctl`'s check, "the same user", is the opposite of what fits here.)

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED,
    GENERIC_READ, GetLastError, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
use windows_sys::Win32::Security::{OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, OPEN_EXISTING, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;

use super::sd::{owner_is_system, sid_text};
use super::wide;
use crate::frame::{Frame, LEN};

/// Why no frame was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    /// No pipe: the helper is not installed or not running.
    Absent,
    /// The pipe is not owned by SYSTEM, or not served from session 0: not the helper.
    NotSystem,
    /// The pipe stayed busy, or the frame did not come, within the deadline.
    Timeout,
    /// What came is not a frame.
    BadFrame,
    Io,
}

/// Reads the helper's frame from its fixed pipe, with the server check. What Flare calls.
pub fn read(timeout: Duration) -> Result<Frame, ReadError> {
    read_checked(crate::PIPE_NAME, timeout)
}

pub(crate) fn read_checked(name: &str, timeout: Duration) -> Result<Frame, ReadError> {
    read_from(name, timeout, true)
}

/// Without the server check: the tests' own pipes only (they are not SYSTEM's).
#[cfg(test)]
pub(crate) fn read_unchecked(name: &str, timeout: Duration) -> Result<Frame, ReadError> {
    read_from(name, timeout, false)
}

fn open(name: &[u16], deadline: Instant) -> Result<OwnedHandle, ReadError> {
    loop {
        // SAFETY: `name` is NUL-ended; read access only; SQOS at identification level, so the server can learn who
        // connects but never act as them.
        let h = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                std::ptr::null_mut(),
            )
        };
        if h != INVALID_HANDLE_VALUE {
            // SAFETY: a fresh handle, owned from here.
            return Ok(unsafe { OwnedHandle::from_raw_handle(h) });
        }
        // SAFETY: the last error of the call above.
        match unsafe { GetLastError() } {
            ERROR_FILE_NOT_FOUND => return Err(ReadError::Absent),
            ERROR_PIPE_BUSY if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5)); // sync-ok: a bounded wait for a busy pipe
            }
            ERROR_PIPE_BUSY => return Err(ReadError::Timeout),
            _ => return Err(ReadError::Io),
        }
    }
}

/// The pipe's owner, read from this handle.
fn owner(h: &OwnedHandle) -> Option<String> {
    let mut sid: PSID = std::ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: a live handle opened with read access (READ_CONTROL); `sid` points into `sd`, freed below.
    let e = unsafe {
        GetSecurityInfo(
            h.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut sid,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if e != 0 {
        return None;
    }
    // SAFETY: `sid` points into `sd`, alive until the free just after.
    let text = unsafe { sid_text(sid) };
    // SAFETY: `sd` came from GetSecurityInfo and is freed once.
    unsafe { LocalFree(sd as HLOCAL) };
    text
}

/// Whether the process serving the pipe runs in session 0.
fn served_from_session_0(h: &OwnedHandle) -> bool {
    let mut pid = 0u32;
    let mut session = u32::MAX;
    // SAFETY: a live pipe handle; `pid` and `session` outlive the calls.
    unsafe {
        GetNamedPipeServerProcessId(h.as_raw_handle(), &mut pid) != 0
            && ProcessIdToSessionId(pid, &mut session) != 0
            && session == 0
    }
}

fn read_from(name: &str, timeout: Duration, check: bool) -> Result<Frame, ReadError> {
    let deadline = Instant::now() + timeout;
    let h = open(&wide(name), deadline)?;
    if check && !(owner(&h).as_deref().is_some_and(owner_is_system) && served_from_session_0(&h)) {
        return Err(ReadError::NotSystem);
    }
    let mut buf = [0u8; LEN + 1];
    let mut have = 0usize;
    loop {
        let mut avail = 0u32;
        // SAFETY: a live pipe handle; only the "bytes available" out-pointer is used.
        let peeked = unsafe {
            PeekNamedPipe(
                h.as_raw_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut avail,
                std::ptr::null_mut(),
            )
        };
        let closed = if peeked == 0 {
            // SAFETY: the last error of the call above.
            let e = unsafe { GetLastError() };
            if e != ERROR_BROKEN_PIPE && e != ERROR_PIPE_NOT_CONNECTED {
                return Err(ReadError::Io);
            }
            true
        } else {
            false
        };
        if avail > 0 || closed {
            // The server closed (what it wrote is still readable, and a read fails at once when nothing is left), or
            // data is waiting: either way this read does not block.
            let mut n = 0u32;
            let room = (buf.len() - have) as u32;
            // SAFETY: `buf[have..]` has `room` bytes; a synchronous read that returns at once here.
            let ok = unsafe {
                ReadFile(
                    h.as_raw_handle(),
                    buf[have..].as_mut_ptr(),
                    room,
                    &mut n,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || n == 0 {
                break;
            }
            have += n as usize;
            if have > LEN {
                return Err(ReadError::BadFrame);
            }
            if have == LEN && !closed {
                break;
            }
            continue;
        }
        if Instant::now() >= deadline {
            return Err(ReadError::Timeout);
        }
        std::thread::sleep(Duration::from_millis(2)); // sync-ok: a bounded wait for the frame
    }
    Frame::decode(&buf[..have]).ok_or(ReadError::BadFrame)
}
