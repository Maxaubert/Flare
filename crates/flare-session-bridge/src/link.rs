//! The local pipe between the MCP server and the helper, and the helper's link to Flare.
//!
//! The pipe is `flare_ctl::pipe::LocalListener`: owner-only, remote clients rejected, made first by the helper. The
//! MCP server checks that the process serving it runs as the same user. One request per connection: a line
//! `{"tool", "args"}` in, a line `{"ok"}` or `{"error"}` out. The plugin's token never crosses it.
//!
//! Windows only, as Flare's plugin helpers are here; elsewhere every call says the bridge is unavailable.

use serde_json::Value;

use crate::mcp::Backend;

/// How long the MCP server waits for the helper's answer (Flare's own calls take at most 20 s).
pub const ANSWER_WAIT_MS: u64 = 25_000;
/// The longest request or answer line.
pub const LINE_MAX: usize = 256 * 1024;

/// The MCP server's backend: each call goes to the helper over the pipe.
pub struct PipeBackend;

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    use flare_ctl::framing::{LineReader, write_line};
    use flare_ctl::pipe::{LocalListener, PipeEnd, local_pipe_name, open_local};
    use flare_ctl::{Client, ClientError, HelloParams};
    use serde_json::{Value, json};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    use super::{ANSWER_WAIT_MS, LINE_MAX};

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
            Err(ClientError::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::NotFound)
                    || e.raw_os_error() == Some(2) =>
            {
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

    /// True when `pid` is `root` or runs under it (its parent, the parent's parent, ...).
    pub fn descends_from(parents: &HashMap<u32, u32>, pid: u32, root: u32) -> bool {
        let mut at = pid;
        for _ in 0..64 {
            if at == root {
                return true;
            }
            match parents.get(&at) {
                Some(&p) if p != 0 && p != at => at = p,
                _ => return false,
            }
        }
        false
    }

    /// Flare: the process that started this helper.
    fn flare_pid() -> Option<u32> {
        parents()?.get(&std::process::id()).copied()
    }

    /// Why a client may not use the bridge, or None. A program Flare runs (an agent in a tab, or anything it starts)
    /// would otherwise reach the powers rule S3 keeps from the agent through this pipe; only a program outside
    /// Flare (the tunnel) may. Refused too when the client cannot be told.
    fn refusal(end: &PipeEnd, refuse_under: Option<u32>) -> Option<String> {
        let root = refuse_under?;
        let Some(pid) = end.client_process_id() else {
            return Some("the bridge could not tell which program called it".into());
        };
        match parents() {
            Some(p) if !descends_from(&p, pid, root) => None,
            Some(_) => Some(
                "a program running inside Flare may not use the bridge; run the tunnel outside Flare".into(),
            ),
            None => Some("the bridge could not read the process list".into()),
        }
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

#[cfg(windows)]
pub use imp::{FlareLink, ask, ask_on, descends_from, serve, serve_on};

#[cfg(not(windows))]
pub fn ask(_tool: &str, _args: &Value) -> Result<Value, String> {
    Err("The Flare session bridge runs on Windows only for now.".into())
}

impl Backend for PipeBackend {
    fn call(&mut self, tool: &str, args: &Value) -> Result<Value, String> {
        ask(tool, args)
    }
}

/// The helper: serves the pipe until it is stopped (Flare ends it with the plugin), each call through [`crate::relay`].
#[cfg(windows)]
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

#[cfg(not(windows))]
pub fn run_helper() -> Result<(), String> {
    Err("The Flare session bridge runs on Windows only for now.".into())
}
