//! Timings of the control channel on a real Unix socket (macOS), in process, against a fake
//! dispatcher. Ignored: run them by hand in release, see docs/perf/2026-12-23-app-idle.md.
//!
//! `cargo test --release -p flare-ctl --test latency -- --ignored --nocapture --test-threads 1`
#![cfg(target_os = "macos")]

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use flare_ctl::{
    CallContext, Client, CtlError, Dispatcher, Grant, HelloParams, Method, Server, ServerConfig,
    connect, pipe_name,
};
use serde_json::{Value, json};

struct Echo;

impl Dispatcher for Echo {
    fn resolve_token(&self, _token: &str) -> Option<Grant> {
        None
    }
    fn resolve_tab_token(&self, tab_token: &str) -> Option<String> {
        (tab_token == "tok1").then(|| "t1".to_string())
    }
    fn call(&self, _ctx: &CallContext, m: Method, p: Value) -> Result<Value, CtlError> {
        Ok(json!({"method": m.name(), "echo": p}))
    }
}

const WAIT: Duration = Duration::from_secs(10);

fn start() -> (Server, String) {
    static N: AtomicU32 = AtomicU32::new(0);
    let me = flare_ctl::pipe::own_uid();
    flare_ctl::pipe::ensure_private_dir(&flare_ctl::pipe::socket_dir(), me).unwrap();
    let name = pipe_name(
        &format!(
            "flare-ctl-lat-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ),
        None,
    );
    let server = Server::start(&name, ServerConfig::default(), Arc::new(Echo)).unwrap();
    (server, name)
}

fn hello(name: &str) -> Client<flare_ctl::PipeEnd> {
    let mut c = connect(name, WAIT).unwrap();
    c.hello(
        &HelloParams {
            client: "lat".into(),
            version: "1".into(),
            token: None,
            tab_token: Some("tok1".into()),
            no_events: false,
        },
        WAIT,
    )
    .unwrap();
    c
}

fn report(what: &str, mut us: Vec<f64>) {
    us.sort_by(f64::total_cmp);
    let at = |q: f64| us[((us.len() - 1) as f64 * q) as usize];
    eprintln!(
        "{what}: n={} median={:.0} us p95={:.0} us max={:.0} us",
        us.len(),
        at(0.5),
        at(0.95),
        at(1.0)
    );
}

fn csw() -> i64 {
    // SAFETY: a zeroed rusage the call fills in.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: RUSAGE_SELF and a valid out-pointer.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    u.ru_nvcsw + u.ru_nivcsw
}

#[test]
#[ignore = "timing, run by hand"]
fn bench_warm_call_round_trip() {
    let (server, name) = start();
    let mut c = hello(&name);
    for _ in 0..20 {
        c.call(Method::PanelState, json!({}), WAIT).unwrap();
    }
    let mut us = Vec::new();
    for i in 0..300 {
        // An idle gap like a real client between calls, so the server's reader is in its nap.
        if i % 3 == 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
        let t = Instant::now();
        c.call(Method::PanelState, json!({}), WAIT).unwrap();
        us.push(t.elapsed().as_secs_f64() * 1e6);
    }
    report("warm call", us);
    server.stop();
}

#[test]
#[ignore = "timing, run by hand"]
fn bench_fresh_connect_hello_call() {
    let (server, name) = start();
    let mut us = Vec::new();
    for _ in 0..100 {
        let t = Instant::now();
        let mut c = hello(&name);
        c.call(Method::PanelState, json!({}), WAIT).unwrap();
        us.push(t.elapsed().as_secs_f64() * 1e6);
        drop(c);
    }
    report("connect+hello+call", us);
    server.stop();
}

#[test]
#[ignore = "timing, run by hand"]
fn bench_event_delivery() {
    let (server, name) = start();
    let mut c = hello(&name);
    let mut us = Vec::new();
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(30));
        let t = Instant::now();
        assert_eq!(server.publish("panel.changed", json!({}), Some("t1")), 1);
        c.wait_event(WAIT).unwrap().expect("an event");
        us.push(t.elapsed().as_secs_f64() * 1e6);
    }
    report("event publish->receive", us);
    server.stop();
}

#[test]
#[ignore = "timing, run by hand"]
fn bench_idle_context_switches() {
    let (server, name) = start();
    let clients: Vec<_> = (0..4).map(|_| hello(&name)).collect();
    std::thread::sleep(Duration::from_millis(200));
    let secs = 5u64;
    let waiters: Vec<_> = clients
        .into_iter()
        .map(|mut c| {
            std::thread::spawn(move || {
                // flare-mcp's watch loop: waiting for an event that does not come.
                let _ = c.wait_event(Duration::from_secs(secs + 1));
            })
        })
        .collect();
    std::thread::sleep(Duration::from_millis(100));
    let before = csw();
    std::thread::sleep(Duration::from_secs(secs));
    let after = csw();
    eprintln!(
        "idle, 4 clients + 4 server workers: {:.0} context switches/s",
        (after - before) as f64 / secs as f64
    );
    for w in waiters {
        w.join().unwrap();
    }
    server.stop();
}
