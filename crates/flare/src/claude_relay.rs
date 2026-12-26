//! Ported from Hats by Filip Sushko (https://github.com/zyuzka/hats, MIT licence; NOTICE): GatewayRefusal, GatewayForward, GatewayPaths, GatewayBodyLimit, GatewayErrorBody, RateLimitHeaders.
//!
//! The Claude relay (rules 1660 to 1664, spec `docs/superpowers/specs/2026-12-16-live-account-switch-design.md`): a
//! small HTTP/1.1 server on `127.0.0.1` that Claude tabs reach through [`env`]'s three variables. It forwards every
//! request to Anthropic untouched (the `Authorization` header is never read, only an 8-hex fingerprint of it is
//! taken) and streams the answer back as it comes. After an account switch it waits [`SETTLE`], then answers each
//! session's next inference call once with 401: Claude Code then reads its login again (the live file the switch
//! wrote) and goes on under the new account. Nothing closes.
//!
//! Since rule 1730 (2026-12-18) the relay is only a hidden fallback (`flare.accounts.liveRelay`, off by default, rule
//! 1731): Claude Code 2.1.352 reads a changed live login by itself before its next call, and any
//! `ANTHROPIC_BASE_URL` that is not api.anthropic.com turns Remote Control off. Research note:
//! `docs/research/2026-12-18-claude-code-live-login-reload.md`.
//!
//! One thread per connection, ureq upstream; no async stack. Loopback only, and a request whose `Host` is not this
//! loopback port is refused (DNS rebinding).

use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// How long the relay waits after a switch before it answers a session with 401 (Hats' `defaultSettle`): calls
/// already under way finish under the old account first.
pub const SETTLE: Duration = Duration::from_secs(35);
/// The sessions answered since the last switch that are remembered (Hats' `sessionsRemembered`).
pub const SESSIONS_REMEMBERED: usize = 256;
/// The longest session id kept as a key (Hats' `sessionIdCap`).
pub const SESSION_ID_CAP: usize = 64;
/// The key of a call with no session id: all such calls share one 401.
pub const UNIDENTIFIED: &str = "(unidentified)";
/// The biggest request body taken (Hats' `GatewayBodyLimit.maxBytes`).
pub const BODY_MAX: usize = 64 * 1024 * 1024;
/// The biggest request head taken.
pub const HEAD_MAX: usize = 64 * 1024;
/// The calls a switch answers with 401 (Hats' `GatewayPaths.inference`).
pub const INFERENCE: [&str; 2] = ["/v1/messages", "/v1/complete"];
/// The header that names a Claude Code session.
pub const SESSION_HEADER: &str = "x-claude-code-session-id";
/// Where calls go.
pub const UPSTREAM: &str = "https://api.anthropic.com";
/// The three variables a tab gets (Hats' `GatewayEnvironment`).
pub const BASE_VAR: &str = "ANTHROPIC_BASE_URL";
pub const FIRST_PARTY_VAR: &str = "_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL";
pub const LOOPBACK_VAR: &str = "CLAUDE_GATEWAY_ALLOW_LOOPBACK";
/// A connection with no new request for this long is closed.
const IDLE: Duration = Duration::from_secs(300);
/// An answer from Anthropic with no byte for this long is given up (a connection a sleep or a network change left half
/// open). A streamed answer pings far more often, however long it runs.
const UPSTREAM_IDLE: Duration = Duration::from_secs(600);
/// How long the relay waits after a connection it could not take (no free file handles) before it tries the next.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);
/// Headers never passed on (Hats' `GatewayForward.hopByHop`). `accept-encoding` is set to `identity` upstream instead,
/// so the bytes passed back are the ones Anthropic sent.
pub const HOP_BY_HOP: [&str; 11] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "trailers",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
];
/// The 401 body (Hats' `GatewayErrorBody.refusal`).
pub const REFUSAL_BODY: &str = r#"{"type":"error","error":{"type":"authentication_error","message":"flare relay: the account was switched; read the login again"}}"#;
/// The prefix of the usage headers handed to the usage side (Hats' `RateLimitHeaders`).
pub const USAGE_PREFIX: &str = "anthropic-ratelimit-unified-";

/// An 8-hex fingerprint of an `Authorization` value (Hats' `GatewayCredential.fingerprint`): the first 4 bytes of
/// the token's SHA-256. `none` for no token. The token itself is never kept.
pub fn fingerprint(header: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    let Some(h) = header.filter(|h| !h.is_empty()) else {
        return "none".into();
    };
    let raw = h.split_once(' ').map_or(h, |(_, t)| t).trim();
    if raw.is_empty() {
        return "none".into();
    }
    let d = Sha256::digest(raw.as_bytes());
    d[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `path` (a query allowed) is an inference call.
pub fn is_inference(path: &str) -> bool {
    let p = path.split('?').next().unwrap_or("");
    INFERENCE.contains(&p)
}

/// Whether a `Host` header names this relay's loopback port (Hats' `GatewayPaths.isFromLoopback`).
pub fn is_from_loopback(host: Option<&str>, port: u16) -> bool {
    let Some(host) = host.map(str::trim).filter(|h| !h.is_empty()) else {
        return false;
    };
    let (named, carried) = if host.starts_with('[') {
        let Some(close) = host.find(']') else {
            return false;
        };
        let rest = &host[close + 1..];
        let carried = if let Some(p) = rest.strip_prefix(':') {
            Some(p)
        } else if rest.is_empty() {
            None
        } else {
            Some("")
        };
        (&host[..=close], carried)
    } else if let Some((n, p)) = host.rsplit_once(':') {
        (n, Some(p))
    } else {
        (host, None)
    };
    let named = named.to_ascii_lowercase();
    if !["127.0.0.1", "localhost", "[::1]"].contains(&named.as_str()) {
        return false;
    }
    match carried {
        None => port == 80,
        Some(p) => p.parse::<u16>().ok() == Some(port),
    }
}

/// A session id as a key (Hats' `GatewayRefusal.sessionKey`): ASCII letters, digits, `-` and `_` kept, anything else
/// a dot, at most [`SESSION_ID_CAP`] characters.
pub fn session_key(session: Option<&str>) -> String {
    let Some(s) = session else {
        return UNIDENTIFIED.into();
    };
    let k: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '.'
            }
        })
        .take(SESSION_ID_CAP)
        .collect();
    if k.is_empty() { UNIDENTIFIED.into() } else { k }
}

/// The upstream URL of a request target (Hats' `GatewayForward.upstreamURL`): only an origin-form target (`/path?q`).
pub fn upstream_url(target: &str, upstream: &str) -> Option<String> {
    if !target.starts_with('/') || target.starts_with("//") {
        return None;
    }
    Some(format!("{}{}", upstream.trim_end_matches('/'), target))
}

/// The once-per-session 401 after a switch (Hats' `GatewayRefusal`).
pub struct Refusal {
    settle: Duration,
    clock: Box<dyn Fn() -> Instant + Send + Sync>,
    state: Mutex<RefusalState>,
}

#[derive(Default)]
struct RefusalState {
    since: Option<Instant>,
    moved: HashSet<String>,
    order: VecDeque<String>,
    refusals: u64,
}

impl Refusal {
    pub fn new(settle: Duration) -> Refusal {
        Refusal::with_clock(settle, Box::new(Instant::now))
    }

    pub fn with_clock(settle: Duration, clock: Box<dyn Fn() -> Instant + Send + Sync>) -> Refusal {
        Refusal {
            settle,
            clock,
            state: Mutex::new(RefusalState::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RefusalState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A switch happened: the settle time starts again and every session is to be answered once more.
    pub fn switched(&self) {
        let now = (self.clock)();
        let mut s = self.lock();
        s.since = Some(now);
        s.moved.clear();
        s.order.clear();
    }

    /// Whether this call gets the 401: an inference call with a token, after the settle time, from a session not
    /// answered since the switch. A `true` remembers the session.
    pub fn should_refuse(&self, path: &str, credential: &str, session: Option<&str>) -> bool {
        let key = session_key(session);
        let now = (self.clock)();
        let mut s = self.lock();
        let Some(since) = s.since else {
            return false;
        };
        if !is_inference(path) || credential == "none" {
            return false;
        }
        if now.saturating_duration_since(since) < self.settle || s.moved.contains(&key) {
            return false;
        }
        s.moved.insert(key.clone());
        s.order.push_back(key);
        while s.order.len() > SESSIONS_REMEMBERED {
            if let Some(old) = s.order.pop_front() {
                s.moved.remove(&old);
            }
        }
        s.refusals += 1;
        true
    }

    /// The 401s given so far.
    #[cfg(test)]
    pub fn refusals(&self) -> u64 {
        self.lock().refusals
    }
}

/// What one answer said of the account's usage: the token's fingerprint, the status, and the
/// `anthropic-ratelimit-unified-*` headers (names lower case). Never the token.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub fingerprint: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// The 5-hour and weekly use in percent (Hats' `RateLimitHeaders.findReading`), each when present.
    pub fn percents(&self) -> (Option<u8>, Option<u8>) {
        let pct = |name: &str| {
            self.header(name)
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|f| f.is_finite())
                .map(|f| (f.clamp(0.0, 1.0) * 100.0).round() as u8)
        };
        (
            pct("anthropic-ratelimit-unified-5h-utilization"),
            pct("anthropic-ratelimit-unified-7d-utilization"),
        )
    }

    /// The answer says the account is at its limit: a 429, a `rejected` status, or a window at 100%.
    pub fn at_limit(&self) -> bool {
        let (h5, w) = self.percents();
        self.status == 429
            || self
                .header("anthropic-ratelimit-unified-status")
                .is_some_and(|s| s.eq_ignore_ascii_case("rejected"))
            || h5.is_some_and(|p| p >= 100)
            || w.is_some_and(|p| p >= 100)
    }
}

/// Where the usage headers go.
pub type Sink = Arc<dyn Fn(Seen) + Send + Sync>;

struct Ctx {
    port: u16,
    upstream: String,
    refusal: Refusal,
    agent: ureq::Agent,
    sink: Option<Sink>,
}

/// How the relay asks Anthropic. `idle` restarts with every read, so it never cuts a long answer that still comes.
fn upstream_config(idle: Duration) -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(idle))
}

/// A running relay.
pub struct Relay {
    ctx: Arc<Ctx>,
}

impl Relay {
    /// Binds `127.0.0.1` on a port the OS picks and serves on a thread of its own.
    pub fn start(upstream: &str, settle: Duration, sink: Option<Sink>) -> std::io::Result<Relay> {
        let agent: ureq::Agent = upstream_config(UPSTREAM_IDLE).build().into();
        Relay::start_with(upstream, settle, sink, agent)
    }

    fn start_with(
        upstream: &str,
        settle: Duration,
        sink: Option<Sink>,
        agent: ureq::Agent,
    ) -> std::io::Result<Relay> {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
        let port = listener.local_addr()?.port();
        let ctx = Arc::new(Ctx {
            port,
            upstream: upstream.to_string(),
            refusal: Refusal::new(settle),
            agent,
            sink,
        });
        let c = Arc::clone(&ctx);
        std::thread::Builder::new()
            .name("flare-claude-relay".into())
            .spawn(move || accept_loop(listener, c))?;
        Ok(Relay { ctx })
    }

    pub fn port(&self) -> u16 {
        self.ctx.port
    }

    /// The relay's address, as the tabs' `ANTHROPIC_BASE_URL`.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.ctx.port)
    }

    /// The three variables a tab gets.
    pub fn env(&self) -> Vec<(String, String)> {
        env_for(&self.url())
    }

    /// A switch happened (rule 1660).
    pub fn switched(&self) {
        self.ctx.refusal.switched();
    }

    #[cfg(test)]
    pub fn refusals(&self) -> u64 {
        self.ctx.refusal.refusals()
    }
}

/// The three variables for a relay at `url`.
pub fn env_for(url: &str) -> Vec<(String, String)> {
    vec![
        (BASE_VAR.into(), url.into()),
        (FIRST_PARTY_VAR.into(), "1".into()),
        (LOOPBACK_VAR.into(), "1".into()),
    ]
}

/// Whether a tab's variables point at the relay at `url` (rule 1662): such a tab follows a switch by itself.
pub fn follows(env: &[(String, String)], url: &str) -> bool {
    env.iter().any(|(k, v)| k == BASE_VAR && v == url)
}

/// Whether the three variables in `get` are a relay's (another Flare's, inherited by a Flare started from its tab):
/// a loopback `http` base URL with both flags set.
pub fn inherited(get: &dyn Fn(&str) -> Option<String>) -> bool {
    let Some(base) = get(BASE_VAR) else {
        return false;
    };
    let loopback = base
        .strip_prefix("http://")
        .is_some_and(|rest| rest.starts_with("127.0.0.1:") || rest.starts_with("localhost:"));
    loopback
        && get(FIRST_PARTY_VAR).as_deref() == Some("1")
        && get(LOOPBACK_VAR).as_deref() == Some("1")
}

/// Drops a relay's variables this process inherited (rule 1663): `main` calls it right after the bootstrap, before
/// Flare starts a thread. A base URL the person set stays, and the relay is then not used.
pub fn forget_inherited() {
    if inherited(&|k| std::env::var(k).ok()) {
        for var in [BASE_VAR, FIRST_PARTY_VAR, LOOPBACK_VAR] {
            // SAFETY: called once, right after the bootstrap in `main`; Flare has started no other thread yet.
            unsafe { std::env::remove_var(var) };
        }
    }
}

static RELAY: OnceLock<Option<Relay>> = OnceLock::new();
static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());
/// The most usage answers kept until the window takes them.
const SEEN_MAX: usize = 64;

/// Whether this Flare runs the live switch, and so may run the relay fallback (rules 1663, 1664, 1730 and 1934): on a
/// system whose live login it can reach (`supported`: Windows, macOS, [`crate::live_switch::supported`]), and never
/// when the person set their own `ANTHROPIC_BASE_URL` (their tabs keep it) or `CLAUDE_CONFIG_DIR` (the live login is
/// then not `~/.claude`'s). Else why not, for the diag line.
pub fn launch_allowed(
    supported: bool,
    get: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<(), &'static str> {
    if !supported {
        return Err("not on this system; tabs are moved the old way");
    }
    if get(BASE_VAR).is_some() {
        return Err("ANTHROPIC_BASE_URL is set; tabs keep it and are moved the old way");
    }
    if get(crate::accounts::CLAUDE_VAR).is_some_and(|v| !v.is_empty()) {
        return Err("CLAUDE_CONFIG_DIR is set; tabs are moved the old way");
    }
    Ok(())
}

/// Starts the app's relay once (where the live switch runs, [`launch_allowed`]). None
/// when the person set their own `ANTHROPIC_BASE_URL` (their tabs are left alone, rule 1664) or the port failed (the
/// old move is used, a diag line says so).
pub fn launch() -> Option<&'static Relay> {
    RELAY
        .get_or_init(|| {
            if let Err(why) =
                launch_allowed(crate::live_switch::supported(), &|k| std::env::var_os(k))
            {
                log::info!("claude relay: {why}");
                return None;
            }
            let sink: Sink = Arc::new(|s: Seen| {
                let mut v = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
                v.push(s);
                let over = v.len().saturating_sub(SEEN_MAX);
                v.drain(..over);
            });
            match Relay::start(UPSTREAM, SETTLE, Some(sink)) {
                Ok(r) => {
                    log::info!("claude relay: on port {}", r.port());
                    Some(r)
                }
                Err(e) => {
                    log::warn!(
                        "claude relay: did not start ({e}); tabs follow the live file alone"
                    );
                    None
                }
            }
        })
        .as_ref()
}

/// The app's relay, when it runs.
pub fn running() -> Option<&'static Relay> {
    RELAY.get().and_then(Option::as_ref)
}

/// The usage answers seen since the last call.
pub fn take_seen() -> Vec<Seen> {
    std::mem::take(&mut *SEEN.lock().unwrap_or_else(PoisonError::into_inner))
}

fn accept_loop(listener: TcpListener, ctx: Arc<Ctx>) {
    let mut failing = false;
    for conn in listener.incoming() {
        let stream = match conn {
            Ok(s) => s,
            Err(e) => {
                // Said once for a run of failures.
                if !failing {
                    log::warn!("claude relay: a connection could not be taken: {e}");
                }
                failing = true;
                // sync-ok: the relay's own accept thread
                std::thread::sleep(ACCEPT_PAUSE);
                continue;
            }
        };
        failing = false;
        // Loopback only: the listener is bound to 127.0.0.1, and a peer from elsewhere is closed.
        if !stream.peer_addr().is_ok_and(|a| a.ip().is_loopback()) {
            continue;
        }
        let c = Arc::clone(&ctx);
        let _ = std::thread::Builder::new()
            .name("flare-claude-relay-conn".into())
            .spawn(move || serve(stream, &c));
    }
}

/// A request's head.
struct Head {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

impl Head {
    fn get(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn closes(&self) -> bool {
        self.get("connection")
            .is_some_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case("close")))
    }
}

enum Got {
    Head(Head),
    Closed,
    Bad,
}

fn read_head(r: &mut impl BufRead) -> Got {
    let mut lines = Vec::new();
    let mut total = 0usize;
    loop {
        let mut line = Vec::new();
        // Never more than the head's limit in memory, even for one line with no end.
        let room = (HEAD_MAX + 1).saturating_sub(total) as u64;
        match r.by_ref().take(room).read_until(b'\n', &mut line) {
            Ok(0) if lines.is_empty() => return Got::Closed,
            Ok(0) | Err(_) => {
                return if lines.is_empty() {
                    Got::Closed
                } else {
                    Got::Bad
                };
            }
            Ok(n) => total += n,
        }
        if total > HEAD_MAX {
            return Got::Bad;
        }
        while line.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
            line.pop();
        }
        if line.is_empty() {
            if lines.is_empty() {
                continue; // a stray CRLF between requests
            }
            break;
        }
        let Ok(s) = String::from_utf8(line) else {
            return Got::Bad;
        };
        lines.push(s);
    }
    let mut it = lines.into_iter();
    let first = it.next().unwrap_or_default();
    let mut parts = first.split(' ');
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return Got::Bad;
    };
    if !version.starts_with("HTTP/1.") || method.is_empty() {
        return Got::Bad;
    }
    let mut headers = Vec::new();
    for l in it {
        let Some((k, v)) = l.split_once(':') else {
            return Got::Bad;
        };
        headers.push((k.trim().to_string(), v.trim().to_string()));
    }
    Got::Head(Head {
        method: method.to_string(),
        target: target.to_string(),
        headers,
    })
}

enum Body {
    Ok(Vec<u8>),
    TooBig,
    Bad,
}

fn read_body(r: &mut impl BufRead, h: &Head) -> Body {
    let chunked = h
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    if chunked {
        let mut out = Vec::new();
        loop {
            let Some(size) = bounded_line(r) else {
                return Body::Bad;
            };
            let hex = size.trim().split(';').next().unwrap_or("");
            let Ok(n) = usize::from_str_radix(hex, 16) else {
                return Body::Bad;
            };
            if n == 0 {
                // Trailers, up to the empty line.
                let mut taken = 0usize;
                loop {
                    let Some(t) = bounded_line(r) else {
                        return Body::Bad;
                    };
                    taken += t.len();
                    if t.trim().is_empty() || taken > HEAD_MAX {
                        break;
                    }
                }
                return Body::Ok(out);
            }
            // Checked: a size line of `ffffffffffffffff` must be a 413, never an overflow.
            if out.len().checked_add(n).is_none_or(|t| t > BODY_MAX) {
                return Body::TooBig;
            }
            let start = out.len();
            out.resize(start + n, 0);
            if r.read_exact(&mut out[start..]).is_err() {
                return Body::Bad;
            }
            let mut crlf = [0u8; 2];
            if r.read_exact(&mut crlf).is_err() {
                return Body::Bad;
            }
        }
    }
    let len = match h.get("content-length") {
        None => 0,
        Some(v) => match v.trim().parse::<usize>() {
            Ok(n) => n,
            Err(_) => return Body::Bad,
        },
    };
    if len > BODY_MAX {
        return Body::TooBig;
    }
    let mut out = vec![0u8; len];
    if r.read_exact(&mut out).is_err() {
        return Body::Bad;
    }
    Body::Ok(out)
}

/// One line of at most [`HEAD_MAX`] bytes (a chunk size or a trailer). None when it is longer, cut off or not text.
fn bounded_line(r: &mut impl BufRead) -> Option<String> {
    let mut line = Vec::new();
    r.by_ref()
        .take(HEAD_MAX as u64 + 1)
        .read_until(b'\n', &mut line)
        .ok()?;
    if line.len() > HEAD_MAX {
        return None;
    }
    String::from_utf8(line).ok()
}

fn reason(code: u16) -> &'static str {
    ureq::http::StatusCode::from_u16(code)
        .ok()
        .and_then(|s| s.canonical_reason())
        .unwrap_or("Status")
}

/// A whole answer with a JSON body, then the connection closes when `close`.
fn respond(w: &mut impl Write, code: u16, body: &str, close: bool) -> std::io::Result<()> {
    write!(
        w,
        "HTTP/1.1 {code} {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{}\r\n{body}",
        reason(code),
        body.len(),
        if close { "connection: close\r\n" } else { "" },
    )?;
    w.flush()
}

fn error_body(message: &str) -> String {
    serde_json::json!({"type": "error", "error": {"type": "api_error", "message": format!("flare relay: {message}")}})
        .to_string()
}

fn serve(stream: TcpStream, ctx: &Ctx) {
    let _ = stream.set_read_timeout(Some(IDLE));
    let _ = stream.set_nodelay(true);
    let Ok(write_half) = stream.try_clone() else {
        return;
    };
    let mut r = BufReader::new(stream);
    let mut w = write_half;
    loop {
        let head = match read_head(&mut r) {
            Got::Head(h) => h,
            Got::Closed => break,
            Got::Bad => {
                let _ = respond(
                    &mut w,
                    400,
                    &error_body("a request it could not read"),
                    true,
                );
                break;
            }
        };
        if !is_from_loopback(head.get("host"), ctx.port) {
            let _ = respond(
                &mut w,
                403,
                &error_body("a Host that is not this loopback port"),
                true,
            );
            break;
        }
        let body = match read_body(&mut r, &head) {
            Body::Ok(b) => b,
            Body::TooBig => {
                let _ = respond(
                    &mut w,
                    413,
                    &error_body("the request body is larger than the relay takes"),
                    true,
                );
                break;
            }
            Body::Bad => {
                let _ = respond(
                    &mut w,
                    400,
                    &error_body("a request body it could not read"),
                    true,
                );
                break;
            }
        };
        let path = head.target.split('?').next().unwrap_or("").to_string();
        let credential = fingerprint(head.get("authorization"));
        let close = head.closes();
        let ok = if ctx
            .refusal
            .should_refuse(&path, &credential, head.get(SESSION_HEADER))
        {
            log::info!("claude relay: 401 after a switch for {credential}");
            respond(&mut w, 401, REFUSAL_BODY, close).is_ok()
        } else {
            forward(ctx, &head, body, &credential, &mut w, close)
        };
        if !ok || close {
            break;
        }
    }
    let _ = w.shutdown(Shutdown::Both);
}

/// Passes one request on and streams the answer back, chunked, a flush after every read. False when the connection
/// is to close.
fn forward(
    ctx: &Ctx,
    head: &Head,
    body: Vec<u8>,
    credential: &str,
    w: &mut TcpStream,
    close: bool,
) -> bool {
    let Some(url) = upstream_url(&head.target, &ctx.upstream) else {
        return respond(
            w,
            502,
            &error_body("the request target could not be resolved"),
            close,
        )
        .is_ok();
    };
    let mut b = ureq::http::Request::builder()
        .method(head.method.as_str())
        .uri(url.as_str());
    for (k, v) in &head.headers {
        let lk = k.to_ascii_lowercase();
        if HOP_BY_HOP.contains(&lk.as_str()) || lk == "accept-encoding" {
            continue;
        }
        b = b.header(k.as_str(), v.as_str());
    }
    b = b.header("accept-encoding", "identity");
    let sent = if body.is_empty() {
        b.body(ureq::SendBody::none())
            .map_err(|_| ())
            .and_then(|req| ctx.agent.run(req).map_err(|_| ()))
    } else {
        b.body(body)
            .map_err(|_| ())
            .and_then(|req| ctx.agent.run(req).map_err(|_| ()))
    };
    let Ok(resp) = sent else {
        return respond(w, 502, &error_body("Anthropic could not be reached"), close).is_ok();
    };
    // sync-ok: an HTTP status read, on the relay's connection thread
    let status = resp.status().as_u16();
    let (parts, rbody) = resp.into_parts();
    let mut usage = Vec::new();
    let mut out = format!("HTTP/1.1 {status} {}\r\n", reason(status));
    // ureq decodes a gzip body although identity was asked for: the header would then lie.
    let decoded = parts
        .headers
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("gzip"));
    for (k, v) in &parts.headers {
        let lk = k.as_str().to_ascii_lowercase();
        let Ok(v) = v.to_str() else { continue };
        if lk.starts_with(USAGE_PREFIX) {
            usage.push((lk.clone(), v.to_string()));
        }
        if HOP_BY_HOP.contains(&lk.as_str()) || (decoded && lk == "content-encoding") {
            continue;
        }
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    if (!usage.is_empty() || status == 429)
        && let Some(sink) = &ctx.sink
    {
        sink(Seen {
            fingerprint: credential.to_string(),
            status,
            headers: usage,
        });
    }
    let no_body = head.method.eq_ignore_ascii_case("HEAD") || status == 204 || status == 304;
    if !no_body {
        out.push_str("transfer-encoding: chunked\r\n");
    }
    if close {
        out.push_str("connection: close\r\n");
    }
    out.push_str("\r\n");
    if w.write_all(out.as_bytes())
        .and_then(|()| w.flush())
        .is_err()
    {
        return false;
    }
    if no_body {
        return true;
    }
    let mut reader = rbody.into_reader();
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let chunk = w
                    .write_all(format!("{n:x}\r\n").as_bytes())
                    .and_then(|()| w.write_all(&buf[..n]))
                    .and_then(|()| w.write_all(b"\r\n"))
                    .and_then(|()| w.flush());
                if chunk.is_err() {
                    return false;
                }
            }
            // The upstream broke off: the client sees the stream end without its last chunk.
            Err(_) => return false,
        }
    }
    w.write_all(b"0\r\n\r\n").and_then(|()| w.flush()).is_ok()
}

#[cfg(test)]
#[path = "claude_relay_tests.rs"]
mod tests;
