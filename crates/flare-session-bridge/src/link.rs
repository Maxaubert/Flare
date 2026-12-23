//! The local pipe between the MCP server and the helper, and the helper's link to Flare.
//!
//! The pipe is `flare_ctl::pipe::LocalListener`: owner-only, remote clients rejected, made first by the helper. The
//! MCP server checks that the process serving it runs as the same user. One request per connection: a line
//! `{"tool", "args"}` in, a line `{"ok"}` or `{"error"}` out. The plugin's token never crosses it.
//!
//! On macOS (rules 1951 and 1952) the pipe is a Unix socket in this user's private socket folder
//! (`flare_ctl::pipe::LocalListener`, the same API): the helper reads the client's uid and pid from the kernel, and the
//! process facts come from [`crate::macos`]. On any other system every call says the bridge is unavailable.

use std::collections::HashMap;

use serde_json::Value;

use crate::mcp::Backend;

/// What the helper knows of the processes when it judges a client.
pub struct ProcFacts<'a> {
    /// Every process: pid to parent pid, from one snapshot.
    pub parents: &'a HashMap<u32, u32>,
    /// When a process started (any unit that grows with time), or None when this user may not read it (a system
    /// process: never one a tab started, since a tab's programs run as this user).
    pub born: &'a dyn Fn(u32) -> Option<u64>,
    /// Whether a process is the shell: Windows' own (`<Windows folder>\explorer.exe`), or on macOS an installed terminal or a
    /// process of another user ([`crate::macos::is_shell`]).
    pub is_shell: &'a dyn Fn(u32) -> bool,
}

/// The refusal of a client under Flare.
pub const UNDER_FLARE: &str =
    "a program running inside Flare may not use the bridge; run the tunnel outside Flare";

/// Why `client` may not use the bridge that `flare` started, or None. Fails closed: the client must still run and its
/// start must be readable. Its parents are walked up, a parent younger than its child counting as gone (its pid was
/// reused). The walk refuses when it reaches Flare. When it ends at a process whose starter has ended (an orphan),
/// that process must be older than Flare or be Windows' shell; an orphan made after Flare, which is how a program in
/// a tab would hide its parent (`start`, a parent that exits), is refused. A walk that reaches a process this user
/// cannot read (a system service, such as the task scheduler) is served.
///
/// This is defence in depth, not a boundary: a program in a tab can still ask Windows to start a program for it (a
/// scheduled task, WMI, the shell), and that program is not under Flare.
pub fn client_refusal(f: &ProcFacts<'_>, client: u32, flare: u32) -> Option<String> {
    let Some(flare_born) = (f.born)(flare) else {
        return Some("the bridge could not tell when Flare started".into());
    };
    if !f.parents.contains_key(&client) {
        return Some("the program that called the bridge has already ended".into());
    }
    let Some(mut at_born) = (f.born)(client) else {
        return Some("the bridge could not tell when the calling program started".into());
    };
    let mut at = client;
    for _ in 0..64 {
        if at == flare {
            return Some(UNDER_FLARE.into());
        }
        let p = f.parents.get(&at).copied().unwrap_or(0);
        if p != 0 && p != at && f.parents.contains_key(&p) {
            match (f.born)(p) {
                None => return None,
                Some(pb) if pb <= at_born => {
                    at = p;
                    at_born = pb;
                    continue;
                }
                // The parent's pid now names a younger process: `at`'s starter has ended.
                Some(_) => {}
            }
        }
        if at_born < flare_born || (f.is_shell)(at) {
            return None;
        }
        return Some(if cfg!(target_os = "macos") {
            "a program whose starter has ended and that started after Flare may not use the bridge: start the \
             tunnel from a terminal window"
                .into()
        } else {
            "a program whose starter has ended and that started after Flare may not use the bridge: start the \
             tunnel from a terminal, the Start menu or a scheduled task"
                .into()
        });
    }
    Some("the calling program's chain of parents is too long".into())
}

/// How long the MCP server waits for the helper's answer (Flare's own calls take at most 20 s).
pub const ANSWER_WAIT_MS: u64 = 25_000;
/// The longest request or answer line.
pub const LINE_MAX: usize = 256 * 1024;

/// The MCP server's backend: each call goes to the helper over the pipe.
pub struct PipeBackend;

#[cfg(any(windows, target_os = "macos"))]
mod imp {
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    use flare_ctl::framing::{LineReader, write_line};
    use flare_ctl::pipe::{LocalListener, PipeEnd, local_pipe_name, open_local};
    use flare_ctl::{Client, ClientError, HelloParams};
    use serde_json::{Value, json};

    use super::{ANSWER_WAIT_MS, LINE_MAX};

    use facts::flare_pid;
    pub use facts::{live_parents, live_refusal};

    fn name() -> Result<String, String> {
        local_pipe_name(crate::PIPE_TAG)
            .ok_or_else(|| "could not tell who this user is".to_string())
    }

    fn read_one(end: &PipeEnd, wait_ms: u64) -> Result<Value, String> {
        let stop = AtomicBool::new(false);
        let mut reader = LineReader::new(LINE_MAX);
        let line = reader
            .read_line(
                end,
                Some(Instant::now() + Duration::from_millis(wait_ms)),
                &stop,
            )
            .map_err(|_| "no answer from the bridge helper in time".to_string())?;
        serde_json::from_slice(&line)
            .map_err(|_| "the bridge helper's answer is not JSON".to_string())
    }

    /// The MCP server's call: one connection, one request.
    pub fn ask(tool: &str, args: &Value) -> Result<Value, String> {
        ask_on(&name()?, tool, args)
    }

    /// [sk] on the pipe `name`.
    pub fn ask_on(name: &str, tool: &str, args: &Value) -> Result<Value, String> {
        let end = match open_local(name, Duration::from_secs(2)) {
            Ok(e) => e,
            Err(ClientError::Io(e)) if helper_absent(&e) => {
                return Err(crate::OFF.into());
            }
            Err(e) => return Err(format!("could not reach the bridge helper: {e}")),
        };
        let line = format!("{}\n", json!({"tool": tool, "args": args}));
        write_line(&end, line.as_bytes(), LINE_MAX)
            .map_err(|e| format!("could not reach the bridge helper: {e}"))?;
        let v = read_one(&end, ANSWER_WAIT_MS)?;
        match (v.get("ok"), v.get("error").and_then(Value::as_str)) {
            (Some(ok), _) => Ok(ok.clone()),
            (None, Some(e)) => Err(e.to_string()),
            _ => Err("the bridge helper gave no answer".into()),
        }
    }

    /// The helper's link to Flare: the plugin's token from `FLARE_PLUGIN_TOKEN`, the pipe from `FLARE_CTL_PIPE`, made
    /// again after a failure.
    pub struct FlareLink {
        token: String,
        client: Option<Client<PipeEnd>>,
    }

    impl FlareLink {
        pub fn from_env() -> Result<FlareLink, String> {
            let token = std::env::var("FLARE_PLUGIN_TOKEN")
                .ok()
                .filter(|t| !t.is_empty())
                .ok_or("FLARE_PLUGIN_TOKEN is not set: Flare starts this helper while the plugin is on")?;
            Ok(FlareLink {
                token,
                client: None,
            })
        }

        fn connected(&mut self) -> Result<&mut Client<PipeEnd>, String> {
            if self.client.is_none() {
                let mut c = flare_ctl::connect_default(Duration::from_secs(5))
                    .map_err(|e| format!("Flare: {e}"))?;
                c.hello(
                    &HelloParams {
                        client: "flare-session-bridge".into(),
                        version: env!("CARGO_PKG_VERSION").into(),
                        token: Some(self.token.clone()),
                        tab_token: None,
                        no_events: true,
                    },
                    Duration::from_secs(5),
                )
                .map_err(|e| format!("Flare: {e}"))?;
                self.client = Some(c);
            }
            self.client
                .as_mut()
                .ok_or_else(|| "Flare: no link".to_string())
        }
    }

    impl crate::relay::Flare for FlareLink {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            let r = self
                .connected()?
                .call_named(method, params, Duration::from_secs(20));
            match r {
                Ok(v) => Ok(v),
                Err(ClientError::Remote(e)) => {
                    Err(format!("Flare refused it ({}): {}", e.code, e.message))
                }
                Err(e) => {
                    self.client = None;
                    Err(format!("Flare: {e}"))
                }
            }
        }
    }

    /// Whether a failed connect means no helper serves the pipe (the plugin is off). Windows: no pipe of that name.
    #[cfg(windows)]
    fn helper_absent(e: &std::io::Error) -> bool {
        matches!(e.kind(), std::io::ErrorKind::NotFound) || e.raw_os_error() == Some(2)
    }

    /// macOS: no socket, or the dead socket of a helper that was killed (its lock is free, so the connect is refused at
    /// once; the next helper removes it).
    #[cfg(target_os = "macos")]
    fn helper_absent(e: &std::io::Error) -> bool {
        matches!(
            e.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
        )
    }

    /// Windows' process facts: the ToolHelp snapshot, `GetProcessTimes`, the shell's image path.
    #[cfg(windows)]
    mod facts {
        use std::collections::HashMap;

        use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        };
        use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;
        use windows_sys::Win32::System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        };

        /// Every process as pid to parent pid, or None when Windows gives no list.
        fn parents() -> Option<HashMap<u32, u32>> {
            // SAFETY: plain values in; an invalid handle is checked.
            let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
            if snap == INVALID_HANDLE_VALUE || snap.is_null() {
                return None;
            }
            let mut map = HashMap::new();
            // SAFETY: PROCESSENTRY32W is plain data; zero is a valid state before dwSize is set.
            let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            // SAFETY: `snap` is a live snapshot handle and `e` has its size set.
            let mut ok = unsafe { Process32FirstW(snap, &mut e) } != 0;
            while ok {
                map.insert(e.th32ProcessID, e.th32ParentProcessID);
                // SAFETY: as above.
                ok = unsafe { Process32NextW(snap, &mut e) } != 0;
            }
            // SAFETY: `snap` is closed once.
            unsafe { CloseHandle(snap) };
            (!map.is_empty()).then_some(map)
        }

        /// An open process handle for reading only, closed when dropped.
        struct Proc(HANDLE);

        impl Proc {
            fn open(pid: u32) -> Option<Proc> {
                // SAFETY: plain values in; a null handle is checked.
                let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
                (!h.is_null()).then_some(Proc(h))
            }
        }

        impl Drop for Proc {
            fn drop(&mut self) {
                // SAFETY: the handle is open and closed once.
                unsafe { CloseHandle(self.0) };
            }
        }

        /// When `pid` started (FILETIME, 100 ns since 1601), or None when this user may not read it.
        fn born(pid: u32) -> Option<u64> {
            let p = Proc::open(pid)?;
            let zero = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let (mut made, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
            // SAFETY: a live handle and four out values.
            let ok = unsafe { GetProcessTimes(p.0, &mut made, &mut ended, &mut kernel, &mut user) };
            (ok != 0)
                .then(|| (u64::from(made.dwHighDateTime) << 32) | u64::from(made.dwLowDateTime))
        }

        /// Whether `pid` runs `<Windows folder>\explorer.exe`, Windows' own shell.
        fn is_shell(pid: u32) -> bool {
            let Some(p) = Proc::open(pid) else {
                return false;
            };
            let mut path = [0u16; 1024];
            let mut len = path.len() as u32;
            // SAFETY: a live handle, a buffer and its length in characters.
            if unsafe { QueryFullProcessImageNameW(p.0, 0, path.as_mut_ptr(), &mut len) } == 0 {
                return false;
            }
            let mut win = [0u16; 512];
            // SAFETY: a buffer and its length in characters.
            let n = unsafe { GetWindowsDirectoryW(win.as_mut_ptr(), win.len() as u32) } as usize;
            if n == 0 || n >= win.len() {
                return false;
            }
            let image = String::from_utf16_lossy(&path[..len as usize]).to_lowercase();
            let shell =
                format!("{}\\explorer.exe", String::from_utf16_lossy(&win[..n])).to_lowercase();
            image == shell
        }

        /// Every process as pid to parent pid (for the tests that start real processes).
        pub fn live_parents() -> Option<HashMap<u32, u32>> {
            parents()
        }

        /// Flare: the process that started this helper.
        pub(super) fn flare_pid() -> Option<u32> {
            parents()?.get(&std::process::id()).copied()
        }

        /// [`crate::link::client_refusal`] on the live process list.
        pub fn live_refusal(client: u32, flare: u32) -> Option<String> {
            let Some(map) = parents() else {
                return Some("the bridge could not read the process list".into());
            };
            crate::link::client_refusal(
                &crate::link::ProcFacts {
                    parents: &map,
                    born: &born,
                    is_shell: &is_shell,
                },
                client,
                flare,
            )
        }
    }

    /// macOS' process facts ([`crate::macos`]): one snapshot per client.
    #[cfg(target_os = "macos")]
    mod facts {
        use std::collections::HashMap;

        use crate::macos::Snapshot;

        pub(super) use crate::macos::flare_pid;

        /// Every process as pid to parent pid, a parent of launchd as 0 (for the tests that start real processes).
        pub fn live_parents() -> Option<HashMap<u32, u32>> {
            Snapshot::now().map(|s| s.parents)
        }

        /// [`crate::link::client_refusal`] on one snapshot of the live processes.
        pub fn live_refusal(client: u32, flare: u32) -> Option<String> {
            let Some(snap) = Snapshot::now() else {
                return Some("the bridge could not read the process list".into());
            };
            let born = |pid: u32| snap.born.get(&pid).copied();
            crate::link::client_refusal(
                &crate::link::ProcFacts {
                    parents: &snap.parents,
                    born: &born,
                    is_shell: &crate::macos::is_shell,
                },
                client,
                flare,
            )
        }
    }

    /// Why a client may not use the bridge, or None. A program Flare runs (an agent in a tab, or anything it starts)
    /// would otherwise reach the powers rule S3 keeps from the agent through this pipe; only a program outside
    /// Flare (the tunnel) may. Refused too when the client cannot be told ([`super::client_refusal`]).
    fn refusal(end: &PipeEnd, refuse_under: Option<u32>) -> Option<String> {
        let root = refuse_under?;
        let Some(pid) = end.client_process_id() else {
            return Some("the bridge could not tell which program called it".into());
        };
        live_refusal(pid, root)
    }

    /// The helper's loop: one request per connection, answered by `serve_one`. A client that runs under Flare is
    /// refused.
    pub fn serve(
        serve_one: impl FnMut(&str, &Value) -> Result<Value, String>,
    ) -> Result<(), String> {
        let flare = flare_pid().ok_or("could not tell which process started the helper")?;
        let listener =
            LocalListener::bind(&name()?).map_err(|e| format!("the bridge pipe: {e}"))?;
        serve_on(listener, Some(flare), serve_one)
    }

    /// [serve] on a bound listener; a client that is `refuse_under` or runs under it is refused.
    pub fn serve_on(
        mut listener: LocalListener,
        refuse_under: Option<u32>,
        mut serve_one: impl FnMut(&str, &Value) -> Result<Value, String>,
    ) -> Result<(), String> {
        loop {
            let end = match listener.accept() {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("flare-session-bridge: a connection failed: {e}");
                    continue;
                }
            };
            if let Some(why) = refusal(&end, refuse_under) {
                eprintln!("flare-session-bridge: refused a client: {why}");
                let _ = write_line(
                    &end,
                    format!("{}\n", json!({"error": why})).as_bytes(),
                    LINE_MAX,
                );
                continue;
            }
            let reply = match read_one(&end, 5_000) {
                Ok(req) => {
                    let tool = req["tool"].as_str().unwrap_or("").to_string();
                    let args = req.get("args").cloned().unwrap_or(json!({}));
                    match serve_one(&tool, &args) {
                        Ok(v) => json!({"ok": v}),
                        Err(e) => json!({"error": e}),
                    }
                }
                Err(e) => json!({"error": e}),
            };
            let _ = write_line(&end, format!("{reply}\n").as_bytes(), LINE_MAX);
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub use imp::{FlareLink, ask, ask_on, live_parents, live_refusal, serve, serve_on};

#[cfg(not(any(windows, target_os = "macos")))]
pub fn ask(_tool: &str, _args: &Value) -> Result<Value, String> {
    Err("The Flare session bridge runs on Windows and macOS only.".into())
}

impl Backend for PipeBackend {
    fn call(&mut self, tool: &str, args: &Value) -> Result<Value, String> {
        ask(tool, args)
    }
}

/// The helper: serves the pipe until it is stopped (Flare ends it with the plugin), each call through [`crate::relay`].
#[cfg(any(windows, target_os = "macos"))]
pub fn run_helper() -> Result<(), String> {
    let mut flare = FlareLink::from_env()?;
    serve(|tool, args| {
        let r = crate::relay::handle(tool, args, &mut flare as &mut dyn crate::relay::Flare);
        eprintln!(
            "flare-session-bridge: {}",
            crate::relay::log_line(tool, args, &r)
        );
        r
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn run_helper() -> Result<(), String> {
    Err("The Flare session bridge runs on Windows and macOS only.".into())
}
