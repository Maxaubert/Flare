//! The relay's tests (rules 1660 to 1664): the pure parts, then a real relay on loopback in front of a fake upstream
//! on loopback. Nothing leaves the PC; no real token is used.

#[cfg(test)]
use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;

#[test]
fn a_fingerprint_is_eight_hex_of_the_token_and_never_the_token() {
    // The spike's fake token A (docs/superpowers/specs/2026-12-16-live-account-switch-design.md).
    assert_eq!(fingerprint(Some("Bearer sk-ant-oat01-FAKE-A")), "3a2d400d");
    assert_eq!(fingerprint(Some("sk-ant-oat01-FAKE-A")), "3a2d400d");
    assert_eq!(fingerprint(None), "none");
    assert_eq!(fingerprint(Some("")), "none");
    assert_eq!(fingerprint(Some("Bearer ")), "none");
}

#[test]
fn only_messages_and_complete_are_inference() {
    assert!(is_inference("/v1/messages"));
    assert!(is_inference("/v1/messages?beta=true"));
    assert!(is_inference("/v1/complete"));
    assert!(!is_inference("/v1/messages/count_tokens"));
    assert!(!is_inference("/api/oauth/usage"));
}

#[test]
fn the_host_must_be_this_loopback_port() {
    assert!(is_from_loopback(Some("127.0.0.1:4000"), 4000));
    assert!(is_from_loopback(Some("localhost:4000"), 4000));
    assert!(is_from_loopback(Some("LOCALHOST:4000"), 4000));
    assert!(is_from_loopback(Some("[::1]:4000"), 4000));
    assert!(!is_from_loopback(Some("127.0.0.1:4001"), 4000));
    assert!(!is_from_loopback(Some("evil.example:4000"), 4000));
    assert!(!is_from_loopback(Some("127.0.0.1.evil.example:4000"), 4000));
    assert!(!is_from_loopback(Some("127.0.0.1"), 4000));
    assert!(is_from_loopback(Some("127.0.0.1"), 80));
    assert!(!is_from_loopback(None, 4000));
    assert!(!is_from_loopback(Some("[::1"), 4000));
}

#[test]
fn a_session_key_keeps_safe_characters_and_is_capped() {
    assert_eq!(session_key(None), UNIDENTIFIED);
    assert_eq!(session_key(Some("")), UNIDENTIFIED);
    assert_eq!(session_key(Some("ab-c_1")), "ab-c_1");
    assert_eq!(session_key(Some("a b/é")), "a.b..");
    assert_eq!(session_key(Some(&"x".repeat(100))).len(), SESSION_ID_CAP);
}

#[test]
fn only_an_origin_form_target_goes_upstream() {
    assert_eq!(
        upstream_url("/v1/messages?beta=true", "https://api.anthropic.com/").as_deref(),
        Some("https://api.anthropic.com/v1/messages?beta=true")
    );
    assert_eq!(
        upstream_url("http://evil.example/v1/messages", UPSTREAM),
        None
    );
    assert_eq!(upstream_url("//evil.example/x", UPSTREAM), None);
    assert_eq!(upstream_url("*", UPSTREAM), None);
}

fn clocked(settle: Duration) -> (Refusal, Arc<Mutex<Instant>>) {
    let now = Arc::new(Mutex::new(Instant::now()));
    let n = Arc::clone(&now);
    (
        Refusal::with_clock(settle, Box::new(move || *n.lock().unwrap())),
        now,
    )
}

/// Rule 1660: one 401 a session after the settle time, never before, never twice for one switch.
#[test]
fn a_switch_refuses_each_session_once_after_the_settle_time() {
    let (r, now) = clocked(SETTLE);
    let a = fingerprint(Some("Bearer A"));
    assert!(
        !r.should_refuse("/v1/messages", &a, Some("s1")),
        "no switch yet"
    );
    r.switched();
    *now.lock().unwrap() += Duration::from_secs(34);
    assert!(
        !r.should_refuse("/v1/messages", &a, Some("s1")),
        "still settling"
    );
    *now.lock().unwrap() += Duration::from_secs(1);
    assert!(r.should_refuse("/v1/messages", &a, Some("s1")));
    assert!(
        !r.should_refuse("/v1/messages", &a, Some("s1")),
        "never twice"
    );
    assert!(r.should_refuse("/v1/complete", &a, Some("s2")));
    assert!(
        !r.should_refuse("/v1/models", &a, Some("s3")),
        "not inference"
    );
    assert!(
        !r.should_refuse("/v1/messages", "none", Some("s3")),
        "no token: an API key's call is never refused"
    );
    assert!(r.should_refuse("/v1/messages", &a, None));
    assert!(
        !r.should_refuse("/v1/messages", &a, None),
        "the unidentified share one"
    );
    assert_eq!(r.refusals(), 3);
    // A second switch: every session once more, after its own settle time.
    r.switched();
    assert!(!r.should_refuse("/v1/messages", &a, Some("s1")));
    *now.lock().unwrap() += SETTLE;
    assert!(r.should_refuse("/v1/messages", &a, Some("s1")));
}

#[test]
fn the_sessions_remembered_are_capped() {
    let (r, _) = clocked(Duration::ZERO);
    r.switched();
    for i in 0..=SESSIONS_REMEMBERED {
        assert!(r.should_refuse("/v1/messages", "abcd1234", Some(&format!("s{i}"))));
    }
    // The oldest was forgotten; a recent one is still remembered.
    assert!(r.should_refuse("/v1/messages", "abcd1234", Some("s0")));
    assert!(!r.should_refuse(
        "/v1/messages",
        "abcd1234",
        Some(&format!("s{SESSIONS_REMEMBERED}"))
    ));
}

#[test]
fn usage_headers_read_as_percents_and_a_limit() {
    let seen = |status, h: &[(&str, &str)]| Seen {
        fingerprint: "abcd1234".into(),
        status,
        headers: h.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect(),
    };
    let s = seen(
        200,
        &[
            ("anthropic-ratelimit-unified-5h-utilization", "0.42"),
            ("anthropic-ratelimit-unified-7d-utilization", "0.995"),
        ],
    );
    assert_eq!(s.percents(), (Some(42), Some(100)));
    assert!(s.at_limit(), "99.5% rounds to 100");
    assert!(
        !seen(
            200,
            &[("anthropic-ratelimit-unified-5h-utilization", "0.5")]
        )
        .at_limit()
    );
    assert!(seen(429, &[]).at_limit());
    assert!(seen(200, &[("anthropic-ratelimit-unified-status", "rejected")]).at_limit());
    assert_eq!(seen(200, &[]).percents(), (None, None));
}

#[test]
fn inherited_relay_variables_are_told_from_the_persons_own() {
    let env = |b: Option<&str>, f: Option<&str>, l: Option<&str>| {
        let (b, f, l) = (
            b.map(String::from),
            f.map(String::from),
            l.map(String::from),
        );
        move |k: &str| match k {
            BASE_VAR => b.clone(),
            FIRST_PARTY_VAR => f.clone(),
            LOOPBACK_VAR => l.clone(),
            _ => None,
        }
    };
    assert!(inherited(&env(
        Some("http://127.0.0.1:5555"),
        Some("1"),
        Some("1")
    )));
    assert!(!inherited(&env(
        Some("https://proxy.corp.example"),
        Some("1"),
        Some("1")
    )));
    assert!(!inherited(&env(
        Some("http://127.0.0.1:5555"),
        None,
        Some("1")
    )));
    assert!(!inherited(&env(None, Some("1"), Some("1"))));
    let url = "http://127.0.0.1:5555";
    assert!(follows(&env_for(url), url));
    assert!(
        !follows(&env_for("http://127.0.0.1:6666"), url),
        "another Flare's relay"
    );
    assert!(!follows(&[], url));
}

// ---- a real relay in front of a fake upstream ----

/// What the fake upstream got.
#[derive(Clone, Debug, Default)]
struct Got {
    line: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Got {
    fn header(&self, k: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_str())
    }
}

type Answer = Box<dyn Fn(&mut TcpStream) + Send + Sync>;

/// A fake upstream on loopback: every request is recorded, then `answer` writes the reply and the connection closes.
fn upstream(answer: Answer) -> (String, Arc<Mutex<Vec<Got>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = Arc::clone(&got);
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let (g, answer) = (Arc::clone(&g), Arc::clone(&answer));
            std::thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let mut headers = Vec::new();
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    let h = h.trim_end();
                    if h.is_empty() {
                        break;
                    }
                    let (k, v) = h.split_once(':').unwrap();
                    headers.push((k.trim().to_string(), v.trim().to_string()));
                }
                let mut got = Got {
                    line: line.trim_end().to_string(),
                    headers,
                    body: Vec::new(),
                };
                let n: usize = got
                    .header("content-length")
                    .map_or(0, |v| v.parse().unwrap());
                got.body = vec![0; n];
                r.read_exact(&mut got.body).unwrap();
                g.lock().unwrap().push(got);
                answer(&mut s);
            });
        }
    });
    (url, got)
}

fn relay(up: &str, settle: Duration, sink: Option<Sink>) -> Relay {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .build()
        .into();
    Relay::start_with(up, settle, sink, agent).unwrap()
}

/// A reply as the client reads it: status, headers, the body de-chunked.
#[derive(Debug)]
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, k: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_str())
    }
}

fn read_reply(r: &mut impl BufRead) -> Reply {
    let mut line = String::new();
    r.read_line(&mut line).unwrap();
    let status = line.split(' ').nth(1).unwrap().parse().unwrap();
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        r.read_line(&mut h).unwrap();
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (k, v) = h.split_once(':').unwrap();
        headers.push((k.trim().to_string(), v.trim().to_string()));
    }
    let mut reply = Reply {
        status,
        headers,
        body: Vec::new(),
    };
    if reply
        .header("transfer-encoding")
        .is_some_and(|v| v.contains("chunked"))
    {
        loop {
            let mut size = String::new();
            r.read_line(&mut size).unwrap();
            let n = usize::from_str_radix(size.trim(), 16).unwrap();
            let mut chunk = vec![0; n + 2];
            r.read_exact(&mut chunk).unwrap();
            if n == 0 {
                break;
            }
            reply.body.extend_from_slice(&chunk[..n]);
        }
    } else if let Some(n) = reply.header("content-length") {
        let mut b = vec![0; n.parse().unwrap()];
        r.read_exact(&mut b).unwrap();
        reply.body = b;
    }
    reply
}

fn call(port: u16, raw: &str) -> Reply {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(raw.as_bytes()).unwrap();
    read_reply(&mut BufReader::new(s))
}

fn messages(port: u16, session: &str, body: &str) -> String {
    format!(
        "POST /v1/messages?beta=true HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer sk-ant-oat01-FAKE-A\r\n\
         x-claude-code-session-id: {session}\r\nContent-Type: application/json\r\nAccept-Encoding: gzip, br\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn ok_answer(body: &'static str, extra: &'static str) -> Answer {
    Box::new(move |s: &mut TcpStream| {
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Upstream: yes\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    })
}

/// Rule 1660: the request goes on untouched (method, path, query, the Authorization header, the body), and the reply
/// comes back with its status, headers and bytes.
#[test]
fn a_call_is_forwarded_byte_for_byte() {
    let (up, got) = upstream(ok_answer(r#"{"ok":true}"#, ""));
    let r = relay(&up, SETTLE, None);
    let reply = call(r.port(), &messages(r.port(), "s1", r#"{"model":"x"}"#));
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, br#"{"ok":true}"#);
    assert_eq!(reply.header("x-upstream"), Some("yes"));
    assert_eq!(reply.header("content-type"), Some("application/json"));
    let got = got.lock().unwrap()[0].clone();
    assert_eq!(got.line, "POST /v1/messages?beta=true HTTP/1.1");
    assert_eq!(
        got.header("authorization"),
        Some("Bearer sk-ant-oat01-FAKE-A")
    );
    assert_eq!(got.header("x-claude-code-session-id"), Some("s1"));
    assert_eq!(got.body, br#"{"model":"x"}"#);
    assert_eq!(
        got.header("host"),
        Some(up.trim_start_matches("http://")),
        "the upstream's own host, never the relay's"
    );
    assert_eq!(got.header("accept-encoding"), Some("identity"));
}

/// A chunked request body arrives whole upstream.
#[test]
fn a_chunked_request_body_is_passed_on_whole() {
    let (up, got) = upstream(ok_answer("{}", ""));
    let r = relay(&up, SETTLE, None);
    let p = r.port();
    let raw = format!(
        "POST /v1/messages HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n\
         5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"
    );
    assert_eq!(call(p, &raw).status, 200);
    assert_eq!(got.lock().unwrap()[0].body, b"hello world");
}

/// The answer streams: the client reads the first event while the upstream still holds the rest.
#[test]
fn an_answer_streams_and_is_never_held_whole() {
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go_rx = Mutex::new(go_rx);
    let (up, _) = upstream(Box::new(move |s: &mut TcpStream| {
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
        );
        let first = "event: one\ndata: {}\n\n";
        let _ = write!(s, "{:x}\r\n{first}\r\n", first.len());
        let _ = s.flush();
        // The rest only once the client has the first event (or never, and the test fails).
        let _ = go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10));
        let second = "event: two\ndata: {}\n\n";
        let _ = write!(s, "{:x}\r\n{second}\r\n0\r\n\r\n", second.len());
    }));
    let r = relay(&up, SETTLE, None);
    let mut s = TcpStream::connect(("127.0.0.1", r.port())).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(messages(r.port(), "s1", "{}").as_bytes())
        .unwrap();
    let mut br = BufReader::new(s);
    let mut seen = String::new();
    let t0 = Instant::now();
    while !seen.contains("event: one") {
        let mut l = String::new();
        let n = br
            .read_line(&mut l)
            .expect("the first event before the end");
        assert!(n > 0 && t0.elapsed() < Duration::from_secs(5));
        seen.push_str(&l);
    }
    assert!(!seen.contains("event: two"));
    go_tx.send(()).unwrap();
    let mut rest = String::new();
    let _ = br.read_to_string(&mut rest);
    assert!(rest.contains("event: two"));
}

/// Rule 1672: an upstream that goes silent in the middle of an answer is given up after the idle time, and the client
/// sees the answer end without its last chunk instead of a call that never ends.
#[test]
fn an_upstream_that_goes_silent_ends_the_answer() {
    let (end_tx, end_rx) = mpsc::channel::<()>();
    let end_rx = Mutex::new(end_rx);
    let (up, _) = upstream(Box::new(move |s: &mut TcpStream| {
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n"
        );
        let _ = s.flush();
        // The connection stays open and silent until the test is over.
        let _ = end_rx.lock().unwrap().recv_timeout(Duration::from_secs(60));
    }));
    let agent: ureq::Agent = upstream_config(Duration::from_secs(2))
        .proxy(None)
        .build()
        .into();
    let r = Relay::start_with(&up, SETTLE, None, agent).unwrap();
    let mut s = TcpStream::connect(("127.0.0.1", r.port())).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(messages(r.port(), "s1", "{}").as_bytes())
        .unwrap();
    let mut got = String::new();
    s.read_to_string(&mut got)
        .expect("the relay closes the connection, not the client's own limit");
    assert!(got.starts_with("HTTP/1.1 200"), "{got}");
    assert!(!got.contains("0\r\n\r\n"), "never a whole answer: {got}");
    drop(end_tx);
}

/// Rule 1660 end to end: nothing refused before a switch or while it settles; after it, one 401 per session, then the
/// session's calls go on.
#[test]
fn after_a_switch_each_session_gets_one_401_then_goes_on() {
    let (up, got) = upstream(ok_answer("{}", ""));
    let settling = relay(&up, Duration::from_secs(3600), None);
    settling.switched();
    assert_eq!(
        call(settling.port(), &messages(settling.port(), "s1", "{}")).status,
        200,
        "never before the settle time"
    );
    let r = relay(&up, Duration::ZERO, None);
    let p = r.port();
    assert_eq!(
        call(p, &messages(p, "s1", "{}")).status,
        200,
        "no switch yet"
    );
    r.switched();
    let refused = call(p, &messages(p, "s1", "{}"));
    assert_eq!(refused.status, 401);
    assert!(String::from_utf8_lossy(&refused.body).contains("authentication_error"));
    assert_eq!(call(p, &messages(p, "s1", "{}")).status, 200);
    assert_eq!(call(p, &messages(p, "s2", "{}")).status, 401);
    assert_eq!(call(p, &messages(p, "s2", "{}")).status, 200);
    assert_eq!(r.refusals(), 2);
    assert_eq!(
        got.lock().unwrap().len(),
        4,
        "a refused call never goes upstream"
    );
}

/// Rule 1661: a Host that is not this loopback port is refused, and nothing goes upstream.
#[test]
fn a_foreign_host_is_refused() {
    let (up, got) = upstream(ok_answer("{}", ""));
    let r = relay(&up, SETTLE, None);
    let raw = "GET /v1/models HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n";
    assert_eq!(call(r.port(), raw).status, 403);
    let raw = "GET /v1/models HTTP/1.1\r\nConnection: close\r\n\r\n";
    assert_eq!(call(r.port(), raw).status, 403, "no Host at all");
    assert!(got.lock().unwrap().is_empty());
}

#[test]
fn a_body_over_the_limit_is_refused_unread() {
    let (up, got) = upstream(ok_answer("{}", ""));
    let r = relay(&up, SETTLE, None);
    let p = r.port();
    let raw = format!(
        "POST /v1/messages HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nContent-Length: {}\r\n\r\n",
        BODY_MAX + 1
    );
    assert_eq!(call(p, &raw).status, 413);
    assert!(got.lock().unwrap().is_empty());
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for b in data {
        c ^= u32::from(*b);
        for _ in 0..8 {
            c = if c & 1 == 1 {
                (c >> 1) ^ 0xedb8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// A gzip file with one stored deflate block.
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut g = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff, 1];
    let n = data.len() as u16;
    g.extend_from_slice(&n.to_le_bytes());
    g.extend_from_slice(&(!n).to_le_bytes());
    g.extend_from_slice(data);
    g.extend_from_slice(&crc32(data).to_le_bytes());
    g.extend_from_slice(&(data.len() as u32).to_le_bytes());
    g
}

/// An upstream that sends gzip although identity was asked for: the headers the client gets match the bytes it gets.
#[test]
fn a_gzip_answer_never_comes_back_with_a_header_that_lies() {
    let plain = br#"{"hello":"world"}"#;
    let zipped = gzip(plain);
    let z = zipped.clone();
    let (up, _) = upstream(Box::new(move |s: &mut TcpStream| {
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            z.len()
        );
        let _ = s.write_all(&z);
    }));
    let r = relay(&up, SETTLE, None);
    let reply = call(r.port(), &messages(r.port(), "s1", "{}"));
    match reply.header("content-encoding") {
        Some(_) => assert_eq!(reply.body, zipped),
        None => assert_eq!(reply.body, plain),
    }
}

/// The usage headers go to the sink with the token's fingerprint, never the token.
#[test]
fn the_usage_headers_reach_the_sink() {
    let seen = Arc::new(Mutex::new(Vec::<Seen>::new()));
    let s2 = Arc::clone(&seen);
    let sink: Sink = Arc::new(move |s| s2.lock().unwrap().push(s));
    let (up, _) = upstream(ok_answer(
        "{}",
        "anthropic-ratelimit-unified-5h-utilization: 0.25\r\nanthropic-ratelimit-unified-7d-utilization: 1.0\r\n",
    ));
    let r = relay(&up, SETTLE, Some(sink));
    assert_eq!(call(r.port(), &messages(r.port(), "s1", "{}")).status, 200);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].fingerprint, "3a2d400d");
    assert_eq!(seen[0].percents(), (Some(25), Some(100)));
    assert!(seen[0].at_limit());
    let all = format!("{:?}", *seen);
    assert!(!all.contains("FAKE-A"), "the token is never handed on");
}

/// Two calls on one kept-alive connection both get their answers.
#[test]
fn a_kept_alive_connection_serves_call_after_call() {
    let (up, got) = upstream(ok_answer(r#"{"n":1}"#, ""));
    let r = relay(&up, SETTLE, None);
    let p = r.port();
    let mut s = TcpStream::connect(("127.0.0.1", p)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut br = BufReader::new(s.try_clone().unwrap());
    for _ in 0..2 {
        let raw = format!("GET /v1/models HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\n\r\n");
        s.write_all(raw.as_bytes()).unwrap();
        let reply = read_reply(&mut br);
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, br#"{"n":1}"#);
    }
    assert_eq!(got.lock().unwrap().len(), 2);
}

/// An upstream that cannot be reached is a 502 with an error body, not a hang.
#[test]
fn an_unreachable_upstream_is_a_502() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    drop(l);
    let r = relay(&dead, SETTLE, None);
    let reply = call(r.port(), &messages(r.port(), "s1", "{}"));
    assert_eq!(reply.status, 502);
}

// ---- review (2026-12-16): what a break-it pass found ----

fn chunked_head() -> Head {
    Head {
        method: "POST".into(),
        target: "/v1/messages".into(),
        headers: vec![("Transfer-Encoding".into(), "chunked".into())],
    }
}

/// A chunk size near `usize::MAX` after a first chunk is a 413, never an overflow (a panic in the connection's thread).
#[test]
fn a_huge_chunk_size_is_refused_not_overflowed() {
    let raw = b"1\r\nx\r\nffffffffffffffff\r\n";
    let mut r = BufReader::new(&raw[..]);
    assert!(matches!(read_body(&mut r, &chunked_head()), Body::TooBig));
    let raw = b"ffffffffffffffff\r\n";
    let mut r = BufReader::new(&raw[..]);
    assert!(matches!(read_body(&mut r, &chunked_head()), Body::TooBig));
}

/// Chunks that add up past the limit are refused too.
#[test]
fn chunks_past_the_limit_are_refused() {
    let raw = format!("{:x}\r\n", BODY_MAX + 1);
    let mut r = BufReader::new(raw.as_bytes());
    assert!(matches!(read_body(&mut r, &chunked_head()), Body::TooBig));
}

/// A size line, a trailer or a head line with no end is never read whole into memory.
#[test]
fn a_line_with_no_end_is_cut_at_the_heads_limit() {
    let long = vec![b'a'; HEAD_MAX * 4];
    let mut r = BufReader::new(&long[..]);
    assert!(matches!(read_body(&mut r, &chunked_head()), Body::Bad));
    let mut head = b"GET /".to_vec();
    head.extend(std::iter::repeat_n(b'a', HEAD_MAX * 4));
    let mut r = BufReader::new(&head[..]);
    assert!(matches!(read_head(&mut r), super::Got::Bad));
    let mut trailer = b"0\r\n".to_vec();
    trailer.extend(std::iter::repeat_n(b'a', HEAD_MAX * 4));
    let mut r = BufReader::new(&trailer[..]);
    assert!(matches!(read_body(&mut r, &chunked_head()), Body::Bad));
}

/// Through the socket: the overflowing chunk is answered 413 and nothing goes upstream.
#[test]
fn an_overflowing_chunk_is_a_413_on_the_wire() {
    let (up, got) = upstream(ok_answer("{}", ""));
    let r = relay(&up, SETTLE, None);
    let p = r.port();
    let raw = format!(
        "POST /v1/messages HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nx\r\nffffffffffffffff\r\n"
    );
    assert_eq!(call(p, &raw).status, 413);
    assert!(got.lock().unwrap().is_empty());
}

/// Rules 1663 and 1664: the relay runs on Windows only, and never over the person's own base URL or Claude folder.
#[test]
fn the_relay_never_runs_over_the_persons_own_base_url_or_folder() {
    use std::ffi::OsString;
    let none = |_: &str| None::<OsString>;
    assert_eq!(launch_allowed(true, &none), Ok(()));
    assert!(launch_allowed(false, &none).is_err());
    let base = |k: &str| (k == BASE_VAR).then(|| OsString::from("https://proxy.example"));
    assert!(launch_allowed(true, &base).is_err());
    let dir = |k: &str| (k == "CLAUDE_CONFIG_DIR").then(|| OsString::from("D:/claude"));
    assert!(launch_allowed(true, &dir).is_err());
    let empty = |k: &str| (k == "CLAUDE_CONFIG_DIR").then(OsString::new);
    assert_eq!(
        launch_allowed(true, &empty),
        Ok(()),
        "an empty folder is none"
    );
}

/// By hand only (ignored): a relay in front of the upstream `FLARE_RELAY_UPSTREAM` for `FLARE_RELAY_SECS` seconds, for
/// a run with the real `claude` against a fake server (`tools/live-switch-spike/relay_drive.py`). Its port goes to the
/// file `FLARE_RELAY_PORT_FILE`; the file `FLARE_RELAY_SWITCH_FILE` appearing is a switch; the 401s given so far are
/// written to `<port file>.refusals`. Settle time: `FLARE_RELAY_SETTLE_S`.
#[test]
#[ignore = "by hand: drives the real claude through the relay"]
fn by_hand_relay_for_the_real_claude() {
    let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} not set"));
    let settle = Duration::from_secs(var("FLARE_RELAY_SETTLE_S").parse().unwrap());
    let r = Relay::start(&var("FLARE_RELAY_UPSTREAM"), settle, None).unwrap();
    let port_file = var("FLARE_RELAY_PORT_FILE");
    std::fs::write(&port_file, r.port().to_string()).unwrap();
    let switch = var("FLARE_RELAY_SWITCH_FILE");
    let end =
        std::time::Instant::now() + Duration::from_secs(var("FLARE_RELAY_SECS").parse().unwrap());
    let mut switched = false;
    while std::time::Instant::now() < end {
        if !switched && std::path::Path::new(&switch).exists() {
            r.switched();
            switched = true;
        }
        std::fs::write(format!("{port_file}.refusals"), r.refusals().to_string()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
    }
}
