//! The service's pipe (rule 1481): outbound only, local clients only, created first-instance (a squatter that made
//! the name first makes the start fail instead of receiving clients). A client connects, gets one 32-byte frame, and
//! the instance closes. Nothing is ever read from a client: the pipe has no inbound direction at all. A squatter that
//! holds the name makes the service stop with an error; Windows then starts it again every 5 s (its failure actions
//! count a stop with an error code), so the name comes back once the squatter lets it go.
//!
//! One thread serves: the connect waits on an event in 1 s steps, so the stop flag and the idle close are seen. The
//! next instance is made before the current one closes, so the name never goes free for a squatter.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use windows_sys::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_OUTBOUND, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};

use super::sd::Descriptor;
use super::wide;
use crate::frame::{Frame, LEN};
use crate::sampler::{Sampler, Smn};

/// How long one wait for a client lasts before the stop flag and the idle close are looked at.
const TICK_MS: u32 = 1000;
/// A write that has not finished in this time (it should finish at once: 32 bytes into an empty buffer) is cancelled.
const WRITE_MS: u32 = 1000;

/// One pipe instance.
fn create(name: &[u16], sd: &Descriptor, first: bool) -> io::Result<OwnedHandle> {
    let sa = sd.attributes();
    let mode = PIPE_ACCESS_OUTBOUND
        | FILE_FLAG_OVERLAPPED
        | if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
    // SAFETY: `name` is NUL-ended and `sa` points at a live descriptor; both outlive the call.
    let h = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            4,
            64,
            0,
            0,
            &sa,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh pipe handle, owned from here.
    Ok(unsafe { OwnedHandle::from_raw_handle(h as RawHandle) })
}

/// A manual-reset event, owned.
fn event() -> io::Result<OwnedHandle> {
    // SAFETY: an unnamed manual-reset event, not signalled.
    let h = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if h.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh handle, owned from here.
    Ok(unsafe { OwnedHandle::from_raw_handle(h) })
}

/// How a wait for one client ended.
enum Wait {
    Client,
    /// The instance failed (a client came and went): make another.
    Again,
    Stop,
}

/// Waits for a client on `pipe`, calling `tick` each second.
fn wait_client(
    pipe: &OwnedHandle,
    ev: &OwnedHandle,
    stop: &AtomicBool,
    tick: &mut dyn FnMut(),
) -> Wait {
    // SAFETY: an all-zero OVERLAPPED is valid; only hEvent is set.
    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.hEvent = ev.as_raw_handle();
    // SAFETY: a live event handle.
    unsafe { ResetEvent(ev.as_raw_handle()) };
    // SAFETY: `pipe` is an overlapped pipe instance; `ov` lives until the operation is finished or cancelled below.
    let ok = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), &mut ov) };
    if ok != 0 {
        return Wait::Client;
    }
    // SAFETY: the last error of the call above.
    match unsafe { GetLastError() } {
        ERROR_PIPE_CONNECTED => return Wait::Client,
        ERROR_IO_PENDING => {}
        _ => return Wait::Again,
    }
    loop {
        // SAFETY: a live event handle; a bounded wait.
        let w = unsafe { WaitForSingleObject(ev.as_raw_handle(), TICK_MS) };
        if w == WAIT_OBJECT_0 {
            let mut n = 0u32;
            // SAFETY: the connect on `pipe` with `ov` has completed (its event is set).
            let done = unsafe { GetOverlappedResult(pipe.as_raw_handle(), &ov, &mut n, 0) };
            return if done != 0 { Wait::Client } else { Wait::Again };
        }
        if stop.load(Ordering::SeqCst) {
            let mut n = 0u32;
            // SAFETY: cancels this connect, then waits for it to finish so `ov` is no longer in use when it drops.
            unsafe {
                CancelIoEx(pipe.as_raw_handle(), &ov);
                GetOverlappedResult(pipe.as_raw_handle(), &ov, &mut n, 1);
            }
            return Wait::Stop;
        }
        tick();
    }
}

/// Writes the frame (it fits the buffer, so it finishes at once); cancels it if it does not within a second.
fn send(pipe: &OwnedHandle, ev: &OwnedHandle, bytes: &[u8; LEN]) {
    // SAFETY: an all-zero OVERLAPPED is valid; only hEvent is set.
    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.hEvent = ev.as_raw_handle();
    // SAFETY: a live event handle.
    unsafe { ResetEvent(ev.as_raw_handle()) };
    let mut n = 0u32;
    // SAFETY: `bytes` and `ov` outlive the write: it is finished or cancelled and waited for below.
    let ok = unsafe {
        WriteFile(
            pipe.as_raw_handle(),
            bytes.as_ptr(),
            LEN as u32,
            std::ptr::null_mut(),
            &mut ov,
        )
    };
    // SAFETY: the last error of the call above.
    if ok == 0 && unsafe { GetLastError() } == ERROR_IO_PENDING {
        // SAFETY: a live event; a bounded wait; on a timeout the write is cancelled and waited for.
        unsafe {
            if WaitForSingleObject(ev.as_raw_handle(), WRITE_MS) != WAIT_OBJECT_0 {
                CancelIoEx(pipe.as_raw_handle(), &ov);
            }
            GetOverlappedResult(pipe.as_raw_handle(), &ov, &mut n, 1);
        }
    }
}

/// Serves `name` with the descriptor from `sddl` until `stop` is set. `after` sees each frame served. The shipped
/// service passes `PIPE_NAME` and `SERVICE_PIPE_SDDL`; only the tests pass others.
pub fn serve<S: Smn>(
    name: &str,
    sddl: &str,
    sampler: &mut Sampler<S>,
    stop: &AtomicBool,
    after: &mut dyn FnMut(&Frame),
) -> io::Result<()> {
    let sd = Descriptor::from_sddl(sddl)?;
    let name = wide(name);
    let ev = event()?;
    let mut pipe = create(&name, &sd, true)?;
    while !stop.load(Ordering::SeqCst) {
        let got = wait_client(&pipe, &ev, stop, &mut || sampler.idle(Instant::now()));
        if matches!(got, Wait::Stop) {
            break;
        }
        // The next instance first, so the name is never free. On failure (out of resources) the loop ends, the service
        // stops with the error code, and Windows starts it again: its failure actions are set to count a stop with
        // an error code too, not only a crash (`win::install`, `SERVICE_CONFIG_FAILURE_ACTIONS_FLAG`).
        let next = create(&name, &sd, false)?;
        if matches!(got, Wait::Client) {
            let frame = sampler.frame(Instant::now());
            send(&pipe, &ev, &frame.encode());
            after(&frame);
        }
        // Closing (not disconnecting) keeps the written frame for the client to read.
        pipe = next;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    use super::*;
    use crate::frame::Status;
    use crate::sampler::tests::{FakeSmn, raws, zen5};
    use crate::win::client;

    /// The current user's SID, for a test pipe this process may create (it is not SYSTEM, so it cannot own one as
    /// SYSTEM).
    pub fn me() -> String {
        use windows_sys::Win32::Security::{
            GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let mut tok = std::ptr::null_mut();
        // SAFETY: this process's own token, for query.
        assert!(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) } != 0);
        // SAFETY: a fresh token handle, owned from here.
        let tok = unsafe { OwnedHandle::from_raw_handle(tok) };
        let mut buf = vec![0u8; 256];
        let mut len = 0u32;
        // SAFETY: `buf` is large enough for a TOKEN_USER and its SID.
        let ok = unsafe {
            GetTokenInformation(
                tok.as_raw_handle(),
                TokenUser,
                buf.as_mut_ptr().cast(),
                256,
                &mut len,
            )
        };
        assert!(ok != 0);
        // SAFETY: the buffer holds a TOKEN_USER whose SID points inside it.
        unsafe { crate::win::sd::sid_text((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid) }
            .unwrap()
    }

    pub fn test_name(tag: &str) -> String {
        format!(
            r"\\.\pipe\flare-temp-helper-test-{tag}-{}",
            std::process::id()
        )
    }

    /// A server on its own thread with a fake driver; it stops when the returned flag is set.
    pub fn start(
        tag: &str,
        smn: FakeSmn,
    ) -> (
        String,
        Arc<AtomicBool>,
        std::thread::JoinHandle<Sampler<FakeSmn>>,
    ) {
        let name = test_name(tag);
        let stop = Arc::new(AtomicBool::new(false));
        let sddl = format!("D:P(A;;GA;;;{})", me());
        let (n, s) = (name.clone(), stop.clone());
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let t = std::thread::spawn(move || {
            let mut sampler = Sampler::new(smn, Some(zen5()));
            ready_tx.send(()).unwrap();
            serve(&n, &sddl, &mut sampler, &s, &mut |_: &Frame| {}).unwrap();
            sampler
        });
        ready_rx.recv().unwrap();
        // The thread made the instance right after signalling; wait until a client can see it.
        let deadline = Instant::now() + Duration::from_secs(5);
        while client::read_unchecked(&name, Duration::from_millis(50)).is_err()
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        (name, stop, t)
    }

    fn stop(s: Arc<AtomicBool>, t: std::thread::JoinHandle<Sampler<FakeSmn>>) -> Sampler<FakeSmn> {
        s.store(true, Ordering::SeqCst);
        t.join().unwrap()
    }

    #[test]
    fn a_client_gets_the_frame_and_quick_clients_share_one_read() {
        let (name, s, t) = start(
            "frame",
            FakeSmn {
                answer: Some(Ok(raws())),
                ..FakeSmn::default()
            },
        );
        for _ in 0..10 {
            let f = client::read_unchecked(&name, Duration::from_secs(2)).unwrap();
            assert_eq!(f.status, Status::Ok);
            assert_eq!(f.tdie, Some(420));
            assert_eq!(f.ccds, vec![360, 368]);
        }
        let sampler = stop(s, t);
        // The start's own probe plus ten clients, within a second or two: at most a few reads, never eleven.
        assert!(
            sampler.smn().asked.len() <= 3,
            "{} reads",
            sampler.smn().asked.len()
        );
        for asked in &sampler.smn().asked {
            assert_eq!(asked, &zen5().offsets(), "only the plan's offsets");
        }
    }

    /// Rule 1481: the pipe has no inbound direction. A client that opens it for writing is refused or its bytes go
    /// nowhere, and the next client still gets the same frame.
    #[test]
    fn bytes_a_client_writes_are_never_read() {
        use std::io::{Read, Write};
        let (name, s, t) = start(
            "write",
            FakeSmn {
                answer: Some(Ok(raws())),
                ..FakeSmn::default()
            },
        );
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&name)
        {
            Ok(mut f) => {
                assert!(
                    f.write_all(&[0xFF; 64]).is_err(),
                    "an outbound pipe takes no write"
                );
                let mut b = Vec::new();
                let _ = f.read_to_end(&mut b);
                assert_eq!(b.len(), 32);
            }
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{e}"),
        }
        let f = client::read_unchecked(&name, Duration::from_secs(2)).unwrap();
        assert_eq!(f.tdie, Some(420));
        stop(s, t);
    }

    #[test]
    fn a_driver_error_is_the_frames_status() {
        let (name, s, t) = start(
            "err",
            FakeSmn {
                answer: Some(Err(crate::sampler::SmnError::Refused)),
                ..FakeSmn::default()
            },
        );
        let f = client::read_unchecked(&name, Duration::from_secs(2)).unwrap();
        assert_eq!(f.status, Status::DriverRefused);
        assert_eq!(f.celsius(), None);
        stop(s, t);
    }

    /// A second server on the same name cannot start (first instance), so a squatter cannot take the service's clients
    /// and the service cannot start behind a squatter.
    #[test]
    fn a_second_server_of_the_same_name_fails() {
        let (name, s, t) = start(
            "twice",
            FakeSmn {
                answer: Some(Ok(raws())),
                ..FakeSmn::default()
            },
        );
        let sd = Descriptor::from_sddl(&format!("D:P(A;;GA;;;{})", me())).unwrap();
        assert!(create(&wide(&name), &sd, true).is_err());
        stop(s, t);
    }

    /// Rule 1481: Flare's client refuses a pipe this test process serves: its owner is this user, not SYSTEM.
    #[test]
    fn the_checked_client_refuses_a_pipe_not_owned_by_system() {
        if me() == crate::win::sd::SYSTEM_SID {
            return; // a runner that runs tests as SYSTEM cannot make a non-SYSTEM pipe this way
        }
        let (name, s, t) = start(
            "owner",
            FakeSmn {
                answer: Some(Ok(raws())),
                ..FakeSmn::default()
            },
        );
        assert_eq!(
            client::read_checked(&name, Duration::from_secs(2)),
            Err(client::ReadError::NotSystem)
        );
        stop(s, t);
    }
}
