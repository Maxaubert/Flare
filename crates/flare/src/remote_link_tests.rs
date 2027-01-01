//! Tests of the viewer's link (remote sessions PR 3), against an in-process host that keeps a tab's output numbered as
//! the real one does (a ring with a start, `gap` when a viewer asks for what fell out of it). No ssh, no other machine.

use super::*;
use crate::remote_closes::{self, Closes};
use flare_ctl::remote::parse_intents;
use flare_term::remote_pty::{FolderFile, KeyFail};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
struct HostTab {
    /// Every byte the tab printed; the ring holds `out[start..]`.
    out: Vec<u8>,
    start: u64,
    typed: Vec<Intent>,
    sizes: Vec<(u64, u64)>,
}

#[derive(Default)]
struct HostState {
    tabs: HashMap<String, HostTab>,
    next: u32,
    calls: Vec<String>,
    attached: HashSet<(u64, String)>,
    /// Links made before this epoch are broken.
    epoch: u64,
    refuse: bool,
    /// How many opens are refused because the host still brings its saved tabs back.
    restoring: u32,
    closed: Vec<String>,
    /// The host's state word of each tab (remote sessions PR 4); None: an older host with no remote.status.
    states: Option<HashMap<String, String>>,
    /// A passing refusal of `remote.status` (the host's UI wait timed out, a rate refusal), while set.
    status_refusal: Option<&'static str>,
    /// The host's files a fetch may read, by the path a link names (remote sessions PR 6).
    files: HashMap<String, Vec<u8>>,
    /// The files put on the host, whole: (name kept, bytes).
    put: Vec<(String, Vec<u8>)>,
    /// A put being written: (name kept, bytes so far).
    putting: Option<(String, Vec<u8>)>,
    /// The links made (rule 1210: an attach not taken yet is tried again on the same link).
    connects: u32,
    /// The next this many attaches are answered `unavailable` (a new tab's shell still starting).
    attach_not_yet: u32,
    /// The next this many opens open their tab and then the link breaks before the answer reaches the viewer.
    lose_open_answers: u32,
    /// An older host: `remote.open` refuses `open_id` as an unknown field.
    no_open_id: bool,
    /// The tab each open id opened, and every open's params as sent.
    open_ids: HashMap<String, String>,
    opens: Vec<Value>,
    /// Rule 1213: every snapshot's params, an older host that refuses `styled`, the folders made by a put and an older
    /// host that refuses `folder` and `under`.
    snapshots: Vec<Value>,
    no_styled: bool,
    dirs: Vec<String>,
    no_folder: bool,
    /// Rule 1215: the files put with `exec` (where they went), and an older host that refuses `exec`.
    runnable: Vec<String>,
    no_exec: bool,
    /// Rule 1307: an older host with no `remote.find`, and the next this many finds answered `unavailable` (the host
    /// still restoring its tabs).
    no_find: bool,
    find_not_yet: u32,
    /// Rule 1317: an older host that knows no mouse intent, the mouse mode its snapshots name (None: an older host
    /// that names none), and when each `remote.input` came.
    no_mouse: bool,
    snapshot_mouse: Option<(&'static str, bool)>,
    /// Rule 2234: the snapshot is what a terminal shows of the output, with the screen it is on; an older host names
    /// no screen.
    real_screen: bool,
    no_alt_screen: bool,
    input_at: Vec<Instant>,
    /// Rule 1392: a shell that echoes each typed text this long after its `remote.input` (None: no echo), the echoes
    /// still to come, and what happened in order (`input`, `output`, `echo` for an output that carried bytes,
    /// `status`, `convo`).
    echo_after: Option<Duration>,
    echoes: Vec<(Instant, String, Vec<u8>)>,
    events: Vec<&'static str>,
    /// Rule 1392: the real host's rates (100 calls a second per link, 200 at once; 50 `remote.input` a second per
    /// tab), when set; how many calls they refused, and when every call came.
    rates: Option<HashMap<u64, flare_ctl::session::Bucket>>,
    input_rates: HashMap<String, flare_ctl::session::Bucket>,
    rate_limited: u32,
    call_at: Vec<Instant>,
    /// Rule 1392: what each call takes on the line, half before the host answers and half after (ssh's round trip).
    latency: Duration,
    /// Issue #233: the bytes a second the line carries of an answer's `data` (None: any), and the `max` of every
    /// `remote.output` that named one.
    line_speed: Option<u32>,
    output_maxes: Vec<u64>,
    /// Issue #233: the next this many `remote.output` calls each find a full piece (`OUTPUT_DEFAULT`) newly printed.
    full_pieces: u32,
    /// Rule 1581: the word `remote.compact` answers, or None for an older host that does not know it.
    compact_says: Option<&'static str>,
    /// Rule 2111: the question the last `remote.input` named, and a host whose tab no longer asks it.
    question: Option<Value>,
    question_gone: bool,
    /// Rule 1613: the host's Flare is paused: its serve process answers every call `unavailable`.
    paused: bool,
    /// Rule 1616: the system the host's hello names (None: an older host), and the agent its status names in every
    /// tab (None: claude).
    os: Option<Os>,
    agent: Option<&'static str>,
    /// The link breaks once under this call, before the host sees it.
    break_on: Option<Method>,
    /// The next `remote.input` calls are refused with these codes, one each, and type nothing.
    input_refusals: Vec<&'static str>,
    /// The host's grid when another viewer sized it: a mouse event below it is dropped, as the real host drops it.
    grid: Option<(u64, u64)>,
    /// The next `remote.resize` is refused.
    refuse_size: bool,
}

#[derive(Clone, Default)]
struct FakeHost(Arc<Mutex<HostState>>);

fn lk(h: &FakeHost) -> std::sync::MutexGuard<'_, HostState> {
    h.0.lock().unwrap()
}

fn no_tab() -> CtlError {
    CtlError::new(code::NO_TAB, "that tab is closed")
}

fn enc(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

impl FakeHost {
    fn answer(&self, conn: u64, m: Method, p: &Value) -> Result<Value, CtlError> {
        let mut st = lk(self);
        st.calls.push(m.name().to_string());
        let tab = p["tab"].as_str().unwrap_or_default().to_string();
        let now = Instant::now();
        st.call_at.push(now);
        if let Some(rates) = st.rates.as_mut() {
            let b = rates
                .entry(conn)
                .or_insert_with(|| flare_ctl::session::Bucket::new(100.0, 200.0, now));
            let link_ok = b.take(now);
            let input_ok = m != Method::RemoteInput
                || st
                    .input_rates
                    .entry(tab.clone())
                    .or_insert_with(|| flare_ctl::session::Bucket::new(50.0, 50.0, now))
                    .take(now);
            if !link_ok || !input_ok {
                st.rate_limited += 1;
                return Err(CtlError::new(code::RATE_LIMITED, "too many requests"));
            }
        }
        // The shell's echoes that are due are in its output before any read.
        let due: Vec<(String, Vec<u8>)> = {
            let (now_due, later): (Vec<_>, Vec<_>) =
                st.echoes.drain(..).partition(|(at, _, _)| *at <= now);
            st.echoes = later;
            now_due.into_iter().map(|(_, t, b)| (t, b)).collect()
        };
        for (t, b) in due {
            if let Some(ht) = st.tabs.get_mut(&t) {
                ht.out.extend_from_slice(&b);
            }
        }
        if m == Method::RemoteOutput && st.full_pieces > 0 {
            st.full_pieces -= 1;
            if let Some(t) = st.tabs.get_mut(&tab) {
                t.out.resize(t.out.len() + OUTPUT_DEFAULT, b'x');
            }
        }
        match m {
            Method::RemoteInput => st.events.push("input"),
            Method::RemoteStatus => st.events.push("status"),
            Method::RemoteConvo => st.events.push("convo"),
            Method::RemoteOutput => {
                st.output_maxes.extend(p["max"].as_u64());
                let since = p["since"].as_u64().unwrap_or(0) as usize;
                let more = st.tabs.get(&tab).is_some_and(|t| t.out.len() > since);
                st.events.push(if more { "echo" } else { "output" });
            }
            _ => {}
        }
        match m {
            Method::RemoteOpen => {
                st.opens.push(p.clone());
                if st.restoring > 0 {
                    st.restoring -= 1;
                    return Err(CtlError::new(
                        code::UNAVAILABLE,
                        crate::remote_silence::RESTORING,
                    ));
                }
                let open_id = p["open_id"].as_str().map(str::to_string);
                if open_id.is_some() && st.no_open_id {
                    return Err(CtlError::new(
                        code::BAD_PARAMS,
                        "open_id is not a field of remote.open",
                    ));
                }
                if let Some(t) = open_id.as_ref().and_then(|o| st.open_ids.get(o)) {
                    return Ok(json!({"tab": t}));
                }
                st.next += 1;
                let id = format!("h{}", st.next);
                st.tabs.insert(id.clone(), HostTab::default());
                if let Some(o) = open_id {
                    st.open_ids.insert(o, id.clone());
                }
                Ok(json!({"tab": id}))
            }
            Method::RemoteAttach => {
                if st.attach_not_yet > 0 {
                    st.attach_not_yet -= 1;
                    return Err(CtlError::new(
                        code::UNAVAILABLE,
                        "that tab's shell is not running",
                    ));
                }
                let seq = st.tabs.get(&tab).ok_or_else(no_tab)?.out.len();
                st.attached.insert((conn, tab.clone()));
                Ok(json!({"tab": tab, "cols": 80, "rows": 24, "seq": seq}))
            }
            Method::RemoteOutput => {
                if !st.attached.contains(&(conn, tab.clone())) {
                    return Err(no_tab());
                }
                let t = st.tabs.get(&tab).ok_or_else(no_tab)?;
                let since = p["since"].as_u64().unwrap_or(0);
                if since < t.start {
                    return Ok(json!({"from": t.start, "to": t.start, "data": "", "gap": true}));
                }
                let max = p["max"].as_u64().unwrap_or(256 * 1024) as usize;
                let from = (since as usize).min(t.out.len());
                let to = (from + max).min(t.out.len());
                Ok(json!({"from": from, "to": to, "data": enc(&t.out[from..to]), "gap": false}))
            }
            Method::RemoteSnapshot => {
                st.snapshots.push(p.clone());
                let styled = p.get("styled").is_some();
                if styled && st.no_styled {
                    return Err(CtlError::new(
                        code::BAD_PARAMS,
                        "styled is not a field of remote.snapshot",
                    ));
                }
                let t = st.tabs.get(&tab).ok_or_else(no_tab)?;
                let mut data = b"\x1b[H\x1b[2J\x1b[3J".to_vec();
                data.extend_from_slice(&t.out[t.start as usize..]);
                let mut v = json!({"seq": t.out.len(), "cols": 80, "rows": 24, "data": enc(&data)});
                if styled {
                    v["styled"] = json!(true);
                }
                if st.real_screen {
                    let e = terminal(&t.out);
                    let (line, col) = e.cursor();
                    let mut data = b"\x1b[H\x1b[2J\x1b[3J".to_vec();
                    data.extend_from_slice(rows_of(&e).join("\r\n").as_bytes());
                    data.extend(flare_term::remote_pty::snapshot_cursor(24, line, col));
                    v["data"] = json!(enc(&data));
                    if !st.no_alt_screen {
                        v["alt_screen"] = json!(e.mode().alt_screen);
                    }
                }
                if let Some((word, sgr)) = st.snapshot_mouse {
                    v["mouse"] = json!(word);
                    v["sgr_mouse"] = json!(sgr);
                }
                Ok(v)
            }
            Method::RemoteInput => {
                st.input_at.push(Instant::now());
                st.question = p.get("question").cloned();
                if st.question.is_some() && st.question_gone {
                    return Err(CtlError::new(code::NOT_FOUND, "no longer asked"));
                }
                if st.no_mouse
                    && p["intents"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|i| i.get("mouse").is_some()))
                {
                    // What an older host's `parse_intents` answers, and it types nothing of the call.
                    return Err(CtlError::new(code::BAD_PARAMS, "no intent is called mouse"));
                }
                if !st.input_refusals.is_empty() {
                    let c = st.input_refusals.remove(0);
                    return Err(CtlError::new(c, "not now"));
                }
                let intents = parse_intents(p.get("intents"))?;
                let grid = st.grid;
                let n = intents
                    .iter()
                    .filter(|i| match (i, grid) {
                        (Intent::Mouse(m), Some((_, rows))) => u64::from(m.row) < rows,
                        _ => true,
                    })
                    .count();
                if let Some(after) = st.echo_after {
                    let mut said = Vec::new();
                    for i in &intents {
                        match i {
                            Intent::Text(t) => said.extend_from_slice(t.as_bytes()),
                            Intent::Key(_) => said.push(b'*'),
                            _ => {}
                        }
                    }
                    if !said.is_empty() {
                        st.echoes.push((now + after, tab.clone(), said));
                    }
                }
                st.tabs
                    .get_mut(&tab)
                    .ok_or_else(no_tab)?
                    .typed
                    .extend(intents);
                Ok(json!({"typed": n}))
            }
            Method::RemoteResize => {
                if std::mem::take(&mut st.refuse_size) {
                    return Err(CtlError::new(code::UNAVAILABLE, "not now"));
                }
                let (c, r) = (p["cols"].as_u64().unwrap(), p["rows"].as_u64().unwrap());
                st.tabs.get_mut(&tab).ok_or_else(no_tab)?.sizes.push((c, r));
                if st.grid.is_some() {
                    st.grid = Some((c, r));
                }
                Ok(json!({"cols": c, "rows": r}))
            }
            Method::RemoteDetach => {
                st.attached.remove(&(conn, tab));
                Ok(json!({"detached": true}))
            }
            Method::RemoteClose => {
                st.tabs.remove(&tab).ok_or_else(no_tab)?;
                st.closed.push(tab);
                Ok(json!({"closed": true}))
            }
            Method::RemoteStatus => {
                if let Some(c) = st.status_refusal {
                    return Err(CtlError::new(c, "not now"));
                }
                let states = st
                    .states
                    .as_ref()
                    .ok_or_else(|| CtlError::new(code::UNKNOWN_METHOD, "an older host"))?;
                let tabs: Vec<Value> = states
                    .iter()
                    .map(|(t, s)| json!({"tab": t, "state": s, "kind": st.agent.unwrap_or("claude")}))
                    .collect();
                Ok(json!({"tabs": tabs, "seq": 1}))
            }
            Method::RemoteFetch => {
                st.tabs.get(&tab).ok_or_else(no_tab)?;
                let path = p["path"].as_str().unwrap_or_default();
                let data = st
                    .files
                    .get(path)
                    .ok_or_else(|| CtlError::new(code::NOT_FOUND, "no such file"))?;
                let chunk = p["chunk"].as_u64().unwrap_or(0) as usize;
                let chunks = flare_ctl::remote::chunks_of(data.len() as u64);
                let from = (chunk * FILE_CHUNK).min(data.len());
                let to = (from + FILE_CHUNK).min(data.len());
                let name = path.rsplit('/').next().unwrap_or(path);
                Ok(json!({
                    "tab": tab, "name": name, "size": data.len(), "chunk": chunk, "chunks": chunks,
                    "data": enc(&data[from..to]),
                }))
            }
            Method::RemotePut => {
                st.tabs.get(&tab).ok_or_else(no_tab)?;
                let under = p["under"].as_str().map(str::to_string);
                if (p.get("folder").is_some() || under.is_some()) && st.no_folder {
                    return Err(CtlError::new(
                        code::BAD_PARAMS,
                        "folder is not a field of remote.put",
                    ));
                }
                if p.get("exec").is_some() && st.no_exec {
                    return Err(CtlError::new(
                        code::BAD_PARAMS,
                        "exec is not a field of remote.put",
                    ));
                }
                let place = |n: &str| match &under {
                    Some(u) => format!("{u}/{n}"),
                    None => n.to_string(),
                };
                if p["folder"] == json!(true) {
                    let n = flare_ctl::remote::put_inner_name(p["name"].as_str().unwrap());
                    st.dirs.push(place(&n));
                    let host = format!("/tmp/up/{}", place(&n));
                    return Ok(
                        json!({"tab": tab, "name": n, "done": true, "host_path": host, "paste": format!("'{host}'")}),
                    );
                }
                let chunk = p["chunk"].as_u64().unwrap();
                let chunks = p["chunks"].as_u64().unwrap();
                let data = base64::engine::general_purpose::STANDARD
                    .decode(p["data"].as_str().unwrap())
                    .unwrap();
                let name = if chunk == 0 {
                    let raw = p["name"].as_str().unwrap();
                    let n = if under.is_some() {
                        flare_ctl::remote::put_inner_name(raw)
                    } else {
                        flare_ctl::remote::put_name(raw)
                    };
                    st.putting = Some((n.clone(), data));
                    n
                } else {
                    let (n, so_far) = st.putting.as_mut().expect("a put under way");
                    assert_eq!(p["name"].as_str(), Some(n.as_str()), "the kept name");
                    so_far.extend(data);
                    n.clone()
                };
                if chunk + 1 < chunks {
                    assert!(p.get("exec").is_none(), "exec rides on the last chunk only");
                    return Ok(json!({"tab": tab, "name": name, "done": false}));
                }
                let (n, bytes) = st.putting.take().unwrap();
                if p["exec"] == json!(true) {
                    st.runnable.push(place(&n));
                }
                st.put.push((place(&n), bytes));
                let host = format!("/tmp/up/{}", place(&name));
                Ok(
                    json!({"tab": tab, "name": name, "done": true, "host_path": host, "paste": format!("'{host}'")}),
                )
            }
            Method::RemoteFind => {
                if st.no_find {
                    return Err(CtlError::new(code::UNKNOWN_METHOD, "an older host"));
                }
                if st.find_not_yet > 0 {
                    st.find_not_yet -= 1;
                    return Err(CtlError::new(
                        code::UNAVAILABLE,
                        "this Flare is still restoring its tabs",
                    ));
                }
                let o = p["open_id"].as_str().unwrap_or_default();
                st.open_ids
                    .get(o)
                    .filter(|t| st.tabs.contains_key(*t))
                    .map(|t| json!({"tab": t}))
                    .ok_or_else(no_tab)
            }
            Method::RemoteCompact => {
                st.tabs.get(&tab).ok_or_else(no_tab)?;
                let word = st
                    .compact_says
                    .ok_or_else(|| CtlError::new(code::UNKNOWN_METHOD, "an older host"))?;
                Ok(json!({"tab": tab, "result": word}))
            }
            _ => Err(CtlError::new(code::FORBIDDEN, "not here")),
        }
    }

    /// The host's Flare starts again (rule 1307): every link breaks, nothing is followed, and each session comes back
    /// under a new tab id with its output and its open id.
    fn restart(&self) {
        let mut st = lk(self);
        let old: Vec<(String, HostTab)> = st.tabs.drain().collect();
        for (was, t) in old {
            st.next += 1;
            let id = format!("h{}", st.next);
            st.tabs.insert(id.clone(), t);
            for v in st.open_ids.values_mut() {
                if *v == was {
                    *v = id.clone();
                }
            }
        }
        st.attached.clear();
        st.epoch += 1;
    }

    fn print(&self, tab: &str, b: &[u8]) {
        lk(self).tabs.get_mut(tab).unwrap().out.extend_from_slice(b);
    }

    /// Every link breaks (ssh died, the network went).
    fn cut(&self) {
        lk(self).epoch += 1;
    }

    fn calls(&self, name: &str) -> usize {
        lk(self).calls.iter().filter(|c| *c == name).count()
    }

    fn typed(&self, tab: &str) -> Vec<Intent> {
        lk(self)
            .tabs
            .get(tab)
            .map(|t| t.typed.clone())
            .unwrap_or_default()
    }
}

struct FakeLink {
    host: FakeHost,
    conn: u64,
    epoch: u64,
}

impl Link for FakeLink {
    fn call(&mut self, m: Method, p: Value, t: Duration) -> Result<Value, LinkError> {
        let (epoch, latency, line_speed) = {
            let st = lk(&self.host);
            (st.epoch, st.latency, st.line_speed)
        };
        if epoch != self.epoch {
            return Err(LinkError::Down("the link broke".into()));
        }
        {
            let mut st = lk(&self.host);
            if st.break_on == Some(m) {
                st.break_on = None;
                st.epoch += 1;
                return Err(LinkError::Down("the link broke under the call".into()));
            }
        }
        if !latency.is_zero() {
            std::thread::sleep(latency / 2); // sync-ok: test code only, the line's way there
        }
        let answer = if lk(&self.host).paused {
            // Its serve process answers for a Flare that says nothing.
            Err(CtlError::new(
                code::UNAVAILABLE,
                "the running Flare did not take the bridge",
            ))
        } else {
            self.host.answer(self.conn, m, &p)
        };
        if !latency.is_zero() {
            std::thread::sleep(latency / 2); // sync-ok: test code only, the line's way back
        }
        if let (Some(speed), Ok(v)) = (line_speed, &answer) {
            let size = v["data"].as_str().map_or(0, str::len);
            let takes = Duration::from_secs_f64(size as f64 / f64::from(speed));
            std::thread::sleep(takes.min(t)); // sync-ok: test code only, the answer on a slow line
            if takes > t {
                return Err(LinkError::Down("the call took too long".into()));
            }
        }
        let mut st = lk(&self.host);
        if m == Method::RemoteOpen && answer.is_ok() && st.lose_open_answers > 0 {
            // The host opened the tab; the link broke before its answer came back.
            st.lose_open_answers -= 1;
            st.epoch += 1;
            return Err(LinkError::Down("the link broke under the open".into()));
        }
        answer.map_err(LinkError::Refused)
    }

    fn host_os(&self) -> Option<Os> {
        lk(&self.host).os
    }
}

struct FakeConnector {
    host: FakeHost,
    conns: AtomicU64,
}

impl Connector for FakeConnector {
    fn connect(&self, _machine: &str) -> Result<Box<dyn Link>, LinkError> {
        let (refuse, epoch) = {
            let mut st = lk(&self.host);
            st.connects += 1;
            (st.refuse, st.epoch)
        };
        if refuse {
            return Err(LinkError::Down("no route to host".into()));
        }
        Ok(Box::new(FakeLink {
            host: self.host.clone(),
            conn: self.conns.fetch_add(1, Ordering::SeqCst),
            epoch,
        }))
    }
}

fn fast() -> Timing {
    Timing {
        poll_min: Duration::from_millis(5),
        poll_max: Duration::from_millis(20),
        poll_fast: Duration::from_millis(1),
        fast_for: Duration::from_millis(20),
        backoff_min: Duration::from_millis(20),
        backoff_max: Duration::from_millis(80),
        call: Duration::from_secs(5),
        long_call: Duration::from_secs(5),
        end_call: Duration::from_secs(1),
        status_every: Duration::from_millis(10),
        attach_retry: Duration::from_millis(5),
        attach_patience: Duration::from_millis(200),
        typing_kept: Duration::from_secs(30),
        silence: crate::remote_silence::Times::default(),
    }
}

/// A remote tab's pty over the fake host, its output read into a buffer on a thread.
struct Rig {
    host: FakeHost,
    live: flare_term::remote_pty::RemoteLive,
    pty: Box<dyn PtyProcess>,
    seen: Arc<Mutex<Vec<u8>>>,
    writer: Box<dyn Write + Send>,
}

fn rig_with(host: FakeHost, host_tab: Option<&str>) -> Rig {
    rig_timed(host, host_tab, fast())
}

fn rig_timed(host: FakeHost, host_tab: Option<&str>, timing: Timing) -> Rig {
    rig_live(
        host,
        flare_term::remote_pty::RemoteLive::new(host_tab.map(str::to_string), 0, None),
        timing,
    )
}

fn rig_live(host: FakeHost, live: flare_term::remote_pty::RemoteLive, timing: Timing) -> Rig {
    rig_seen_on(host, live, timing, true)
}

/// A rig whose viewer is a PC (`pc`) or a Mac (rules 1616, 1971).
fn rig_seen_on(
    host: FakeHost,
    live: flare_term::remote_pty::RemoteLive,
    timing: Timing,
    pc: bool,
) -> Rig {
    rig_kept(host, live, timing, pc, None)
}

/// A rig whose closes are remembered in `closes` (rule 2078).
fn rig_kept(
    host: FakeHost,
    live: flare_term::remote_pty::RemoteLive,
    timing: Timing,
    pc: bool,
    closes: Option<Arc<Closes>>,
) -> Rig {
    let mut sp = RemoteSpawner::new(
        Arc::new(FakeConnector {
            host: host.clone(),
            conns: AtomicU64::new(1),
        }),
        timing,
    )
    .on_a_pc(pc);
    if let Some(c) = closes {
        sp = sp.with_closes(c);
    }
    let spec = SpawnSpec {
        exe: String::new(),
        args: Vec::new(),
        cwd: "/Users/max/proj".into(),
        env: Vec::new(),
        cols: 80,
        rows: 24,
        remote: Some(RemoteSpec {
            machine: "mac".into(),
            folder: "/Users/max/proj".into(),
            resume: None,
            past: None,
            live: live.clone(),
        }),
    };
    let mut pty = sp.spawn(&spec).unwrap();
    let mut reader = pty.take_reader().unwrap();
    let writer = pty.take_writer().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            s2.lock().unwrap().extend_from_slice(&buf[..n]);
        }
    });
    Rig {
        host,
        live,
        pty,
        seen,
        writer,
    }
}

fn rig() -> Rig {
    rig_with(FakeHost::default(), None)
}

fn wait_for(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5)); // sync-ok: test code only, never the app
    }
}

impl Rig {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    fn live_on(&self) {
        wait_for("the link", || self.live.link() == LinkState::Live);
    }
}

/// A new tab opens on the host, attaches with this tab's size, starts from the host's screen and then shows what the
/// host prints.
#[test]
fn a_new_remote_tab_opens_on_the_host_and_shows_its_output() {
    let r = rig();
    r.live_on();
    assert_eq!(r.live.host_tab().as_deref(), Some("h1"));
    assert_eq!(r.host.calls("remote.open"), 1);
    assert_eq!(r.host.calls("remote.snapshot"), 1);
    assert_eq!(lk(&r.host).tabs["h1"].sizes, vec![(80, 24)]);
    r.host.print("h1", b"PS C:\\> ");
    wait_for("the prompt", || r.text().contains("PS C:\\> "));
    let seq = r.live.seq();
    assert_eq!(seq, 8);
}

/// Rule 279: typing reaches the host as keys and text; a resize as the last size asked.
#[test]
fn typing_reaches_the_host_as_intents_and_sizes_as_the_last_one() {
    let mut r = rig();
    r.live_on();
    r.writer.write_all(b"echo hi").unwrap();
    r.writer.write_all(b"\r").unwrap();
    wait_for("the typing", || r.host.typed("h1").len() >= 2);
    assert_eq!(
        r.host.typed("h1"),
        vec![
            Intent::Text("echo hi".into()),
            Intent::Key(KeyIntent {
                key: "Enter".into(),
                code: "Enter".into(),
                ..KeyIntent::default()
            }),
        ]
    );
    r.pty.resize(100, 30).unwrap();
    wait_for("the size", || {
        lk(&r.host).tabs["h1"].sizes.last() == Some(&(100, 30))
    });
}

fn press(col: u16, row: u16) -> Intent {
    Intent::Mouse(MouseIntent {
        act: MouseAct::Press,
        button: Some(MouseBtn::Left),
        col,
        row,
        shift: false,
        alt: false,
        ctrl: false,
    })
}

fn release(col: u16, row: u16) -> Intent {
    let Intent::Mouse(mut m) = press(col, row) else {
        unreachable!()
    };
    m.act = MouseAct::Release;
    Intent::Mouse(m)
}

/// Rule 1317: a click the tab's terminal reports reaches the host as mouse intents, in order with the typing.
#[test]
fn a_click_reaches_the_host_as_mouse_intents_in_order_with_the_typing() {
    let mut r = rig();
    r.live_on();
    r.writer.write_all(b"\x1b[<0;5;3M\x1b[<0;5;3m").unwrap();
    r.writer.write_all(b"\r").unwrap();
    wait_for("the click", || r.host.typed("h1").len() >= 3);
    assert_eq!(
        r.host.typed("h1"),
        vec![
            press(4, 2),
            release(4, 2),
            Intent::Key(KeyIntent {
                key: "Enter".into(),
                code: "Enter".into(),
                ..KeyIntent::default()
            }),
        ]
    );
}

/// Rule 1317: an older host refuses a call with a mouse intent (and types nothing of it): the call goes again without
/// the mouse, so the keys in it still arrive, and the link sends no mouse intent after.
#[test]
fn an_older_host_without_mouse_intents_still_gets_the_keys_and_the_link_stays() {
    let host = FakeHost::default();
    lk(&host).no_mouse = true;
    let mut r = rig_with(host, None);
    r.live_on();
    r.writer.write_all(b"a\x1b[<0;5;3Mb").unwrap();
    wait_for("the keys", || r.host.typed("h1").len() >= 2);
    assert_eq!(
        r.host.typed("h1"),
        vec![Intent::Text("a".into()), Intent::Text("b".into())]
    );
    let calls = r.host.calls("remote.input");
    r.writer.write_all(b"\x1b[<0;5;3m").unwrap();
    r.writer.write_all(b"c").unwrap();
    wait_for("c", || r.host.typed("h1").len() >= 3);
    assert_eq!(
        r.host.calls("remote.input"),
        calls + 1,
        "no call with a mouse intent again"
    );
    assert_eq!(r.live.link(), LinkState::Live, "the link stays");
}

/// Rule 1317: a mouse event typed while the link is down is never kept; the keys are.
#[test]
fn a_click_while_the_link_is_down_is_never_sent_later() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() != LinkState::Live);
    r.writer.write_all(b"\x1b[<0;5;3Mx\x1b[<0;5;3m").unwrap();
    lk(&r.host).refuse = false;
    wait_for("x", || !r.host.typed("h1").is_empty());
    r.live_on();
    std::thread::sleep(Duration::from_millis(50)); // sync-ok: test code only, nothing more may come
    assert_eq!(r.host.typed("h1"), vec![Intent::Text("x".into())]);
}

/// A paste as the tab writes it.
fn framed(s: &str) -> String {
    format!("\x1b[200~{s}\x1b[201~")
}

/// Rule 224: words taken from the tab together with a size are not lost when the link breaks under the size.
#[test]
fn a_paste_taken_with_a_size_the_link_breaks_under_is_sent_after() {
    let host = FakeHost::default();
    let mut r = rig_with(host, None);
    r.live_on();
    // The worker is inside a call when both come, so it takes them together.
    lk(&r.host).latency = Duration::from_millis(120);
    let n = r.host.calls("remote.output");
    wait_for("a poll", || r.host.calls("remote.output") > n + 1);
    lk(&r.host).break_on = Some(Method::RemoteResize);
    r.pty.resize(100, 30).unwrap();
    r.writer.write_all(framed("blue").as_bytes()).unwrap();
    wait_for("the break", || lk(&r.host).break_on.is_none());
    lk(&r.host).latency = Duration::ZERO;
    wait_for("the paste", || !r.host.typed("h1").is_empty());
    assert_eq!(r.host.typed("h1"), vec![Intent::Paste("blue".into())]);
    assert!(r.live.take_unsent().is_empty(), "it was sent");
}

/// Rules 224 and 1210: the link breaks under the first call of a long take. What follows is the rest of that text and
/// its Enter: sent alone it would run half of it. None of it goes later, and the window is told of every paste.
#[test]
fn nothing_goes_after_the_call_the_link_broke_under_and_its_pastes_are_told() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).break_on = Some(Method::RemoteInput);
    let long = "x".repeat(MAX_INPUT_BYTES + 10);
    r.writer
        .write_all(format!("{}\r{}", framed(&long), framed("blue")).as_bytes())
        .unwrap();
    wait_for("the next link", || {
        lk(&r.host).connects == 2 && r.live.link() == LinkState::Live
    });
    r.writer.write_all(b"y").unwrap();
    let y = Intent::Text("y".into());
    wait_for("the next key", || r.host.typed("h1").contains(&y));
    assert_eq!(r.host.typed("h1"), vec![y]);
    assert_eq!(r.live.take_unsent().concat(), format!("{long}blue"));
}

/// Rule 1615 with rule 224: words taken together with the new drawing after a silence are kept when the link breaks
/// under that snapshot.
#[test]
fn a_paste_taken_with_a_redraw_the_link_breaks_under_is_sent_after() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).latency = Duration::from_millis(120);
    let n = r.host.calls("remote.output");
    wait_for("a poll", || r.host.calls("remote.output") > n + 1);
    lk(&r.host).break_on = Some(Method::RemoteSnapshot);
    r.live.want_redraw();
    r.writer.write_all(framed("blue").as_bytes()).unwrap();
    wait_for("the break", || lk(&r.host).break_on.is_none());
    lk(&r.host).latency = Duration::ZERO;
    wait_for("the paste", || !r.host.typed("h1").is_empty());
    assert_eq!(r.host.typed("h1"), vec![Intent::Paste("blue".into())]);
}

/// Rule 224: a host that asks for less haste typed nothing: the call goes again. Any other refusal is told to the
/// window with the pastes it cost, and never sent again: the host may have typed them after it stopped waiting.
#[test]
fn a_refused_paste_is_sent_again_or_told() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).input_refusals = vec![code::RATE_LIMITED];
    r.writer.write_all(framed("blue").as_bytes()).unwrap();
    wait_for("the paste", || !r.host.typed("h1").is_empty());
    assert_eq!(r.host.typed("h1"), vec![Intent::Paste("blue".into())]);
    assert!(r.live.take_unsent().is_empty());

    lk(&r.host).input_refusals = vec![code::UNAVAILABLE];
    r.writer.write_all(framed("red").as_bytes()).unwrap();
    let told = std::cell::RefCell::new(Vec::new());
    wait_for("the word of it", || {
        told.borrow_mut().extend(r.live.take_unsent());
        !told.borrow().is_empty()
    });
    assert_eq!(*told.borrow(), ["red"]);
    assert_eq!(r.host.typed("h1").len(), 1, "never twice");
}

/// A refused call is no different from a broken one for what comes after it: the rest of the text and its Enter stay.
#[test]
fn nothing_goes_after_a_refused_call_of_the_same_take() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).input_refusals = vec![code::UNAVAILABLE];
    let long = "x".repeat(MAX_INPUT_BYTES + 10);
    r.writer
        .write_all(format!("{}\r", framed(&long)).as_bytes())
        .unwrap();
    let told = std::cell::RefCell::new(String::new());
    wait_for("the word of it", || {
        told.borrow_mut().push_str(&r.live.take_unsent().concat());
        told.borrow().len() == long.len()
    });
    r.writer.write_all(b"y").unwrap();
    let y = Intent::Text("y".into());
    wait_for("the next key", || r.host.typed("h1").contains(&y));
    assert_eq!(r.host.typed("h1"), vec![y]);
}

/// Rule 224: a paste kept too long for a link that stays down is told to the window as soon as it is dropped.
#[test]
fn a_paste_kept_too_long_is_told_while_the_link_is_still_down() {
    let t = Timing {
        typing_kept: Duration::from_millis(100),
        // No second try of the link comes in this test, so only the wait itself can tell.
        backoff_min: Duration::from_secs(60),
        backoff_max: Duration::from_secs(60),
        ..fast()
    };
    let mut r = rig_timed(FakeHost::default(), None, t);
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() == LinkState::Down);
    r.writer.write_all(framed("blue").as_bytes()).unwrap();
    let told = std::cell::RefCell::new(Vec::new());
    wait_for("the word of it", || {
        told.borrow_mut().extend(r.live.take_unsent());
        !told.borrow().is_empty()
    });
    assert_eq!(*told.borrow(), ["blue"]);
    assert!(r.host.typed("h1").is_empty());
}

/// A host that refuses the size a dropped press sends keeps its link: a click never costs a reconnect.
#[test]
fn a_refused_size_after_a_dropped_press_keeps_the_link() {
    let mut r = rig();
    r.live_on();
    {
        let mut st = lk(&r.host);
        st.grid = Some((80, 10));
        st.refuse_size = true;
    }
    r.writer.write_all(b"\x1b[<0;5;20M").unwrap();
    wait_for("the size again", || !lk(&r.host).refuse_size);
    r.writer.write_all(framed("blue").as_bytes()).unwrap();
    let blue = Intent::Paste("blue".into());
    wait_for("the paste", || r.host.typed("h1").contains(&blue));
    assert_eq!(lk(&r.host).connects, 1, "the link never dropped");
}

/// Another viewer of the session gave the host's tab a smaller grid: the host drops a press below it without an error.
/// This tab's size goes again, so the next click lands. The press itself is never sent twice.
#[test]
fn a_press_the_host_dropped_sends_this_tabs_size_again() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).grid = Some((80, 10));
    let sizes = lk(&r.host).tabs["h1"].sizes.len();
    r.writer.write_all(b"\x1b[<0;5;20M\x1b[<0;5;20m").unwrap();
    wait_for("the size again", || {
        lk(&r.host).tabs["h1"].sizes.len() > sizes
    });
    assert_eq!(lk(&r.host).grid, Some((80, 24)));
    let typed = r.host.typed("h1").len();
    std::thread::sleep(Duration::from_millis(60)); // sync-ok: test code only, nothing more may come
    assert_eq!(r.host.typed("h1").len(), typed);
}

/// Rule 1317: a dragged mouse sends at most one motion call each `MOTION_GAP`, and the pointer's last place always
/// arrives; the press and release around it go at once.
#[test]
fn a_dragged_mouse_is_paced_and_its_last_place_arrives() {
    let mut r = rig();
    r.live_on();
    r.writer.write_all(b"\x1b[<0;1;1M").unwrap();
    let start = Instant::now();
    let mut x = 1;
    while start.elapsed() < Duration::from_millis(400) {
        x += 1;
        r.writer
            .write_all(format!("\x1b[<32;{};1M", x % 900 + 1).as_bytes())
            .unwrap();
        std::thread::sleep(Duration::from_millis(1)); // sync-ok: test code only, a mouse moving
    }
    let last = (x % 900) as u16;
    wait_for("the last place", || {
        r.host
            .typed("h1")
            .iter()
            .any(|i| matches!(i, Intent::Mouse(m) if m.act == MouseAct::Motion && m.col == last))
    });
    r.writer.write_all(b"\x1b[<0;1;1m").unwrap();
    wait_for("the release", || {
        r.host
            .typed("h1")
            .last()
            .is_some_and(|i| matches!(i, Intent::Mouse(m) if m.act == MouseAct::Release))
    });
    let typed = r.host.typed("h1");
    let motions = typed
        .iter()
        .filter(|i| matches!(i, Intent::Mouse(m) if m.act == MouseAct::Motion))
        .count();
    // 400 ms of motion at one call each 40 ms: about 10, never hundreds.
    assert!(motions <= 16, "{motions} motions crossed");
    let at = lk(&r.host).input_at.clone();
    let quick = at
        .windows(2)
        .filter(|w| w[1].saturating_duration_since(w[0]) < MOTION_GAP / 2)
        .count();
    // The press, the first motion and the release go at once; motion alone never comes closer than the gap.
    assert!(quick <= 3, "{quick} calls came closer than the gap");
}

/// Rule 1317: the mouse mode a snapshot names is set on this tab's terminal after the text; an older host names none
/// and nothing is set.
#[test]
fn a_snapshots_mouse_mode_reaches_the_tabs_terminal() {
    let host = FakeHost::default();
    lk(&host).snapshot_mouse = Some(("drag", true));
    let r = rig_with(host, None);
    r.live_on();
    wait_for("the modes", || r.text().contains("\x1b[?1002h\x1b[?1006h"));
    let older = rig();
    older.live_on();
    assert!(!older.text().contains("\x1b[?100"), "{:?}", older.text());
}

/// A terminal of the rig's size that was fed `out`, and its history and screen as text.
fn terminal(out: &[u8]) -> flare_term::emulator::Emulator {
    let mut e = flare_term::emulator::Emulator::new(80, 24);
    e.feed(out);
    e
}

fn rows_of(e: &flare_term::emulator::Emulator) -> Vec<String> {
    (-(e.history_size() as i32)..24)
        .map(|l| e.row_text(l))
        .collect()
}

/// Claude drawn on the alternate screen, over a shell that had printed something before it.
const CLAUDE_UP: &[u8] =
    b"PS> dir\r\nnotes\r\nPS> claude\r\n\x1b[?1049h\x1b[2J\x1b[HClaude\x1b[23;1H> /quit";

/// Claude gone, and the shell's next prompt: a repaint at an absolute place, as PSReadLine draws it.
const CLAUDE_GONE: &[u8] = b"\x1b[?1049lPS> \x1b[4;1HPS> ";

/// A rig that attached while Claude was on the host's alternate screen.
fn attached_to_claude(older: bool) -> Rig {
    let host = FakeHost::default();
    {
        let mut st = lk(&host);
        st.real_screen = true;
        st.no_alt_screen = older;
        st.tabs.insert(
            "h9".into(),
            HostTab {
                out: CLAUDE_UP.to_vec(),
                ..HostTab::default()
            },
        );
    }
    let r = rig_with(host, Some("h9"));
    wait_for("the screen", || r.text().contains("/quit"));
    r
}

fn shows_the_hosts_screen(r: &Rig, tab: &str) -> bool {
    let host = terminal(&lk(&r.host).tabs[tab].out);
    let here = terminal(r.text().as_bytes());
    rows_of(&here) == rows_of(&host)
        && here.cursor() == host.cursor()
        && here.mode().alt_screen == host.mode().alt_screen
}

/// Rule 2234 (issue #566): a tab that attached while Claude ran shows the shell's screen once Claude quits, and
/// nothing of Claude; also when the host is older and does not say which screen it read.
#[test]
fn claude_quits_in_a_tab_that_attached_while_it_ran() {
    for older in [false, true] {
        let r = attached_to_claude(older);
        assert_eq!(terminal(r.text().as_bytes()).mode().alt_screen, !older);
        r.host.print("h9", CLAUDE_GONE);
        wait_for("the host's screen", || shows_the_hosts_screen(&r, "h9"));
        assert!(
            !rows_of(&terminal(r.text().as_bytes()))
                .join("\n")
                .contains("Claude")
        );
        assert_eq!(r.host.calls("remote.snapshot"), 2, "older: {older}");
    }
}

/// Rule 2234: the switch back cut in two by the polls is heard too.
#[test]
fn a_switch_back_cut_in_two_is_heard() {
    let r = attached_to_claude(false);
    r.host.print("h9", &CLAUDE_GONE[..5]);
    wait_for("the first half", || r.text().ends_with("\x1b[?10"));
    r.host.print("h9", &CLAUDE_GONE[5..]);
    wait_for("the host's screen", || shows_the_hosts_screen(&r, "h9"));
}

/// Rule 2234: a program this tab saw start leaves with no snapshot, so the tab keeps its own history.
#[test]
fn a_program_the_tab_saw_start_leaves_with_no_snapshot() {
    let host = FakeHost::default();
    lk(&host).real_screen = true;
    let r = rig_with(host, None);
    r.live_on();
    r.host.print("h1", CLAUDE_UP);
    r.host.print("h1", CLAUDE_GONE);
    r.host.print("h1", b"end");
    wait_for("the end", || r.text().contains("end"));
    std::thread::sleep(Duration::from_millis(100));
    assert!(shows_the_hosts_screen(&r, "h1"));
    assert_eq!(r.host.calls("remote.snapshot"), 1);
}

/// Rule 2234: Claude quit while the link was down: what is caught up on brings the host's screen back too, and a
/// snapshot after a gap leaves the alternate screen by itself.
#[test]
fn claude_quits_while_the_link_is_down() {
    for gap in [false, true] {
        let r = attached_to_claude(false);
        lk(&r.host).refuse = true;
        r.host.cut();
        wait_for("the link down", || r.live.link() != LinkState::Live);
        r.host.print("h9", CLAUDE_GONE);
        {
            let mut st = lk(&r.host);
            if gap {
                let t = st.tabs.get_mut("h9").unwrap();
                t.start = t.out.len() as u64 - 2;
            }
            st.refuse = false;
        }
        wait_for("the host's screen", || shows_the_hosts_screen(&r, "h9"));
        assert_eq!(r.host.calls("remote.snapshot"), 2, "gap: {gap}");
    }
}

/// Rule 1616: a tab of a Mac that runs `agent`, shown on a PC, its host's status in.
fn mac_tab(os: Option<Os>, agent: &'static str) -> Rig {
    let host = FakeHost::default();
    {
        let mut st = lk(&host);
        st.os = os;
        st.agent = Some(agent);
        st.states = Some(HashMap::from([("h1".into(), "idle".into())]));
    }
    let r = rig_with(host, None);
    r.live_on();
    wait_for("the status", || r.live.take_status().is_some());
    r
}

/// The wheel reports the host was given in `h1`, up above zero.
fn wheel_reports(r: &Rig) -> i32 {
    let typed = r.host.typed("h1");
    let of = |act| {
        typed
            .iter()
            .filter(|i| matches!(i, Intent::Mouse(m) if m.act == act && (m.col, m.row) == (4, 2)))
            .count() as i32
    };
    of(MouseAct::WheelUp) - of(MouseAct::WheelDown)
}

/// Rule 1616: Claude on a Mac scrolls a row a wheel report, where one on this PC scrolls three rows a notch: a slow
/// notch on a remote tab is three reports there, in one call.
#[test]
fn a_notch_over_a_macs_claude_is_three_reports_in_one_call() {
    let mut r = mac_tab(Some(Os::Mac), "claude");
    r.writer.write_all(b"\x1b[<64;5;3M").unwrap();
    wait_for("the reports", || wheel_reports(&r) == 3);
    assert_eq!(r.host.calls("remote.input"), 1);
    std::thread::sleep(Duration::from_millis(150)); // sync-ok: test code only, the wheel at rest
    r.writer.write_all(b"\x1b[<65;5;3M").unwrap();
    wait_for("the way back", || wheel_reports(&r) == 0);
    assert_eq!(r.host.calls("remote.input"), 2);
}

/// Rule 1616: a fast spin crosses in calls far enough apart that the Mac never takes two for one, and a key after it
/// waits for none of them: what is owed goes before the key, nothing after.
#[test]
fn a_fast_spin_crosses_in_spaced_calls_and_a_key_after_it_comes_last() {
    let mut r = mac_tab(Some(Os::Mac), "claude");
    for _ in 0..20 {
        r.writer.write_all(b"\x1b[<64;5;3M").unwrap();
        std::thread::sleep(Duration::from_millis(10)); // sync-ok: test code only, a wheel turning
    }
    let at = lk(&r.host).input_at.clone();
    assert!(at.len() >= 2, "{} calls", at.len());
    // Measured on the Mac: bursts 35 ms apart chain, 38 ms apart do not.
    assert!(
        at.windows(2)
            .all(|w| w[1].saturating_duration_since(w[0]) >= Duration::from_millis(38)),
        "two calls came too close"
    );
    r.writer.write_all(b"\x1b[<64;5;3M").unwrap();
    r.writer.write_all(b"a").unwrap();
    wait_for("the key", || {
        r.host.typed("h1").contains(&Intent::Text("a".into()))
    });
    std::thread::sleep(Duration::from_millis(100)); // sync-ok: test code only, nothing more may come
    let typed = r.host.typed("h1");
    assert_eq!(typed.last(), Some(&Intent::Text("a".into())));
    assert!(wheel_reports(&r) > 21, "{typed:?}");
}

/// Rule 1616: any other program, a PC host and a host that does not say its system get one report a notch, as before;
/// so does an older host without `remote.status`, and one that knows no mouse intent still gets the keys.
#[test]
fn any_other_tabs_notch_stays_one_report() {
    let older = || {
        let host = FakeHost::default();
        lk(&host).os = Some(Os::Mac);
        let r = rig_with(host, None);
        r.live_on();
        r
    };
    for mut r in [
        mac_tab(Some(Os::Mac), "codex"),
        mac_tab(Some(Os::Pc), "claude"),
        mac_tab(None, "claude"),
        older(),
    ] {
        r.writer.write_all(b"\x1b[<64;5;3M\x1b[<64;5;3M").unwrap();
        r.writer.write_all(b"a").unwrap();
        wait_for("the key", || {
            r.host.typed("h1").contains(&Intent::Text("a".into()))
        });
        assert_eq!(wheel_reports(&r), 2);
    }
    let mut r = mac_tab(Some(Os::Mac), "claude");
    lk(&r.host).no_mouse = true;
    r.writer.write_all(b"\x1b[<64;5;3M").unwrap();
    wait_for("the refused call", || r.host.calls("remote.input") == 1);
    r.writer.write_all(b"\x1b[<64;5;3M").unwrap();
    r.writer.write_all(b"a").unwrap();
    wait_for("the key", || !r.host.typed("h1").is_empty());
    assert_eq!(r.host.typed("h1"), vec![Intent::Text("a".into())]);
    assert_eq!(r.live.link(), LinkState::Live);
}

/// Rule 1971: a tab of a PC that runs `agent`, shown on a Mac, its host's status in.
fn pc_tab_on_a_mac(os: Option<Os>, agent: &'static str) -> Rig {
    let host = FakeHost::default();
    {
        let mut st = lk(&host);
        st.os = os;
        st.agent = Some(agent);
        st.states = Some(HashMap::from([("h1".into(), "idle".into())]));
    }
    let r = rig_seen_on(
        host,
        flare_term::remote_pty::RemoteLive::new(None, 0, None),
        fast(),
        false,
    );
    r.live_on();
    wait_for("the status", || r.live.take_status().is_some());
    r
}

/// Rule 1971: Claude on a PC scrolls three rows a notch, where one on this Mac scrolls a row a wheel report: three
/// slow reports on a remote tab are one notch there, and a lone one goes nowhere.
#[test]
fn three_slow_reports_over_a_pcs_claude_are_one_notch_there() {
    let mut r = pc_tab_on_a_mac(Some(Os::Pc), "claude");
    for _ in 0..3 {
        r.writer.write_all(b"\x1b[<64;5;3M").unwrap();
        std::thread::sleep(Duration::from_millis(60)); // sync-ok: test code only, slow reports
    }
    wait_for("the notch", || wheel_reports(&r) == 1);
    assert_eq!(r.host.calls("remote.input"), 1);
    r.writer.write_all(b"\x1b[<65;5;3M").unwrap();
    r.writer.write_all(b"a").unwrap();
    wait_for("the key", || {
        r.host.typed("h1").contains(&Intent::Text("a".into()))
    });
    assert_eq!(
        wheel_reports(&r),
        1,
        "a row no notch gives is dropped at a key"
    );
}

/// Rule 1971: a Mac over any other program, a Mac host or a host that does not say its system sends one report a
/// report, as before.
#[test]
fn a_macs_reports_over_anything_else_stay_one_each() {
    for mut r in [
        pc_tab_on_a_mac(Some(Os::Pc), "codex"),
        pc_tab_on_a_mac(Some(Os::Mac), "claude"),
        pc_tab_on_a_mac(None, "claude"),
    ] {
        r.writer.write_all(b"\x1b[<64;5;3M\x1b[<64;5;3M").unwrap();
        r.writer.write_all(b"a").unwrap();
        wait_for("the key", || {
            r.host.typed("h1").contains(&Intent::Text("a".into()))
        });
        assert_eq!(wheel_reports(&r), 2);
    }
}

/// Rule 279 (amended by 1317): a mouse intent over a cell the host would refuse is left out of the call, which keeps
/// the typing around it.
#[test]
fn a_mouse_intent_past_the_limits_is_left_out_of_the_call() {
    use flare_term::handle::{RemoteMouse, RemoteMouseAct};
    let far = RemoteIntent::Mouse(RemoteMouse {
        act: RemoteMouseAct::Press,
        button: Some(flare_term::mouse_report::MouseButton::Left),
        col: flare_ctl::remote::MAX_COLS,
        row: 0,
        mods: Default::default(),
    });
    let batches = input_batches(&[RemoteIntent::Text("a".into()), far]);
    assert_eq!(batches, vec![vec![Intent::Text("a".into())]]);
}

/// Rule 288 and the reconnect: the link breaks, the host prints meanwhile, the tab attaches again and goes on from
/// the number it read: every byte once, no snapshot (the number is still in the ring).
#[test]
fn a_reconnect_goes_on_from_the_number_read_with_no_byte_twice() {
    let r = rig();
    r.live_on();
    r.host.print("h1", b"one\r\n");
    wait_for("one", || r.text().contains("one"));
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() != LinkState::Live);
    r.host.print("h1", b"two\r\n");
    lk(&r.host).refuse = false;
    wait_for("two", || r.text().contains("two"));
    r.host.print("h1", b"three\r\n");
    wait_for("three", || r.text().contains("three"));
    let t = r.text();
    for w in ["one", "two", "three"] {
        assert_eq!(t.matches(w).count(), 1, "{w} in {t:?}");
    }
    assert_eq!(r.host.calls("remote.attach"), 2);
    assert_eq!(
        r.host.calls("remote.snapshot"),
        1,
        "no snapshot on a reconnect in the ring"
    );
    assert!(
        lk(&r.host).tabs.contains_key("h1"),
        "the host session lives on"
    );
}

/// The number fell out of the host's ring while the link was down: the tab starts again from a snapshot.
#[test]
fn a_gap_after_a_reconnect_takes_a_snapshot() {
    let r = rig();
    r.live_on();
    r.host.print("h1", b"old\r\n");
    wait_for("old", || r.text().contains("old"));
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() != LinkState::Live);
    {
        let mut st = lk(&r.host);
        let t = st.tabs.get_mut("h1").unwrap();
        t.out.extend_from_slice(b"lost\r\nkept\r\n");
        t.start = t.out.len() as u64 - 6;
        st.refuse = false;
    }
    wait_for("kept", || r.text().contains("kept"));
    assert!(!r.text().contains("lost"));
    assert_eq!(r.host.calls("remote.snapshot"), 2);
}

/// Rule 289: what a reconnect catches up on is replayed without the agent's signals; live output keeps them.
#[test]
fn a_catch_up_carries_no_agent_signal_and_live_output_does() {
    let r = rig();
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() != LinkState::Live);
    r.host.print(
        "h1",
        b"a\x1b]777;flare-agent;state=done\x07b\x1b]0;title\x07",
    );
    lk(&r.host).refuse = false;
    wait_for("the catch-up", || r.text().contains("title"));
    assert!(!r.text().contains("777"), "{:?}", r.text());
    assert!(r.text().contains("ab\x1b]0;title\x07"));
    r.host
        .print("h1", b"\x1b]777;flare-agent;state=working\x07");
    wait_for("the live signal", || r.text().contains("state=working"));
}

/// Issue #233: a line too slow for 1 MB in one call still catches up after a reconnect, in pieces that fit. Every byte
/// comes once and in order over the one new link; before, the call timed out and the link was made again for ever.
#[test]
fn a_slow_link_catches_up_in_pieces_and_never_loops() {
    let timing = Timing {
        call: Duration::from_millis(250),
        ..fast()
    };
    let r = rig_timed(FakeHost::default(), None, timing);
    r.live_on();
    let printed: String = (0..70_000).map(|i| format!("line {i:07}\r\n")).collect();
    assert!(printed.len() > 900_000);
    {
        // The break, the output and the slow line in one step, so the output is the next link's to catch up on.
        let mut st = lk(&r.host);
        st.epoch += 1;
        // As base64, 256 KB takes about 0.1 s and the whole about 0.37 s.
        st.line_speed = Some(3_500_000);
        let t = st.tabs.get_mut("h1").unwrap();
        t.out.extend_from_slice(printed.as_bytes());
    }
    wait_for("the whole catch-up", || {
        r.seen.lock().unwrap().ends_with(b"line 0069999\r\n")
    });
    let text = r.text();
    assert!(
        text.ends_with(&printed),
        "a byte is missing or out of order"
    );
    assert_eq!(text.matches("line 0000000").count(), 1);
    assert_eq!(lk(&r.host).connects, 2, "one new link");
    assert_eq!(r.host.calls("remote.snapshot"), 1, "no new snapshot");
}

/// Issue #233: a catch-up asks for no more in one call than a live poll gets.
#[test]
fn a_catch_up_asks_for_no_more_than_a_live_poll() {
    let r = rig();
    r.live_on();
    r.host.cut();
    wait_for("the new link", || {
        !lk(&r.host).output_maxes.is_empty() && r.live.link() == LinkState::Live
    });
    let maxes = lk(&r.host).output_maxes.clone();
    assert!(
        maxes.iter().all(|m| *m <= OUTPUT_DEFAULT as u64),
        "{maxes:?}"
    );
}

/// Issue #233: a host that prints a full piece or more during every call never holds the tab in its catch-up: after as
/// many pieces as the host's ring holds, the typing kept meanwhile is sent and the tab is live.
#[test]
fn a_host_that_never_stops_printing_ends_the_catch_up_after_the_ring() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() != LinkState::Live);
    r.writer.write_all(b"kept").unwrap();
    {
        let mut st = lk(&r.host);
        st.events.clear();
        // More than the 16 pieces of the ring, and an end, so the test's output stays small.
        st.full_pieces = 20;
        st.refuse = false;
    }
    let typed = |r: &Rig| -> String {
        r.host
            .typed("h1")
            .into_iter()
            .filter_map(|i| match i {
                Intent::Text(t) => Some(t),
                _ => None,
            })
            .collect()
    };
    wait_for("the kept typing", || typed(&r) == "kept");
    let pieces = lk(&r.host)
        .events
        .iter()
        .take_while(|e| **e != "input")
        .filter(|e| **e == "echo")
        .count();
    assert_eq!(pieces, 16, "4 MB in pieces of 256 KB, then the typing");
    r.live_on();
    r.writer.write_all(b" live").unwrap();
    wait_for("the live typing", || typed(&r) == "kept live");
    assert_eq!(r.host.calls("remote.snapshot"), 1, "no new snapshot");
}

/// Issue #233: a tab closed during a long catch-up tells the host after the piece on the line, not after all of them.
#[test]
fn a_close_during_a_slow_catch_up_reaches_the_host_before_the_rest() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() != LinkState::Live);
    let before = r.host.calls("remote.output");
    {
        let mut st = lk(&r.host);
        let t = st.tabs.get_mut("h1").unwrap();
        t.out.resize(t.out.len() + 10 * OUTPUT_DEFAULT, b'x');
        st.latency = Duration::from_millis(100);
        st.refuse = false;
    }
    wait_for("the first piece", || r.host.calls("remote.output") > before);
    r.pty.kill();
    wait_for("the close", || r.host.calls("remote.close") == 1);
    assert_eq!(lk(&r.host).closed, vec!["h1".to_string()]);
    let pieces = r.host.calls("remote.output") - before;
    assert!(pieces < 10, "{pieces} pieces were read before the close");
}

/// Issue #233: a round trip of 300 ms (a relay, a jump host) keeps the typing in order and the link up.
#[test]
fn a_slow_round_trip_keeps_typing_in_order_on_one_link() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).latency = Duration::from_millis(300);
    let typed = |r: &Rig| -> String {
        r.host
            .typed("h1")
            .into_iter()
            .map(|i| match i {
                Intent::Text(t) => t,
                other => panic!("only text was typed, got {other:?}"),
            })
            .collect()
    };
    let mut want = String::new();
    // The second and third part are typed while the calls of the one before are still on the line.
    for part in ["abc", "def", "ghi"] {
        for c in part.chars() {
            r.writer.write_all(c.to_string().as_bytes()).unwrap();
            want.push(c);
        }
        wait_for("the typing", || typed(&r) == want);
    }
    assert_eq!(lk(&r.host).connects, 1, "the link never dropped");
    assert_eq!(r.live.link(), LinkState::Live);
}

/// Rule 288: a restored tab attaches to its host tab (no new one is opened) and starts from a snapshot, since this
/// machine's screen is empty after the restart.
#[test]
fn a_restored_tab_attaches_to_its_host_tab_and_opens_none() {
    let host = FakeHost::default();
    lk(&host).tabs.insert(
        "h7".into(),
        HostTab {
            out: b"before the restart\r\n".to_vec(),
            ..HostTab::default()
        },
    );
    let r = rig_with(host, Some("h7"));
    r.live_on();
    wait_for("the screen", || r.text().contains("before the restart"));
    assert_eq!(r.host.calls("remote.open"), 0);
    assert_eq!(r.host.calls("remote.snapshot"), 1);
}

/// The host's tab is gone (closed there, or the host started again): the tab ends as a shell that exits.
#[test]
fn a_host_tab_that_is_gone_ends_the_tab() {
    let mut r = rig_with(FakeHost::default(), Some("h404"));
    let (tx, rx) = std::sync::mpsc::channel();
    r.pty.on_exit(Box::new(move |c| {
        let _ = tx.send(c);
    }));
    assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok()); // sync-ok: test code only, never the app
    wait_for("the end", || r.live.link() == LinkState::Ended);
    // A tab saved before the open id (rule 1307) has nothing to find its session by: no find is asked.
    assert_eq!(r.host.calls("remote.find"), 0);
    assert!(!r.text().contains("was ended"), "{:?}", r.text());
}

/// Closing the tab closes the host session; the quit only detaches and the session lives on.
#[test]
fn a_close_ends_the_host_session_and_a_leave_only_detaches() {
    let mut r = rig();
    r.live_on();
    r.pty.kill();
    wait_for("the close", || r.host.calls("remote.close") == 1);
    assert_eq!(lk(&r.host).closed, vec!["h1".to_string()]);

    let mut r = rig();
    r.live_on();
    r.pty.leave();
    wait_for("the detach", || r.host.calls("remote.detach") == 1);
    assert!(
        lk(&r.host).tabs.contains_key("h1"),
        "the host session lives on"
    );
    assert_eq!(r.host.calls("remote.close"), 0);
}

/// Rule 28: a dead link never holds a close: the pty ends at once, and the close is still taken to the host when it
/// answers again.
#[test]
fn a_dead_link_never_holds_a_close() {
    let host = FakeHost::default();
    lk(&host).tabs.insert("h3".into(), HostTab::default());
    lk(&host).refuse = true;
    let mut r = rig_with(host, Some("h3"));
    wait_for("the first try", || r.live.link() == LinkState::Down);
    let t = Instant::now();
    r.pty.kill();
    assert!(t.elapsed() < Duration::from_millis(100));
    assert!(r.pty.exit_code().is_some());
    wait_for("the worker's end", || r.live.link() == LinkState::Ended);
    assert!(lk(&r.host).closed.is_empty(), "the host never answered");

    // Closed while the link is down and the host answers again: the close still reaches it.
    let mut r = rig();
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() == LinkState::Down);
    lk(&r.host).refuse = false;
    r.pty.kill();
    wait_for("the close", || !lk(&r.host).closed.is_empty());
    assert_eq!(lk(&r.host).closed, vec!["h1".to_string()]);
}

#[test]
fn the_back_off_doubles_from_one_second_to_thirty() {
    let max = Duration::from_secs(30);
    let mut d = Timing::default().backoff_min;
    let mut seen = vec![d.as_secs()];
    for _ in 0..7 {
        d = next_backoff(d, max);
        seen.push(d.as_secs());
    }
    assert_eq!(seen, vec![1, 2, 4, 8, 16, 30, 30, 30]);
}

/// A paste larger than one call goes in calls the host takes, in order, and nothing is lost.
#[test]
fn a_big_paste_goes_in_calls_within_the_caps() {
    let big = "x".repeat(200 * 1024) + "é";
    let typed = vec![
        RemoteIntent::Text("a".into()),
        RemoteIntent::Paste(big.clone()),
    ];
    let batches = input_batches(&typed);
    assert!(batches.len() > 1);
    let mut back = String::new();
    for b in &batches {
        let parsed = parse_intents(Some(&intents_json(b))).expect("the host takes each call");
        for i in parsed {
            if let Intent::Paste(p) = i {
                back.push_str(&p);
            }
        }
    }
    assert_eq!(back, big);
}

/// Rules 290 and R-new-24's base: the host and the user are argv items of their own, the remote command is quoted for
/// the host's shell, and nothing that could be read as an option or a second command gets through.
#[test]
fn the_ssh_command_is_argv_items_quoted_for_the_hosts_shell() {
    let m = |kind, ssh: &str, user: Option<&str>, flare: &str| Machine {
        id: "m".into(),
        name: "M".into(),
        kind,
        ssh: ssh.into(),
        user: user.map(str::to_string),
        flare: flare.into(),
        ..Default::default()
    };
    let mac = ssh_argv(
        "/usr/bin/ssh",
        &m(
            Some(Os::Mac),
            "mac-mini",
            Some("max"),
            "/Applications/Fl are.app/flare",
        ),
    )
    .unwrap();
    assert_eq!(
        mac,
        [
            "/usr/bin/ssh",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=15",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "-T",
            "-l",
            "max",
            "--",
            "mac-mini",
            "'/Applications/Fl are.app/flare' --serve-remote",
        ]
    );
    let pc = ssh_argv(
        "ssh.exe",
        &m(
            Some(Os::Pc),
            "pc",
            None,
            r"C:\Program Files\Flare\flare.exe",
        ),
    )
    .unwrap();
    assert_eq!(
        pc.last().unwrap(),
        r#"cmd /c "C:\Program Files\Flare\flare.exe" --serve-remote"#
    );
    assert!(!pc.iter().any(|a| a.contains("&&")));
    assert_eq!(
        remote_command(None, "it's/flare").as_deref(),
        Some(r"'it'\''s/flare' --serve-remote")
    );
    for (kind, ssh, user, flare) in [
        (Some(Os::Mac), "-oProxyCommand=x", None, "flare"),
        (Some(Os::Mac), "a b", None, "flare"),
        (Some(Os::Mac), "mac", Some("-x"), "flare"),
        (Some(Os::Pc), "pc", None, r#"C:\a"b\flare.exe"#),
        (Some(Os::Pc), "pc", None, r"C:\%PATH%\flare.exe"),
        (Some(Os::Mac), "mac", None, "fla\nre"),
    ] {
        assert_eq!(
            ssh_argv("ssh", &m(kind, ssh, user, flare)),
            None,
            "{ssh} {flare}"
        );
    }
}

/// Rule 1249: a machine with an address, a port, Flare's key and Flare's known-hosts file runs ssh at that address with
/// that key only and that file only (strict checking, no question), each value one argv item; a path with a space is
/// quoted inside its option's value; a field that could be an option, or break ssh's parsing, refuses the command.
#[test]
fn a_paired_machines_ssh_uses_its_address_port_key_and_known_hosts_as_argv_items() {
    let paired = Machine {
        id: "pc".into(),
        name: "Sam's PC".into(),
        kind: Some(Os::Pc),
        ssh: "192.0.2.139".into(),
        user: Some("max".into()),
        flare: "flare".into(),
        host: Some("192.0.2.139".into()),
        port: Some(2222),
        key: Some("/Users/max/Library/Flare/id_flare_ed25519".into()),
        known_hosts: Some(r"C:\Users\John Doe\AppData\Flare\known_hosts".into()),
        host_key: None,
        hostname: None,
        own_name: None,
        icon: None,
    };
    assert_eq!(
        ssh_argv("ssh", &paired).unwrap(),
        [
            "ssh",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=15",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "-o",
            "IdentitiesOnly=yes",
            "-i",
            "/Users/max/Library/Flare/id_flare_ed25519",
            "-o",
            r#"UserKnownHostsFile="C:\Users\John Doe\AppData\Flare\known_hosts""#,
            "-o",
            "StrictHostKeyChecking=yes",
            "-p",
            "2222",
            "-T",
            "-l",
            "max",
            "--",
            "192.0.2.139",
            r#"cmd /c "flare" --serve-remote"#,
        ]
    );
    // The address wins over the alias; a machine with no key and no file has neither option.
    let typed = Machine {
        ssh: "old-alias".into(),
        host: Some("studio.local".into()),
        ..Machine::default()
    };
    let argv = machine_opts(&typed).unwrap();
    assert_eq!(
        argv,
        [
            "-o",
            "ConnectTimeout=15",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
        ]
    );
    assert_eq!(
        machine_dest(&typed),
        ["--".to_string(), "studio.local".to_string()]
    );
    let with = |f: fn(&mut Machine)| {
        let mut m = paired.clone();
        f(&mut m);
        ssh_argv("ssh", &m)
    };
    assert_eq!(with(|m| m.host = Some("-oProxyCommand=x".into())), None);
    assert_eq!(with(|m| m.key = Some("-i/etc/passwd".into())), None);
    assert_eq!(with(|m| m.key = Some("C:\\a%h\\key".into())), None);
    assert_eq!(with(|m| m.key = Some("${HOME}/key".into())), None);
    assert!(
        with(|m| m.key = Some(r"C:\Users\a$b\key".into())).is_some(),
        "a lone $ is a path's own"
    );
    assert_eq!(with(|m| m.known_hosts = Some("a\"b".into())), None);
    assert_eq!(with(|m| m.known_hosts = Some("a\nb".into())), None);
}

/// Rule 1249: a paired machine's key is checked under the name it was pinned with, so a `HostName` or `Port` the user's
/// ssh config gives its address never reads as "Its identity changed". Only with both a pinned key and Flare's own
/// known-hosts file: any other machine keeps the user's own known hosts and names.
#[test]
fn a_pinned_machines_key_is_checked_under_its_pin_whatever_the_ssh_config_says() {
    let pinned = Machine {
        id: "studio".into(),
        name: "Studio".into(),
        kind: Some(Os::Mac),
        ssh: "192.0.2.10".into(),
        flare: "flare".into(),
        host: Some("192.0.2.10".into()),
        known_hosts: Some("/p/flare_known_hosts".into()),
        host_key: Some("AAAApinned".into()),
        ..Machine::default()
    };
    let aliases = |m: &Machine| -> Vec<String> {
        ssh_argv("ssh", m)
            .unwrap()
            .into_iter()
            .filter(|a| a.starts_with("HostKeyAlias="))
            .collect()
    };
    assert_eq!(aliases(&pinned), ["HostKeyAlias=192.0.2.10"]);
    let ported = Machine {
        port: Some(2222),
        ..pinned.clone()
    };
    assert_eq!(aliases(&ported), ["HostKeyAlias=[192.0.2.10]:2222"]);
    // Nothing looser: still that file only, and strict.
    let argv = ssh_argv("ssh", &ported).unwrap();
    for want in [
        "StrictHostKeyChecking=yes",
        "UserKnownHostsFile=/p/flare_known_hosts",
    ] {
        assert!(argv.iter().any(|a| a == want), "{want}: {argv:?}");
    }
    let no_key = Machine {
        host_key: None,
        ..pinned.clone()
    };
    let no_file = Machine {
        known_hosts: None,
        ..pinned
    };
    assert!(aliases(&no_key).is_empty());
    assert!(aliases(&no_file).is_empty());
}

/// Rule 1249: a machine added by its ssh config alias is reached the way the user's config says, at home and away: the
/// link and the Preview tunnel name the alias and nothing that would win over its `HostName`, `Port` or `ProxyJump`.
#[test]
fn an_ssh_config_alias_keeps_its_own_route() {
    let alias = Machine {
        id: "studio".into(),
        name: "studio".into(),
        kind: Some(Os::Mac),
        ssh: "studio".into(),
        flare: "flare".into(),
        ..Machine::default()
    };
    let link = ssh_argv("ssh", &alias).unwrap();
    let tunnel = crate::remote_tunnel::tunnel_argv("ssh", &alias, 50123, 5173).unwrap();
    // The link's last item is the remote command; the tunnel runs none.
    assert_eq!(link[link.len() - 3..link.len() - 1], ["--", "studio"]);
    assert_eq!(tunnel[tunnel.len() - 2..], ["--", "studio"]);
    for argv in [&link, &tunnel] {
        for a in argv {
            assert!(
                !["-p", "-F", "-J", "-l", "-i"].contains(&a.as_str()),
                "{a}: {argv:?}"
            );
            for option in [
                "HostName=",
                "Port=",
                "ProxyJump=",
                "ProxyCommand=",
                "HostKeyAlias=",
                "UserKnownHostsFile=",
            ] {
                assert!(!a.starts_with(option), "{a}: {argv:?}");
            }
        }
    }
}

/// Rule 1277: before ssh reads Flare's key, the key is made private again when others may read it (Windows' OpenSSH
/// refuses it otherwise: "UNPROTECTED PRIVATE KEY FILE", then "Permission denied (publickey)"). A tab's link builds its
/// argv through it, as does the check of Settings > Machines and the Preview tunnel; the e2e's loopback has no key.
#[test]
fn flares_key_is_made_private_before_ssh_runs_with_it() {
    let profile = tempfile::tempdir().unwrap();
    let files = crate::pair_keys::PairFiles::new(profile.path());
    files.ensure_key("pc").unwrap();
    let key = files.key_path();
    let private = || flare_win::private_file::is_private(&key).unwrap();
    let m = Machine {
        id: "mac".into(),
        name: "Mac".into(),
        kind: Some(Os::Mac),
        ssh: "192.0.2.120".into(),
        flare: "flare".into(),
        host: Some("192.0.2.120".into()),
        key: Some(key.to_string_lossy().into_owned()),
        ..Machine::default()
    };
    // The argv a check or a tunnel builds.
    crate::pair_keys::tests::loosen(&key);
    assert!(!private());
    let argv = ssh_argv_ready("ssh", &m).unwrap();
    assert!(argv.contains(&key.to_string_lossy().into_owned()));
    assert!(private(), "made private before ssh runs");
    // A tab's link: the connector reads machines.json and builds the same argv.
    flare_settings::atomic::write_atomic(
        &machines_file(profile.path()),
        &crate::machines::machines_json(std::slice::from_ref(&m)),
    )
    .unwrap();
    crate::pair_keys::tests::loosen(&key);
    let real = SshConnector::new(profile.path(), None).argv("mac").unwrap();
    assert_eq!(real[1..], argv[1..]);
    assert!(private(), "a tab's link made it private too");
    // The e2e's loopback runs no ssh and reads no key.
    crate::pair_keys::tests::loosen(&key);
    let loop_argv = vec!["flare".to_string(), "--serve-remote".to_string()];
    let e2e = SshConnector::new(profile.path(), Some(loop_argv.clone()));
    assert_eq!(e2e.argv("mac").unwrap(), loop_argv);
    assert!(!private(), "the loopback leaves the key alone");
    // The tunnel and the check call it before their ssh too.
    let tunnel = include_str!("remote_tunnel.rs");
    let open = &tunnel[tunnel.find("pub fn open_ssh(").unwrap()..];
    assert!(
        open.find("keep_key_private(&ask.machine)").unwrap() < open.find("tunnel_argv(").unwrap()
    );
    assert!(include_str!("machines_page.rs").contains("remote_link::ssh_argv_ready("));
}

/// Rule 1249: `machines.json` reads and writes the optional fields; a machine with an address needs no alias; a field
/// that is there but not well formed leaves the machine out, never half used.
#[test]
fn machines_json_reads_and_writes_the_address_port_key_and_known_hosts() {
    let raw = r#"{"machines":[
        {"id":"pc","name":"Sam's PC","kind":"pc","host":"192.0.2.139","port":2222,"user":"max",
         "key":"C:/Flare/id_flare_ed25519","known_hosts":"C:/Flare/known_hosts"},
        {"id":"bad-port","ssh":"x","port":70000},
        {"id":"zero-port","ssh":"x","port":0},
        {"id":"bad-host","ssh":"x","host":"-oX"},
        {"id":"bad-key","ssh":"x","key":"%d/key"},
        {"id":"no-where"}
    ]}"#;
    let ms = parse_machines(raw);
    assert_eq!(ms.len(), 1, "{ms:?}");
    let pc = &ms[0];
    assert_eq!(pc.ssh, "192.0.2.139", "the address stands in for the alias");
    assert_eq!(pc.target(), "192.0.2.139");
    assert_eq!(pc.port, Some(2222));
    assert_eq!(pc.key.as_deref(), Some("C:/Flare/id_flare_ed25519"));
    assert_eq!(pc.known_hosts.as_deref(), Some("C:/Flare/known_hosts"));
    let back = parse_machines(&crate::machines::machines_json(&ms));
    assert_eq!(back, ms, "written and read back the same");
    // A machine with none of them is written as before.
    let plain = parse_machines(r#"{"machines":[{"id":"m","ssh":"m"}]}"#);
    let text = crate::machines::machines_json(&plain);
    for k in ["host", "port", "key", "known_hosts", "host_key", "hostname"] {
        assert!(!text.contains(&format!("\"{k}\"")), "{k}: {text}");
    }
}

#[test]
fn machines_json_keeps_good_machines_and_reads_an_unknown_kind_as_none() {
    let raw = r#"{"machines":[
        {"id":"mac","name":"Mac Mini","kind":"mac","ssh":"mac-mini","user":"max","flare":"/A/flare"},
        {"id":"box","kind":"linux","ssh":"box"},
        {"id":"bad","ssh":"-oX"},
        {"id":"","ssh":"x"}
    ]}"#;
    let ms = parse_machines(raw);
    assert_eq!(ms.len(), 2);
    assert_eq!(ms[0].kind, Some(Os::Mac));
    assert_eq!(ms[0].user.as_deref(), Some("max"));
    assert_eq!(ms[1].kind, None);
    assert_eq!(ms[1].name, "box");
    assert_eq!(ms[1].flare, "flare");
    assert!(parse_machines("not json").is_empty());
}

#[test]
fn the_e2e_seams_read_only_well_formed_values() {
    assert_eq!(
        e2e_loopback(Some(r#"["flare.exe","--serve-remote"]"#)),
        Some(vec!["flare.exe".to_string(), "--serve-remote".to_string()])
    );
    assert_eq!(e2e_loopback(Some("[]")), None);
    assert_eq!(e2e_loopback(None), None);
    assert_eq!(
        e2e_open(Some(r#"{"machine":"loop","folder":"C:\\w"}"#)),
        Some(("loop".to_string(), "C:\\w".to_string()))
    );
    assert_eq!(e2e_open(Some(r#"{"machine":"-x","folder":"C:\\w"}"#)), None);
}

// ---- over the wire ----

struct WireHost(FakeHost);

impl flare_ctl::Dispatcher for WireHost {
    fn resolve_token(&self, _t: &str) -> Option<flare_ctl::Grant> {
        None
    }
    fn resolve_tab_token(&self, _t: &str) -> Option<String> {
        None
    }
    fn remote_grant(&self, _o: flare_ctl::ConnOrigin) -> Option<flare_ctl::Grant> {
        Some(flare_ctl::Grant::Remote)
    }
    fn call(&self, ctx: &flare_ctl::CallContext, m: Method, p: Value) -> Result<Value, CtlError> {
        self.0.answer(ctx.conn, m, &p)
    }
}

/// The worker's calls are the protocol's: a `ClientLink` over an in-memory stdio pair to a served host says hello,
/// opens, attaches, types and reads output, and the host's checks (the intents among them) take every call.
#[test]
fn the_link_speaks_the_remote_protocol_over_a_stdio_wire() {
    use flare_ctl::framing::testwire::pair;
    use flare_ctl::session::Shared;
    let host = FakeHost::default();
    let shared = Shared::new_stdio(
        Arc::new(WireHost(host.clone())),
        flare_ctl::ServerConfig::stdio(),
    );
    let (server_end, viewer) = pair();
    let served = std::thread::spawn(move || {
        flare_ctl::serve_stdio(&server_end, &shared);
        server_end.close();
    });
    let mut link = ClientLink::new(Client::new(viewer), None);
    assert_eq!(link.host_os(), None);
    // Rule 1616: the link keeps its host's system (here this machine's own), which the wheel asks for.
    let info = link.greet().expect("remote.hello");
    assert_eq!(link.host_os(), crate::machines::os_of_hello(&info.os));
    assert_eq!(
        link.host_os().is_some(),
        cfg!(any(windows, target_os = "macos"))
    );
    let opened = link
        .call(
            Method::RemoteOpen,
            json!({"folder": "/p"}),
            Duration::from_secs(5),
        )
        .unwrap();
    let tab = opened["tab"].as_str().unwrap().to_string();
    link.call(
        Method::RemoteAttach,
        json!({"tab": tab}),
        Duration::from_secs(5),
    )
    .unwrap();
    let batches = input_batches(&[
        RemoteIntent::Text("ls".into()),
        RemoteIntent::Key(flare_term::keys::KeyEvent::new("Enter", "Enter")),
    ]);
    link.call(
        Method::RemoteInput,
        json!({"tab": tab, "intents": intents_json(&batches[0])}),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(host.typed(&tab).len(), 2);
    host.print(&tab, b"out");
    let v = link
        .call(
            Method::RemoteOutput,
            json!({"tab": tab, "since": 0}),
            Duration::from_secs(5),
        )
        .unwrap();
    assert_eq!(b64(&v), b"out");
    let gone = link.call(
        Method::RemoteOutput,
        json!({"tab": "nope", "since": 0}),
        Duration::from_secs(5),
    );
    assert!(matches!(gone, Err(LinkError::Refused(e)) if e.code == code::NO_TAB));
    link.client.wire().close();
    drop(link);
    served.join().unwrap(); // sync-ok: test code only, never the app
}

// ---- remote sessions PR 4: the host's status of the tab ----

/// The "Reconnecting" chip follows the link, so the window is woken when the link breaks, when it is live again and when
/// the session ends; the tries of a link that is down are quiet. This host has no `remote.status`, so nothing else wakes
/// the window.
#[test]
fn the_window_is_woken_as_the_link_breaks_returns_and_ends() {
    let host = FakeHost::default();
    let woke = Arc::new(AtomicU64::new(0));
    let w2 = Arc::clone(&woke);
    let live = flare_term::remote_pty::RemoteLive::new(None, 0, None);
    let sp = RemoteSpawner::new(
        Arc::new(FakeConnector {
            host: host.clone(),
            conns: AtomicU64::new(1),
        }),
        fast(),
    )
    .with_wake(Arc::new(move || {
        w2.fetch_add(1, Ordering::SeqCst);
    }));
    let spec = SpawnSpec {
        exe: String::new(),
        args: Vec::new(),
        cwd: "/work/p".into(),
        env: Vec::new(),
        cols: 80,
        rows: 24,
        remote: Some(RemoteSpec {
            machine: "mac".into(),
            folder: "/work/p".into(),
            resume: None,
            past: None,
            live: live.clone(),
        }),
    };
    let _pty = sp.spawn(&spec).unwrap();
    let woken = || woke.load(Ordering::SeqCst);
    wait_for("the link", || {
        live.link() == LinkState::Live && woken() == 1
    });
    assert_eq!(live.lives(), 1);
    lk(&host).refuse = true;
    host.cut();
    wait_for("the wake of the break", || woken() == 2);
    assert_ne!(live.link(), LinkState::Live);
    std::thread::sleep(Duration::from_millis(100)); // sync-ok: test code only, some tries go by
    assert_eq!(woken(), 2, "the tries are quiet");
    lk(&host).refuse = false;
    wait_for("the wake of the new link", || woken() == 3);
    assert_eq!((live.link(), live.lives()), (LinkState::Live, 2));
    lk(&host).tabs.remove("h1");
    wait_for("the wake of the end", || woken() == 4);
    assert_eq!(live.link(), LinkState::Ended);
}

/// Rule 294: the link polls `remote.status`, hands the window a change of its own host tab's words and wakes it; the
/// same words again are no news, and a reconnect hands them on once more (the hub applies only a new word).
#[test]
fn the_hosts_status_of_the_tab_reaches_the_window_on_change_and_wakes_it() {
    let host = FakeHost::default();
    lk(&host).states = Some(HashMap::new());
    let woke = Arc::new(AtomicU64::new(0));
    let w2 = Arc::clone(&woke);
    let live = flare_term::remote_pty::RemoteLive::new(None, 0, None);
    let sp = RemoteSpawner::new(
        Arc::new(FakeConnector {
            host: host.clone(),
            conns: AtomicU64::new(1),
        }),
        fast(),
    )
    .with_wake(Arc::new(move || {
        w2.fetch_add(1, Ordering::SeqCst);
    }));
    let spec = SpawnSpec {
        exe: String::new(),
        args: Vec::new(),
        cwd: "/Users/max/proj".into(),
        env: Vec::new(),
        cols: 80,
        rows: 24,
        remote: Some(RemoteSpec {
            machine: "mac".into(),
            folder: "/Users/max/proj".into(),
            resume: None,
            past: None,
            live: live.clone(),
        }),
    };
    let _pty = sp.spawn(&spec).unwrap();
    wait_for("the link", || live.link() == LinkState::Live);
    lk(&host)
        .states
        .as_mut()
        .unwrap()
        .insert("h1".into(), "working".into());
    wait_for("the working status", || {
        live.take_status().is_some_and(|s| s.state == "working")
    });
    assert!(woke.load(Ordering::SeqCst) >= 1, "the window was woken");
    // Polled again with nothing changed: no news.
    let polls = host.calls("remote.status");
    wait_for("more polls", || host.calls("remote.status") > polls + 3);
    assert_eq!(live.take_status(), None);
    // Rule 1814: while the window's question mark is out of step, the same status is handed on too, and only then.
    live.want_status_again(true);
    for _ in 0..2 {
        wait_for("the same status", || {
            live.take_status().is_some_and(|s| s.state == "working")
        });
    }
    live.want_status_again(false);
    let polls = host.calls("remote.status");
    wait_for("the poll under way", || {
        host.calls("remote.status") > polls + 1
    });
    let _ = live.take_status();
    let polls = host.calls("remote.status");
    wait_for("more polls", || host.calls("remote.status") > polls + 3);
    assert_eq!(live.take_status(), None);
    lk(&host)
        .states
        .as_mut()
        .unwrap()
        .insert("h1".into(), "question".into());
    wait_for("the question status", || {
        live.take_status().is_some_and(|s| s.state == "question")
    });
    // A reconnect: the first answer after the attach is handed on again.
    host.cut();
    wait_for("the status after the reconnect", || {
        live.take_status().is_some_and(|s| s.state == "question")
    });
    assert_eq!(host.calls("remote.attach"), 2);
}

/// A host with no `remote.status` (an older Flare) keeps its link: the tab shows its output and the status is not
/// asked again on that link.
#[test]
fn an_older_host_without_remote_status_keeps_the_link_and_is_asked_once() {
    let r = rig();
    r.live_on();
    r.host.print("h1", b"still here\r\n");
    wait_for("the output", || r.text().contains("still here"));
    wait_for("the status asked", || r.host.calls("remote.status") >= 1);
    let polls = r.host.calls("remote.output");
    wait_for("more polls", || r.host.calls("remote.output") > polls + 3);
    assert_eq!(
        r.host.calls("remote.status"),
        1,
        "asked once, refused, not again"
    );
    assert_eq!(r.live.link(), LinkState::Live);
    assert_eq!(r.live.take_status(), None);
}

/// Rule 298: only `unknown_method` stops the status polls. A passing refusal (the host's UI wait timed out, a rate
/// refusal) is asked again at the next poll, so a question the host shows later still reaches the viewer.
#[test]
fn a_passing_status_refusal_keeps_the_polls_and_a_later_question_still_arrives() {
    let host = FakeHost::default();
    {
        let mut st = lk(&host);
        st.states = Some(HashMap::new());
        st.status_refusal = Some(code::TIMEOUT);
    }
    let r = rig_with(host, None);
    r.live_on();
    wait_for("the status asked again after a refusal", || {
        r.host.calls("remote.status") >= 3
    });
    {
        let mut st = lk(&r.host);
        st.status_refusal = Some(code::RATE_LIMITED);
    }
    let polls = r.host.calls("remote.status");
    wait_for("the status asked again after a rate refusal", || {
        r.host.calls("remote.status") > polls + 2
    });
    {
        let mut st = lk(&r.host);
        st.status_refusal = None;
        st.states
            .as_mut()
            .unwrap()
            .insert("h1".into(), "question".into());
    }
    wait_for("the later question", || {
        r.live.take_status().is_some_and(|s| s.state == "question")
    });
    assert_eq!(r.host.calls("remote.attach"), 1, "the link never broke");
}

// ---- files (remote sessions PR 6) ----

/// An errand's answer, caught for the test.
type Caught<T> = Arc<Mutex<Option<Result<T, ErrandFail>>>>;
/// The `done` an errand is given.
type Done<T> = Box<dyn FnOnce(Result<T, ErrandFail>) + Send>;

fn caught<T: Send + 'static>() -> (Caught<T>, Done<T>) {
    let slot: Caught<T> = Arc::default();
    let s = Arc::clone(&slot);
    (slot, Box::new(move |r| *s.lock().unwrap() = Some(r)))
}

fn answer<T: Clone>(slot: &Caught<T>) -> Result<T, ErrandFail> {
    wait_for("the errand's answer", || slot.lock().unwrap().is_some());
    slot.lock().unwrap().clone().unwrap()
}

/// Rule 303: a click's spellings are asked of the host in turn; the first file it has comes back whole, read in
/// chunks; a link the host has no file for is `NoSuchFile`.
#[test]
fn a_file_link_is_fetched_by_the_first_spelling_the_host_has_in_chunks() {
    let r = rig();
    r.live_on();
    let big: Vec<u8> = (0..(FILE_CHUNK * 2 + 7)).map(|i| (i % 253) as u8).collect();
    lk(&r.host)
        .files
        .insert("docs/big file.bin".into(), big.clone());
    let (slot, done) = caught();
    r.live.send_errand(Errand::Fetch {
        texts: vec!["docs/big".into(), "docs/big file.bin".into()],
        done,
    });
    let got = answer(&slot).unwrap();
    assert_eq!(got.name, "big file.bin");
    assert_eq!(got.data, big);
    assert_eq!(
        r.host.calls("remote.fetch"),
        4,
        "one miss, then three chunks"
    );
    let (slot, done) = caught();
    r.live.send_errand(Errand::Fetch {
        texts: vec!["gone.txt".into()],
        done,
    });
    assert_eq!(answer(&slot), Err(ErrandFail::NoSuchFile));
}

/// Rule 1581: a Compact errand asks the host's `remote.compact` for the tab and hands back its word; an older host's
/// refusal is told and the link stays up. Nothing is typed into the tab.
#[test]
fn a_compact_errand_asks_the_host_and_types_nothing() {
    let r = rig();
    r.live_on();
    lk(&r.host).compact_says = Some("ok");
    let (slot, done) = caught();
    r.live.send_errand(Errand::Compact { done });
    assert_eq!(answer(&slot), Ok("ok".to_string()));
    assert_eq!(r.host.calls("remote.compact"), 1);
    lk(&r.host).compact_says = None;
    let (slot, done) = caught::<String>();
    r.live.send_errand(Errand::Compact { done });
    assert!(matches!(answer(&slot), Err(ErrandFail::Failed(_))));
    assert_eq!(r.host.calls("remote.input"), 0, "nothing typed");
    let (slot, done) = caught();
    lk(&r.host).compact_says = Some("busy");
    r.live.send_errand(Errand::Compact { done });
    assert_eq!(answer(&slot), Ok("busy".to_string()), "the link stayed up");
}

/// Rule 2111: a key of a plugin's answer goes as one call that names its question; the host's refusal is told and the link
/// stays up; one that is late, or that the link never gets to, is dropped and never typed later.
#[test]
fn an_answer_key_is_sent_once_or_not_at_all() {
    let r = rig();
    r.live_on();
    let send = |after: Duration, late: bool| {
        let slot: Arc<Mutex<Option<Result<(), KeyFail>>>> = Arc::default();
        let s = Arc::clone(&slot);
        let now = Instant::now();
        r.live.send_errand(Errand::Answer {
            id: "q1".into(),
            kind: "choice".into(),
            key: RemoteIntent::Text("2".into()),
            until: if late {
                now.checked_sub(after).unwrap()
            } else {
                now + after
            },
            done: Box::new(move |r| *s.lock().unwrap() = Some(r)),
        });
        wait_for("the key's fate", || slot.lock().unwrap().is_some());
        slot.lock().unwrap().clone().unwrap()
    };
    assert_eq!(send(Duration::from_secs(5), false), Ok(()));
    assert_eq!(r.host.calls("remote.input"), 1);
    assert_eq!(
        lk(&r.host).question.take(),
        Some(json!({"id": "q1", "kind": "choice"}))
    );
    assert!(matches!(
        send(Duration::from_millis(1), true),
        Err(KeyFail { unsure: false, .. })
    ));
    assert_eq!(r.host.calls("remote.input"), 1, "a late key is dropped");
    lk(&r.host).question_gone = true;
    assert!(matches!(
        send(Duration::from_secs(5), false),
        Err(KeyFail { unsure: false, .. })
    ));
    assert_eq!(r.host.calls("remote.input"), 2);
    assert_eq!(r.host.calls("remote.attach"), 1, "the link stayed up");
}

/// Rule 304: files go to the host in chunks under the name it keeps, then their host paths, as the host quoted them,
/// are pasted as one paste; this machine's path and bytes are never typed.
#[test]
fn a_put_copies_the_files_then_pastes_the_hosts_quoted_paths_as_one_paste() {
    let r = rig();
    r.live_on();
    let big = vec![9u8; FILE_CHUNK + 1];
    let (slot, done) = caught();
    r.live.send_errand(Errand::Put {
        files: vec![
            Upload {
                name: "C:\\Users\\max\\shot 1.png".into(),
                data: b"png".to_vec(),
                exec: false,
            },
            Upload {
                name: "big.bin".into(),
                data: big.clone(),
                exec: false,
            },
        ],
        folders: Vec::new(),
        done,
    });
    assert_eq!(
        answer(&slot).unwrap(),
        ["/tmp/up/shot 1.png", "/tmp/up/big.bin"]
    );
    assert_eq!(
        lk(&r.host).put,
        vec![
            ("shot 1.png".to_string(), b"png".to_vec()),
            ("big.bin".to_string(), big)
        ]
    );
    assert_eq!(r.host.calls("remote.put"), 3);
    assert_eq!(
        r.host.typed("h1"),
        vec![Intent::Paste(
            "'/tmp/up/shot 1.png' '/tmp/up/big.bin'".into()
        )],
        "one paste of the host's paths, nothing else"
    );
}

/// A question that came up while the files were copied is never pasted into: a digit in a path could answer it. The
/// copy itself stands, and the link stays up.
#[test]
fn a_put_never_pastes_into_a_question_that_came_up_during_the_copy() {
    let r = rig();
    r.live_on();
    let put = || {
        let (slot, done) = caught();
        r.live.send_errand(Errand::Put {
            files: vec![Upload {
                name: "1.txt".into(),
                data: b"x".to_vec(),
                exec: false,
            }],
            folders: Vec::new(),
            done,
        });
        answer(&slot)
    };
    lk(&r.host).states = Some(HashMap::from([("h1".into(), "question".into())]));
    assert_eq!(put(), Err(ErrandFail::Asking));
    assert_eq!(lk(&r.host).put.len(), 1, "the file was copied");
    assert!(
        r.host.typed("h1").is_empty(),
        "nothing reached the question"
    );
    // Another tab's question holds nothing here.
    lk(&r.host).states = Some(HashMap::from([
        ("h1".into(), "idle".into()),
        ("h2".into(), "question".into()),
    ]));
    assert_eq!(put(), Ok(vec!["/tmp/up/1.txt".to_string()]));
    assert_eq!(r.host.typed("h1").len(), 1);
}

/// Rule 304: a file over the cap is never sent, and the person is told.
#[test]
fn a_file_over_the_cap_is_never_sent() {
    let r = rig();
    r.live_on();
    let (slot, done) = caught();
    r.live.send_errand(Errand::Put {
        files: vec![Upload {
            name: "huge.bin".into(),
            data: vec![0; FILE_MAX as usize + 1],
            exec: false,
        }],
        folders: Vec::new(),
        done,
    });
    let Err(ErrandFail::Failed(why)) = answer(&slot) else {
        panic!("refused");
    };
    assert!(why.contains("over 32 MB"), "{why}");
    assert_eq!(r.host.calls("remote.put"), 0);
    assert!(r.host.typed("h1").is_empty());
}

fn coloured_tab(host: &FakeHost) {
    lk(host).tabs.insert(
        "h1".into(),
        HostTab {
            out: b"\x1b[31mred\x1b[0m\x1b]0;title\x07 ok".to_vec(),
            ..HostTab::default()
        },
    );
}

/// Rule 1213: a fresh tab asks its snapshot styled and shows the host's colours at once (a title still never rides on
/// it); an older host refuses the param, the snapshot goes again plain on the same link, and the tab's later snapshots
/// leave it out.
#[test]
fn a_snapshot_is_asked_styled_and_an_older_hosts_refusal_falls_back_to_plain() {
    let host = FakeHost::default();
    coloured_tab(&host);
    let r = rig_with(host, Some("h1"));
    r.live_on();
    wait_for("the colour", || r.text().contains("\x1b[31mred"));
    assert!(!r.text().contains("\x1b]0;"), "{:?}", r.text());
    assert_eq!(
        lk(&r.host).snapshots,
        vec![json!({"tab": "h1", "styled": true})]
    );

    let old = FakeHost::default();
    coloured_tab(&old);
    lk(&old).no_styled = true;
    let r = rig_with(old, Some("h1"));
    r.live_on();
    wait_for("the text", || r.text().contains("red"));
    assert!(!r.text().contains("\x1b[31m"), "{:?}", r.text());
    assert_eq!(r.host.calls("remote.attach"), 1, "the same link");
    // The output falls out of the ring: the next snapshot is asked plain at once.
    {
        let mut st = lk(&r.host);
        let t = st.tabs.get_mut("h1").unwrap();
        t.out.extend_from_slice(b" more");
        t.start = t.out.len() as u64;
    }
    wait_for("a second snapshot", || lk(&r.host).snapshots.len() >= 3);
    assert_eq!(
        lk(&r.host).snapshots[..3],
        [
            json!({"tab": "h1", "styled": true}),
            json!({"tab": "h1"}),
            json!({"tab": "h1"})
        ]
    );
}

fn folder_file(dir: &[&str], name: &str, path: &Path, size: u64) -> FolderFile {
    FolderFile {
        dir: dir.iter().map(|s| s.to_string()).collect(),
        name: name.into(),
        path: path.to_path_buf(),
        size,
        exec: false,
    }
}

/// Rule 1213: a dropped folder goes after the files: the folder, the folders in it parents first, then each file, read
/// here as it goes, into its own folder there (a dot file keeps its name). Only the folder's host path is pasted, with
/// the files', as one paste.
#[test]
fn a_dropped_folder_is_copied_whole_and_only_its_path_is_pasted() {
    let r = rig();
    r.live_on();
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a.txt");
    std::fs::write(&a, b"A").unwrap(); // sync-ok: test code only
    let big = vec![7u8; FILE_CHUNK + 3];
    let b = d.path().join("b.bin");
    std::fs::write(&b, &big).unwrap(); // sync-ok: test code only
    let folder = UploadFolder {
        name: "my proj".into(),
        dirs: vec![vec!["src".into()], vec!["src".into(), ".git".into()]],
        files: vec![
            folder_file(&[], ".env", &a, 1),
            folder_file(&["src"], "b.bin", &b, big.len() as u64),
        ],
    };
    let (slot, done) = caught();
    r.live.send_errand(Errand::Put {
        files: vec![Upload {
            name: "one.txt".into(),
            data: b"1".to_vec(),
            exec: false,
        }],
        folders: vec![folder],
        done,
    });
    assert_eq!(
        answer(&slot).unwrap(),
        ["/tmp/up/one.txt", "/tmp/up/my proj"]
    );
    {
        let st = lk(&r.host);
        assert_eq!(st.dirs, ["my proj", "my proj/src", "my proj/src/.git"]);
        assert_eq!(
            st.put,
            vec![
                ("one.txt".to_string(), b"1".to_vec()),
                ("my proj/.env".to_string(), b"A".to_vec()),
                ("my proj/src/b.bin".to_string(), big),
            ]
        );
    }
    assert_eq!(
        r.host.typed("h1"),
        vec![Intent::Paste("'/tmp/up/one.txt' '/tmp/up/my proj'".into())]
    );
}

/// Rule 1215: a runnable file says `exec` on its last chunk only, alone or in a dropped folder; an older host refuses the
/// unknown param once, the chunk goes again without it, and the rest of the errand leaves it out, so every file still
/// lands.
#[test]
fn a_runnable_file_says_exec_and_an_older_host_takes_it_without() {
    let d = tempfile::tempdir().unwrap();
    let run = d.path().join("gradlew");
    std::fs::write(&run, b"#!/bin/sh\n").unwrap(); // sync-ok: test code only
    let big = vec![5u8; FILE_CHUNK + 2];
    let errand = |slot_done: Done<Vec<String>>| {
        let mut file = folder_file(&[], "gradlew", &run, 10);
        file.exec = true;
        Errand::Put {
            files: vec![
                Upload {
                    name: "build.sh".into(),
                    data: big.clone(),
                    exec: true,
                },
                Upload {
                    name: "a.txt".into(),
                    data: b"a".to_vec(),
                    exec: false,
                },
            ],
            folders: vec![UploadFolder {
                name: "proj".into(),
                dirs: Vec::new(),
                files: vec![file],
            }],
            done: slot_done,
        }
    };
    let r = rig();
    r.live_on();
    let (slot, done) = caught();
    r.live.send_errand(errand(done));
    assert!(answer(&slot).is_ok());
    assert_eq!(lk(&r.host).runnable, ["build.sh", "proj/gradlew"]);
    assert_eq!(r.host.calls("remote.put"), 5);

    let old = rig();
    old.live_on();
    lk(&old.host).no_exec = true;
    let (slot, done) = caught();
    old.live.send_errand(errand(done));
    assert_eq!(
        answer(&slot).unwrap(),
        ["/tmp/up/build.sh", "/tmp/up/a.txt", "/tmp/up/proj"]
    );
    let st = lk(&old.host);
    assert!(st.runnable.is_empty());
    let names: Vec<&str> = st.put.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["build.sh", "a.txt", "proj/gradlew"]);
    assert_eq!(st.put[0].1, big, "the refused chunk went again whole");
    drop(st);
    assert_eq!(
        old.host.calls("remote.put"),
        6,
        "one refusal, then never exec again"
    );
}

/// Rule 1213: a folder over the caps copies nothing and says so in one line; so does a host that takes single files
/// only (an older Flare refuses `folder`), after its one refusal.
#[test]
fn a_folder_over_the_caps_or_to_an_older_host_copies_nothing() {
    let r = rig();
    r.live_on();
    let nowhere = Path::new("nowhere");
    let refused_with = |folder: UploadFolder| {
        let (slot, done) = caught::<Vec<String>>();
        r.live.send_errand(Errand::Put {
            files: Vec::new(),
            folders: vec![folder],
            done,
        });
        let Err(ErrandFail::Failed(why)) = answer(&slot) else {
            panic!("refused");
        };
        why
    };
    let many = UploadFolder {
        name: "many".into(),
        dirs: Vec::new(),
        files: (0..=FOLDER_FILES_MAX)
            .map(|i| folder_file(&[], &format!("f{i}"), nowhere, 1))
            .collect(),
    };
    let why = refused_with(many);
    assert!(
        why.contains("5000 files") || why.contains("over 5000"),
        "{why}"
    );
    let heavy = UploadFolder {
        name: "heavy".into(),
        dirs: Vec::new(),
        files: vec![
            folder_file(&[], "a", nowhere, FOLDER_MAX / 2 + 1),
            folder_file(&[], "b", nowhere, FOLDER_MAX / 2 + 1),
        ],
    };
    assert!(refused_with(heavy).contains("over 200 MB"));
    assert_eq!(r.host.calls("remote.put"), 0, "nothing was copied");
    lk(&r.host).no_folder = true;
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("x.txt");
    std::fs::write(&f, b"x").unwrap(); // sync-ok: test code only
    let why = refused_with(UploadFolder {
        name: "x".into(),
        dirs: Vec::new(),
        files: vec![folder_file(&[], "x.txt", &f, 1)],
    });
    assert!(why.contains("update it there"), "{why}");
    assert_eq!(r.host.calls("remote.put"), 1, "the one refused call");
    assert!(lk(&r.host).put.is_empty() && lk(&r.host).dirs.is_empty());
    assert!(r.host.typed("h1").is_empty());
}

/// Rule 28's spirit for files: work asked while the link is down is told so at once, and a tab whose link ended
/// tells at once too; nothing waits for a link that may take 30 s to come back.
#[test]
fn file_work_asked_while_the_link_is_down_or_ended_is_refused_at_once() {
    let r = rig();
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() == LinkState::Down);
    let (slot, done) = caught::<Fetched>();
    r.live.send_errand(Errand::Fetch {
        texts: vec!["a.txt".into()],
        done,
    });
    let Err(ErrandFail::Failed(why)) = answer(&slot) else {
        panic!("refused");
    };
    assert!(why.contains("down"), "{why}");
    let mut pty = r.pty;
    pty.kill();
    wait_for("the link ended", || r.live.link() == LinkState::Ended);
    let (slot, done) = caught::<Vec<String>>();
    r.live.send_errand(Errand::Put {
        files: Vec::new(),
        folders: Vec::new(),
        done,
    });
    assert!(matches!(answer(&slot), Err(ErrandFail::Failed(_))));
}
/// Remote sessions PR 6, rule 1207: the serve command for each host kind, as a table. A PC gets
/// `cmd /c "<path>" --serve-remote`, the one form both cmd and PowerShell login shells run and wait for; a path cmd
/// would strip the quotes of (`& < > ( ) @ ^ |`) or that either shell expands (`" % ! $` and a backquote) is refused,
/// except a leading `%LOCALAPPDATA%` or `$env:LOCALAPPDATA`, and so is a curly quote (rule 1208). A Mac's sh (and an
/// unknown kind) takes single quotes, where nothing expands.
#[test]
fn the_remote_command_table_quotes_each_hosts_shell() {
    let pc = Some(Os::Pc);
    let mac = Some(Os::Mac);
    for (kind, flare, want) in [
        (
            pc,
            r"C:\Users\max\AppData\Local\Flare\current\flare.exe",
            Some(r#"cmd /c "C:\Users\max\AppData\Local\Flare\current\flare.exe" --serve-remote"#),
        ),
        (
            pc,
            r"C:\Program Files\Flare\flare.exe",
            Some(r#"cmd /c "C:\Program Files\Flare\flare.exe" --serve-remote"#),
        ),
        (
            pc,
            r"D:\Tools\it's\flare.exe",
            Some(r#"cmd /c "D:\Tools\it's\flare.exe" --serve-remote"#),
        ),
        (
            pc,
            r"%LOCALAPPDATA%\StableFlare\current\FlareStable.exe",
            Some(r#"cmd /c "%LOCALAPPDATA%\StableFlare\current\FlareStable.exe" --serve-remote"#),
        ),
        // Rule 1208: PowerShell's name for the same folder, expanded and quoted by a PowerShell login shell.
        (
            pc,
            r"$env:LOCALAPPDATA\Flare\current\Flare.exe",
            Some(r#"cmd /c "$env:LOCALAPPDATA\Flare\current\Flare.exe" --serve-remote"#),
        ),
        (pc, "flare", Some(r#"cmd /c "flare" --serve-remote"#)),
        (pc, r"$env:LOCALAPPDATA\$x\flare.exe", None),
        (pc, r"C:\x$env:LOCALAPPDATA\flare.exe", None),
        // PowerShell ends a double-quoted string at a curly quote too (rule 1208): `calc` would run on its own.
        (pc, "C:\\x\u{201D}; calc; \u{201D}\\flare.exe", None),
        (pc, "C:\\x\u{201C}\\flare.exe", None),
        (pc, "C:\\x\u{201E}\\flare.exe", None),
        (pc, "C:\\x\u{2018}\\flare.exe", None),
        (pc, "%LOCALAPPDATA%\\x\u{201F}\\flare.exe", None),
        // Other letters outside ASCII are a path's own (a user named Jose with an accent).
        (
            pc,
            "C:\\Users\\Jos\u{E9}\\flare.exe",
            Some("cmd /c \"C:\\Users\\Jos\u{E9}\\flare.exe\" --serve-remote"),
        ),
        // cmd /c drops the quotes of a path with one of its special characters: the command would split.
        (pc, r"C:\Program Files (x86)\Flare\flare.exe", None),
        (pc, r"D:\Tools & Apps\flare.exe", None),
        (pc, r"C:\a@b\flare.exe", None),
        (pc, r"C:\a|b\flare.exe", None),
        (pc, r"C:\a<b>\flare.exe", None),
        (pc, r"C:\a!b\flare.exe", None),
        (pc, r"C:\a^b\flare.exe", None),
        (pc, r"C:\%USERPROFILE%\flare.exe", None),
        (pc, r"%USERPROFILE%\flare.exe", None),
        (pc, r"%LOCALAPPDATA%\%PATH%\flare.exe", None),
        (pc, r"C:\$env\flare.exe", None),
        (pc, r"C:\a`b\flare.exe", None),
        (pc, r#"C:\a"b\flare.exe"#, None),
        (
            mac,
            "/Applications/Flare.app/Contents/MacOS/flare",
            Some("'/Applications/Flare.app/Contents/MacOS/flare' --serve-remote"),
        ),
        (
            mac,
            "/Users/max/My Apps/$HOME/`x`/flare",
            Some("'/Users/max/My Apps/$HOME/`x`/flare' --serve-remote"),
        ),
        (
            None,
            "/opt/it's/flare",
            Some(r"'/opt/it'\''s/flare' --serve-remote"),
        ),
        (mac, "", None),
        (pc, "C:\\a\tb\\flare.exe", None),
    ] {
        assert_eq!(
            remote_command(kind, flare).as_deref(),
            want,
            "{kind:?} {flare}"
        );
    }
}

// ---- the link's edge cases (rule 1210) ----

/// Rule 1210: an attach the host answers `unavailable` right after the open (the new tab's shell is still starting) is
/// tried again on the same link, with no new connect.
#[test]
fn an_attach_the_host_cannot_take_yet_is_tried_again_on_the_same_link() {
    let host = FakeHost::default();
    lk(&host).attach_not_yet = 3;
    let r = rig_with(host, None);
    r.live_on();
    assert_eq!(r.host.calls("remote.attach"), 4);
    assert_eq!(lk(&r.host).connects, 1, "no second connect");
    assert_eq!(r.host.calls("remote.open"), 1);
    r.host.print("h1", b"ready\r\n");
    wait_for("the output", || r.text().contains("ready"));
}

/// Rule 1210: an attach still not taken after the patience drops the link, and the next link attaches.
#[test]
fn an_attach_still_unavailable_after_the_patience_drops_the_link_and_the_next_one_attaches() {
    let host = FakeHost::default();
    lk(&host).attach_not_yet = u32::MAX;
    let r = rig_with(host, None);
    wait_for("a second connect", || lk(&r.host).connects >= 2);
    lk(&r.host).attach_not_yet = 0;
    r.live_on();
    assert_eq!(r.host.calls("remote.open"), 1, "the tab is opened once");
    assert_eq!(lk(&r.host).tabs.len(), 1);
}

/// Rule 1210: the link breaks after the host opened the tab and before its answer came back. The open goes again with
/// the same open id on the next link, and the host answers with the tab it opened: one tab, not two.
#[test]
fn an_open_whose_answer_was_lost_opens_no_second_tab() {
    let host = FakeHost::default();
    lk(&host).lose_open_answers = 1;
    let r = rig_with(host, None);
    r.live_on();
    assert_eq!(r.live.host_tab().as_deref(), Some("h1"));
    assert_eq!(
        r.host.calls("remote.open"),
        2,
        "sent again after the lost answer"
    );
    assert_eq!(lk(&r.host).tabs.len(), 1, "no second tab on the host");
    let opens = lk(&r.host).opens.clone();
    let id = opens[0]["open_id"].as_str().expect("an open id");
    assert!(flare_ctl::remote::valid_open_id(id), "{id}");
    assert_eq!(
        opens[1]["open_id"], opens[0]["open_id"],
        "the same id again"
    );
    // Another tab has an id of its own.
    let other = rig();
    other.live_on();
    assert_ne!(lk(&other.host).opens[0]["open_id"], opens[0]["open_id"]);
}

/// Rule 1210: an older host refuses `open_id` as an unknown field; the viewer opens again without it, and the tab works.
#[test]
fn an_older_host_that_refuses_the_open_id_still_opens_the_tab() {
    let host = FakeHost::default();
    lk(&host).no_open_id = true;
    let r = rig_with(host, None);
    r.live_on();
    assert_eq!(r.live.host_tab().as_deref(), Some("h1"));
    let opens = lk(&r.host).opens.clone();
    assert_eq!(opens.len(), 2);
    assert!(opens[0].get("open_id").is_some());
    assert_eq!(opens[1], json!({"folder": "/Users/max/proj"}));
    assert_eq!(lk(&r.host).tabs.len(), 1);
}

/// Rule 1210: what is typed while the link is down is kept and reaches the host in order after the next attach, before
/// what is typed once the link is back.
#[test]
fn typing_while_the_link_is_down_is_sent_in_order_after_the_next_attach() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() == LinkState::Down);
    r.writer.write_all(b"one ").unwrap();
    std::thread::sleep(Duration::from_millis(30)); // sync-ok: test code only, never the app
    r.writer.write_all(b"two").unwrap();
    std::thread::sleep(Duration::from_millis(30)); // sync-ok: test code only, never the app
    lk(&r.host).refuse = false;
    wait_for("the kept typing", || r.host.typed("h1").len() >= 2);
    r.writer.write_all(b" three").unwrap();
    wait_for("the live typing", || r.host.typed("h1").len() >= 3);
    assert_eq!(
        r.host.typed("h1"),
        vec![
            Intent::Text("one ".into()),
            Intent::Text("two".into()),
            Intent::Text(" three".into()),
        ]
    );
    assert!(!r.text().contains("not sent"), "{:?}", r.text());
}

/// Rule 1210: typing older than the kept age when the link comes back is dropped, the rest is sent, and the tab says
/// in one line that some typing was not sent.
#[test]
fn typing_older_than_the_kept_age_is_dropped_and_the_tab_says_so() {
    let t = Timing {
        typing_kept: Duration::from_millis(300),
        ..fast()
    };
    let mut r = rig_timed(FakeHost::default(), None, t);
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() == LinkState::Down);
    r.writer.write_all(b"stale").unwrap();
    std::thread::sleep(Duration::from_millis(600)); // sync-ok: test code only, never the app
    r.writer.write_all(b"fresh").unwrap();
    lk(&r.host).refuse = false;
    wait_for("the fresh typing", || !r.host.typed("h1").is_empty());
    wait_for("the note", || r.text().contains("was not sent"));
    assert_eq!(r.host.typed("h1"), vec![Intent::Text("fresh".into())]);
    assert_eq!(r.text().matches("was not sent").count(), 1);
}

/// Rule 1210: typing over the cap while the link is down is dropped, with everything typed after it, and the tab says
/// so; nothing of it reaches the host.
#[test]
fn typing_over_the_cap_while_the_link_is_down_is_dropped_and_the_tab_says_so() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() == LinkState::Down);
    r.writer.write_all(b"kept").unwrap();
    std::thread::sleep(Duration::from_millis(30)); // sync-ok: test code only, never the app
    r.writer
        .write_all("x".repeat(KEPT_TYPING_MAX).as_bytes())
        .unwrap();
    std::thread::sleep(Duration::from_millis(30)); // sync-ok: test code only, never the app
    r.writer.write_all(b"after").unwrap();
    std::thread::sleep(Duration::from_millis(30)); // sync-ok: test code only, never the app
    lk(&r.host).refuse = false;
    wait_for("the note", || r.text().contains("was not sent"));
    wait_for("the kept typing", || !r.host.typed("h1").is_empty());
    assert_eq!(r.host.typed("h1"), vec![Intent::Text("kept".into())]);
}

/// Rule 1210: the host tab is gone when the link comes back: the tab ends, and what was typed meanwhile is typed
/// nowhere.
#[test]
fn typing_kept_for_a_host_tab_that_is_gone_is_typed_nowhere() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() == LinkState::Down);
    r.writer.write_all(b"rm -rf build").unwrap();
    std::thread::sleep(Duration::from_millis(30)); // sync-ok: test code only, never the app
    {
        let mut st = lk(&r.host);
        st.tabs.remove("h1");
        st.refuse = false;
    }
    wait_for("the end", || r.live.link() == LinkState::Ended);
    assert_eq!(r.host.calls("remote.input"), 0);
    assert_eq!(r.host.calls("remote.open"), 1, "no new tab to type into");
}

/// Rule 1210, the keep itself: order, the age dropping the oldest, the cap dropping the rest of the outage, one note.
#[test]
fn the_kept_typing_keeps_order_and_drops_old_and_over_the_cap_with_no_hole() {
    let t0 = Instant::now();
    let age = Duration::from_secs(30);
    let text = |s: &str| RemoteIntent::Text(s.into());
    let mut k = KeptTyping::default();
    k.keep(vec![text("a"), text("b")], &[t0, t0], t0, age);
    k.keep(vec![text("c")], &[], t0, age);
    assert_eq!(
        k.take(t0, age),
        (vec![text("a"), text("b"), text("c")], false)
    );
    assert_eq!(k.take(t0, age), (vec![], false), "taken once");

    let later = t0 + Duration::from_secs(20);
    k.keep(vec![text("old")], &[t0], t0, age);
    k.keep(vec![text("new")], &[later], later, age);
    assert_eq!(
        k.take(t0 + Duration::from_secs(40), age),
        (vec![text("new")], true)
    );

    k.keep(vec![text("first")], &[t0], t0, age);
    k.keep(vec![text(&"x".repeat(KEPT_TYPING_MAX))], &[t0], t0, age);
    k.keep(vec![text("then")], &[t0], t0, age);
    assert_eq!(k.take(t0, age), (vec![text("first")], true));
    k.keep(vec![text("next outage")], &[t0], t0, age);
    assert_eq!(k.take(t0, age), (vec![text("next outage")], false));

    k.keep(vec![text("gone")], &[t0], t0, age);
    k.clear();
    assert_eq!(k.take(t0, age), (vec![], false));
}

// ---- the opener finds its session again (rules 1307, 1308) ----

/// The tab's pty end, caught: `Some` once the tab ended as a shell that exits.
fn exits(r: &mut Rig) -> std::sync::mpsc::Receiver<Option<u32>> {
    let (tx, rx) = std::sync::mpsc::channel();
    r.pty.on_exit(Box::new(move |c| {
        let _ = tx.send(c);
    }));
    rx
}

/// Rule 1307: the host's Flare restarts and brings the session back under a new id. The tab's link gets `no_tab` for
/// the old id, asks `remote.find` with its open id once, follows the new id from a fresh snapshot and says so in one
/// line, after the snapshot. No new session is opened.
#[test]
fn a_no_tab_after_a_host_restart_finds_the_session_by_open_id_and_takes_a_snapshot() {
    let r = rig();
    r.live_on();
    r.host.print("h1", b"before\r\n");
    wait_for("before", || r.text().contains("before"));
    r.host.restart();
    wait_for("the new id", || r.live.host_tab().as_deref() == Some("h2"));
    r.live_on();
    r.host.print("h2", b"after\r\n");
    wait_for("after", || r.text().contains("after"));
    let line = restarted_line("mac");
    // Said once the found session's screen is quiet (`RESTART_LINE_QUIET`).
    wait_for("the restart line", || r.text().contains(&line));
    let t = r.text();
    assert_eq!(t.matches(&line).count(), 1, "{t:?}");
    assert!(
        t.rfind(&line) > t.rfind("before"),
        "the line comes after the new snapshot: {t:?}"
    );
    assert_eq!(r.host.calls("remote.find"), 1);
    assert_eq!(r.host.calls("remote.open"), 1, "no second session");
    assert_eq!(r.host.calls("remote.snapshot"), 2, "a fresh snapshot");
    assert_eq!(lk(&r.host).tabs.len(), 1);
}

/// Rule 1307: a restored tab (its host tab and its open id from `tabs.json`) finds its session after a host restart
/// that came while this Flare was away.
#[test]
fn a_restored_tab_finds_its_session_after_a_host_restart_while_away() {
    let host = FakeHost::default();
    {
        let mut st = lk(&host);
        st.tabs.insert(
            "h9".into(),
            HostTab {
                out: b"still here\r\n".to_vec(),
                ..HostTab::default()
            },
        );
        st.next = 9;
        st.open_ids.insert("o-1".into(), "h9".into());
    }
    host.restart();
    let live = flare_term::remote_pty::RemoteLive::new(Some("h9".into()), 4, Some("o-1".into()));
    let r = rig_live(host, live, fast());
    wait_for("the new id", || r.live.host_tab().as_deref() == Some("h10"));
    r.live_on();
    wait_for("the screen", || r.text().contains("still here"));
    wait_for("the restart line", || {
        r.text().contains(&restarted_line("mac"))
    });
    assert_eq!(r.host.calls("remote.open"), 0);
}

/// Rule 1308: the session's shell exited on the host, so `remote.find` finds nothing. The tab stays, with one red line,
/// and its link ends; the tab is not ended as a shell that exits (its line would go with it).
#[test]
fn an_ended_answer_leaves_the_tab_with_its_line() {
    let mut r = rig();
    let ended = exits(&mut r);
    r.live_on();
    lk(&r.host).tabs.remove("h1");
    wait_for("the end", || r.live.link() == LinkState::Ended);
    wait_for("the line", || r.text().contains(&ended_line("mac")));
    assert_eq!(r.text().matches(&ended_line("mac")).count(), 1);
    assert_eq!(r.host.calls("remote.find"), 1);
    assert!(
        ended.recv_timeout(Duration::from_millis(200)).is_err(), // sync-ok: test code only, never the app
        "the tab stays to show its line"
    );
    assert_eq!(r.host.calls("remote.open"), 1, "nothing opened again");
}

/// Rule 1307: an older host has no `remote.find` (`unknown_method`): the tab ends as before, with no line.
#[test]
fn an_older_host_without_find_ends_the_tab_as_before() {
    let mut r = rig();
    let ended = exits(&mut r);
    r.live_on();
    {
        let mut st = lk(&r.host);
        st.no_find = true;
        st.tabs.remove("h1");
    }
    assert!(ended.recv_timeout(Duration::from_secs(5)).is_ok()); // sync-ok: test code only, never the app
    wait_for("the end", || r.live.link() == LinkState::Ended);
    assert!(!r.text().contains("was ended"), "{:?}", r.text());
    assert_eq!(r.host.calls("remote.find"), 1);
}

/// Rule 1307: what was typed while the link was down was for the lost tab: it is never typed into the found one. What
/// is typed after goes there.
#[test]
fn kept_typing_is_never_sent_to_the_found_tab() {
    let mut r = rig();
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.cut();
    wait_for("the link down", || r.live.link() == LinkState::Down);
    r.writer.write_all(b"rm -rf build").unwrap();
    std::thread::sleep(Duration::from_millis(30)); // sync-ok: test code only, never the app
    r.host.restart();
    lk(&r.host).refuse = false;
    wait_for("the new id", || r.live.host_tab().as_deref() == Some("h2"));
    r.live_on();
    r.writer.write_all(b"ls").unwrap();
    wait_for("the new typing", || !r.host.typed("h2").is_empty());
    assert_eq!(r.host.typed("h2"), vec![Intent::Text("ls".into())]);
}

/// Rule 1307: a find the host cannot answer yet (it is still restoring its tabs) is asked again on the same link; the
/// tab never ends for it.
#[test]
fn a_find_the_host_cannot_answer_yet_is_asked_again_on_the_same_link() {
    let r = rig();
    r.live_on();
    lk(&r.host).find_not_yet = 3;
    r.host.restart();
    wait_for("the new id", || r.live.host_tab().as_deref() == Some("h2"));
    r.live_on();
    assert_eq!(r.host.calls("remote.find"), 4);
    assert!(!r.text().contains("was ended"), "{:?}", r.text());
}

/// Rule 1307: a find still refused after the patience never ends the tab: the link is tried again later, and finds it
/// then.
#[test]
fn a_find_refused_past_the_patience_tries_the_link_again_and_never_ends_the_tab() {
    let r = rig();
    r.live_on();
    lk(&r.host).find_not_yet = u32::MAX;
    r.host.restart();
    wait_for("a later link", || lk(&r.host).connects >= 3);
    assert_ne!(r.live.link(), LinkState::Ended);
    lk(&r.host).find_not_yet = 0;
    wait_for("the new id", || r.live.host_tab().as_deref() == Some("h2"));
    r.live_on();
    assert!(!r.text().contains("was ended"), "{:?}", r.text());
}

// ---- rule 1392: typing's echo, fast ----

fn echoing(after_ms: u64) -> FakeHost {
    let h = FakeHost::default();
    lk(&h).echo_after = Some(Duration::from_millis(after_ms));
    h
}

/// Waits until the tab shows `n` copies of `c`; how long that took.
fn echo_of(r: &Rig, c: char, n: usize) -> Duration {
    let t = Instant::now();
    while r.text().matches(c).count() < n {
        assert!(
            t.elapsed() < Duration::from_secs(5),
            "no echo: {:?}",
            r.text()
        );
        std::thread::sleep(Duration::from_micros(200)); // sync-ok: test code only, never the app
    }
    t.elapsed()
}

/// The host's events from the last `input` on, up to the first echo after it.
fn to_the_echo(host: &FakeHost) -> Vec<&'static str> {
    let ev = lk(host).events.clone();
    let i = ev.iter().rposition(|e| *e == "input").expect("an input");
    let j = ev[i..]
        .iter()
        .position(|e| *e == "echo")
        .map_or(ev.len(), |j| i + j);
    ev[i..j].to_vec()
}

fn outputs_between(host: &FakeHost, from: Instant, to: Instant) -> usize {
    let st = lk(host);
    st.calls
        .iter()
        .zip(&st.call_at)
        .filter(|(c, at)| *c == "remote.output" && **at >= from && **at < to)
        .count()
}

/// Rule 1392: after a key the host took, the output is polled every few ms until its echo comes (here 60 ms later),
/// where the polls used to wait 30 ms (three polls at most); an idle tab polls as slowly as before, fast polls or not.
#[test]
fn after_a_key_the_output_is_polled_fast_until_its_echo_and_idle_stays_slow() {
    let host = echoing(60);
    let mut r = rig_timed(host, None, Timing::default());
    r.live_on();
    std::thread::sleep(Duration::from_millis(600)); // sync-ok: test code only, the polls reach their slowest
    let t = Instant::now();
    let idle = outputs_between(&r.host, t - Duration::from_millis(250), t);
    assert!(idle <= 2, "idle: {idle} polls in 250 ms");
    r.writer.write_all(b"q").unwrap();
    echo_of(&r, 'q', 1);
    let polls = to_the_echo(&r.host)
        .iter()
        .filter(|e| **e == "output")
        .count();
    assert!(
        polls >= 6,
        "fast polls while the echo was on its way: {:?}",
        to_the_echo(&r.host)
    );
    // Once the echo is in, the polls slow down as before: a fast poll never shortens the idle back-off.
    std::thread::sleep(Duration::from_millis(1300)); // sync-ok: test code only, the idle back-off
    let t = Instant::now();
    let idle = outputs_between(&r.host, t - Duration::from_millis(1000), t);
    assert!(idle <= 5, "{idle} polls in an idle second");
}

/// Rule 1392: a held key (30 a second for 3 s) over a link with the host's real rates: no call is refused, the link
/// never drops, every key's echo arrives, and no second of calls passes the host's 100.
#[test]
fn a_held_key_stays_under_the_hosts_rates_and_the_link_stays_up() {
    let host = echoing(5);
    {
        let mut st = lk(&host);
        st.rates = Some(HashMap::new());
        st.latency = Duration::from_millis(1);
    }
    let mut r = rig_timed(host, None, Timing::default());
    r.live_on();
    let keys = 90;
    for _ in 0..keys {
        r.writer.write_all(b"z").unwrap();
        std::thread::sleep(Duration::from_millis(33)); // sync-ok: test code only, a key's repeat
    }
    echo_of(&r, 'z', keys);
    let st = lk(&r.host);
    assert_eq!(st.rate_limited, 0, "no call refused");
    assert_eq!(st.connects, 1, "the link never dropped");
    let at = &st.call_at;
    let most = (0..at.len())
        .map(|i| {
            at[i..]
                .iter()
                .take_while(|u| **u < at[i] + Duration::from_secs(1))
                .count()
        })
        .max()
        .unwrap_or(0);
    println!("a held key: at most {most} calls in one second");
    assert!(most <= 100, "{most} calls in one second");
}

/// Rule 1392: while a key waits for its echo the status poll waits, and it is asked again once the echo is in; a key
/// whose echo never comes holds it off half a second at most.
#[test]
fn the_status_poll_waits_while_a_key_waits_for_its_echo() {
    let host = echoing(60);
    lk(&host).states = Some(HashMap::new());
    let t = Timing {
        status_every: Duration::from_millis(5),
        poll_fast: Duration::from_millis(2),
        fast_for: Duration::from_secs(3),
        ..fast()
    };
    let mut r = rig_timed(host, None, t);
    r.live_on();
    wait_for("the status polls", || r.host.calls("remote.status") >= 2);
    r.writer.write_all(b"q").unwrap();
    echo_of(&r, 'q', 1);
    assert!(
        !to_the_echo(&r.host).contains(&"status"),
        "{:?}",
        to_the_echo(&r.host)
    );
    let after = r.host.calls("remote.status");
    wait_for("the status after the echo", || {
        r.host.calls("remote.status") > after
    });
    // No echo at all: the status is still asked, about half a second after the key.
    lk(&r.host).echo_after = None;
    let n = r.host.calls("remote.status");
    let t = Instant::now();
    r.writer.write_all(b"x").unwrap();
    wait_for("the status despite the key", || {
        r.host.calls("remote.status") > n
    });
    let waited = t.elapsed();
    assert!(
        waited >= Duration::from_millis(300) && waited < Duration::from_secs(2),
        "{waited:?}"
    );
}

/// Rule 1392: a key whose echo never comes keeps the polls fast for `fast_for` only; after that they back off as an
/// idle tab's do.
#[test]
fn a_key_with_no_echo_polls_fast_only_for_a_while() {
    let mut r = rig_timed(FakeHost::default(), None, Timing::default());
    r.live_on();
    std::thread::sleep(Duration::from_millis(600)); // sync-ok: test code only, the polls reach their slowest
    r.writer.write_all(b"q").unwrap();
    wait_for("the key", || !lk(&r.host).input_at.is_empty());
    let sent = *lk(&r.host).input_at.last().unwrap();
    std::thread::sleep(Duration::from_millis(450)); // sync-ok: test code only, past the fast window
    let fast = outputs_between(&r.host, sent, sent + Duration::from_millis(100));
    let after = outputs_between(
        &r.host,
        sent + Duration::from_millis(200),
        sent + Duration::from_millis(450),
    );
    assert!(fast >= 6, "fast polls right after the key: {fast}");
    assert!(
        after <= 5,
        "{after} polls in 250 ms once the fast window ended"
    );
}

/// Rule 1392: a click is no key: it has no echo to wait for, so it starts no fast polls and holds no status poll off.
#[test]
fn a_click_starts_no_fast_polls_and_holds_no_status_poll() {
    let host = echoing(60);
    lk(&host).states = Some(HashMap::new());
    let t = Timing {
        status_every: Duration::from_millis(5),
        poll_fast: Duration::from_millis(1),
        fast_for: Duration::from_secs(3),
        ..fast()
    };
    let mut r = rig_timed(host, None, t);
    r.live_on();
    wait_for("the status polls", || r.host.calls("remote.status") >= 2);
    r.writer.write_all(b"\x1b[<0;5;3M\x1b[<0;5;3m").unwrap();
    wait_for("the click", || r.host.typed("h1").len() >= 2);
    let n = r.host.calls("remote.status");
    let t = Instant::now();
    wait_for("the status after the click", || {
        r.host.calls("remote.status") > n
    });
    // A key would hold it off for half a second (`PUT_OFF_MAX`).
    let waited = t.elapsed();
    assert!(waited < Duration::from_millis(250), "{waited:?}");
}

/// Rule 1392, the measurement: a key's time to its echo with the polls as they were (30 ms after typing) and as they
/// are now (fast until the echo), over a fake link with a round trip of 2 ms and of 20 ms, and a host whose shell
/// echoes 3 ms or 30 ms after the key. Printed, not asserted:
/// `cargo test -p flare --bin flare key_to_echo -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, run by hand"]
fn key_to_echo_before_and_after() {
    let before = Timing {
        fast_for: Duration::ZERO,
        ..Timing::default()
    };
    for (rtt, shell) in [(2u64, 3u64), (2, 30), (20, 3), (20, 30)] {
        for (name, t) in [("before", before), ("after", Timing::default())] {
            let host = echoing(shell);
            lk(&host).latency = Duration::from_millis(rtt);
            let mut r = rig_timed(host, None, t);
            r.live_on();
            let mut took: Vec<u32> = Vec::new();
            for n in 1..=40 {
                std::thread::sleep(Duration::from_millis(180)); // sync-ok: test code only, a typist's gap
                r.writer.write_all(b"q").unwrap();
                took.push(u32::try_from(echo_of(&r, 'q', n).as_micros()).unwrap());
            }
            took.sort_unstable();
            println!(
                "rtt {rtt} ms, echo {shell} ms, {name}: key to echo p50 {} ms, p95 {} ms, max {} ms ({} output polls)",
                crate::remote_timing::percentile_ms(&took, 50),
                crate::remote_timing::percentile_ms(&took, 95),
                crate::remote_timing::percentile_ms(&took, 100),
                r.host.calls("remote.output"),
            );
        }
    }
}

// ---- a machine that stops answering (rules 1613 to 1615) ----

/// Rules 1613 and 1615 over a whole link: the host's Flare is paused (the link comes up, every call is the serve
/// process's `unavailable`). The tab says so in its terminal and is marked silent; once the host answers, the tab shows
/// the host's screen anew and its status, the same word as before, reaches the window again.
#[test]
fn a_paused_hosts_tab_says_so_and_comes_back_by_itself() {
    let t = Timing {
        silence: crate::remote_silence::Times {
            look_every: Duration::from_millis(20),
            silent_after: Duration::from_millis(400),
            tell_after: Duration::from_millis(800),
        },
        ..fast()
    };
    let host = FakeHost::default();
    lk(&host).states = Some(HashMap::new());
    let r = rig_timed(host, None, t);
    r.live_on();
    wait_for("a tab of the host", || r.live.host_tab().is_some());
    let tab = r.live.host_tab().unwrap();
    lk(&r.host).states = Some(HashMap::from([(tab, "working".to_string())]));
    wait_for("the status", || {
        r.live.take_status().is_some_and(|s| s.state == "working")
    });
    std::thread::sleep(Duration::from_millis(600)); // sync-ok: test code only
    assert!(!r.live.silent(), "a host that answers is not silent");

    lk(&r.host).paused = true;
    wait_for("the silence", || r.live.silent());
    wait_for("the line", || r.text().contains("mac is not responding."));
    wait_for("the one notification", || r.live.take_silence().tell);
    let snapshots = lk(&r.host).snapshots.len();

    lk(&r.host).paused = false;
    wait_for("the answer", || !r.live.silent());
    wait_for("a new screen", || lk(&r.host).snapshots.len() > snapshots);
    wait_for("the same word again", || {
        r.live.take_status().is_some_and(|s| s.state == "working")
    });
    assert_eq!(r.text().matches("is not responding").count(), 1);
}

/// Rules 1210 and 1615: typing lost in the silence is told in the tab, and the screen drawn anew after it never wipes
/// that line.
#[test]
fn what_the_link_says_after_a_silence_stays_on_the_screen() {
    let t = Timing {
        silence: crate::remote_silence::Times {
            look_every: Duration::from_millis(20),
            silent_after: Duration::from_millis(400),
            tell_after: Duration::from_secs(60),
        },
        typing_kept: Duration::from_millis(50),
        ..fast()
    };
    let mut r = rig_timed(FakeHost::default(), None, t);
    r.live_on();
    wait_for("a tab of the host", || r.live.host_tab().is_some());
    lk(&r.host).paused = true;
    wait_for("the line", || r.text().contains("mac is not responding."));
    r.writer.write_all(b"lost").unwrap();
    std::thread::sleep(Duration::from_millis(200)); // sync-ok: test code only, the typing gets too old
    lk(&r.host).paused = false;
    wait_for("the answer", || !r.live.silent());
    wait_for("the note", || r.text().contains("was not sent"));
    std::thread::sleep(Duration::from_millis(300)); // sync-ok: test code only, several looks and polls
    let text = r.text();
    let drawn = text.rfind("\x1b[2J").expect("a screen drawn anew");
    assert!(drawn > text.find("is not responding").unwrap());
    assert!(text.rfind("was not sent").unwrap() > drawn, "{text:?}");
}

/// Only a session picked from the host's past sessions says so: an older host refuses a param it does not know.
#[test]
fn an_open_says_past_only_for_a_picked_session() {
    let mut spec = RemoteSpec {
        machine: "mac".into(),
        folder: "/work".into(),
        resume: Some("3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f".into()),
        past: None,
        live: flare_term::remote_pty::RemoteLive::default(),
    };
    let p = open_params(&spec, Some("o-1"));
    assert!(p.get("past").is_none() && p.get("account").is_none());
    spec.past = Some(flare_term::remote_pty::PastPick::default());
    let p = open_params(&spec, Some("o-1"));
    assert_eq!(p["past"], true);
    assert!(p.get("account").is_none());
    spec.past = Some(flare_term::remote_pty::PastPick {
        account: Some("3fa9c2d1".into()),
    });
    assert_eq!(open_params(&spec, None)["account"], "3fa9c2d1");
}

/// An open that reaches a host which still brings its saved tabs back goes again with the same id, and does not end the
/// viewer's tab.
#[test]
fn an_open_a_restoring_host_refuses_goes_again_with_its_id() {
    let host = FakeHost::default();
    lk(&host).restoring = 1;
    let r = rig_with(host, None);
    r.live_on();
    let opens = lk(&r.host).opens.clone();
    assert_eq!(opens.len(), 2);
    assert_eq!(opens[0]["open_id"], opens[1]["open_id"]);
    assert_eq!(lk(&r.host).tabs.len(), 1);
}

// ---- rule 2078: a close the host did not hear is told later ----

/// The remembered closes over the fake host, trying again every few ms.
fn closes_at(dir: &Path, host: &FakeHost) -> Arc<Closes> {
    Closes::new(
        dir,
        Arc::new(FakeConnector {
            host: host.clone(),
            conns: AtomicU64::new(1000),
        }),
        remote_closes::Times {
            own_link: Duration::from_secs(5),
            first: Duration::from_millis(20),
            longest: Duration::from_millis(80),
            call: Duration::from_secs(1),
            open_may_land: Duration::from_secs(120),
        },
    )
}

/// A host with one session, `h3`, that open id `o-1` made.
fn host_with_o1() -> FakeHost {
    let host = FakeHost::default();
    {
        let mut st = lk(&host);
        st.next = 3;
        st.tabs.insert("h3".into(), HostTab::default());
        st.open_ids.insert("o-1".into(), "h3".into());
    }
    host
}

fn o1(host_tab: Option<&str>) -> flare_term::remote_pty::RemoteLive {
    flare_term::remote_pty::RemoteLive::new(host_tab.map(str::to_string), 0, Some("o-1".into()))
}

/// What the window does with a close: written down, then the pty ends.
fn close(r: &mut Rig, c: &Closes) {
    c.add("mac", "o-1", r.live.host_tab().is_some());
    r.pty.kill();
}

/// The case of 2026-12-28: the host started again and could not be reached while its tabs were closed on the other PC.
#[test]
fn a_tab_closed_while_its_host_was_away_ends_there_once_it_is_back() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with_o1();
    let c = closes_at(dir.path(), &host);
    c.start(Vec::new());
    let mut r = rig_kept(host, o1(Some("h3")), fast(), true, Some(Arc::clone(&c)));
    r.live_on();
    lk(&r.host).refuse = true;
    r.host.restart();
    wait_for("the link down", || r.live.link() == LinkState::Down);
    close(&mut r, &c);
    wait_for("the worker's end", || r.live.link() == LinkState::Ended);
    std::thread::sleep(Duration::from_millis(100)); // sync-ok: test code only, some tries that fail
    assert_eq!(c.pending().len(), 1, "no try reached the host");
    assert!(lk(&r.host).tabs.contains_key("h4"), "it still runs there");
    lk(&r.host).refuse = false;
    wait_for("the close", || lk(&r.host).closed == ["h4"]);
    wait_for("the end of the list", || c.pending().is_empty());
}

/// Flare quit before the host was back: the next run tells it.
#[test]
fn a_close_not_delivered_goes_out_after_a_restart_of_this_flare() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with_o1();
    lk(&host).refuse = true;
    let c = closes_at(dir.path(), &host);
    // Never started: the quit alone writes it.
    c.add("mac", "o-1", true);
    c.flush();
    lk(&host).refuse = false;
    let again = closes_at(dir.path(), &host);
    again.start(Vec::new());
    wait_for("the close", || lk(&host).closed == ["h3"]);
    wait_for("the end of the list", || again.pending().is_empty());
    again.flush();
    let third = closes_at(dir.path(), &host);
    third.add("mac", "o-9", true);
    third.flush();
    assert_eq!(third.pending().len(), 1, "o-1 is not in the file any more");
}

/// A saved close never ends the session of a tab that is open here.
#[test]
fn a_tab_open_here_wins_over_a_remembered_close() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with_o1();
    let c = closes_at(dir.path(), &host);
    c.add("mac", "o-1", true);
    c.add("mac", "o-2", true);
    c.flush();
    let again = closes_at(dir.path(), &host);
    again.start(vec!["o-1".into()]);
    wait_for("o-2 told", || {
        host.calls("remote.find") == 1 && again.pending().is_empty()
    });
    assert!(lk(&host).tabs.contains_key("h3"));
    assert_eq!(host.calls("remote.close"), 0);
}

/// The quit and a link that breaks write nothing down, and nothing ends.
#[test]
fn a_quit_or_a_broken_link_ends_no_session() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with_o1();
    let c = closes_at(dir.path(), &host);
    c.start(Vec::new());
    let mut r = rig_kept(host, o1(Some("h3")), fast(), true, Some(Arc::clone(&c)));
    r.live_on();
    r.host.cut();
    wait_for("a second link", || lk(&r.host).connects >= 2);
    r.live_on();
    r.pty.leave();
    wait_for("the worker's end", || r.live.link() == LinkState::Ended);
    std::thread::sleep(Duration::from_millis(100)); // sync-ok: test code only
    assert!(c.pending().is_empty());
    assert_eq!(r.host.calls("remote.close"), 0);
    assert!(lk(&r.host).tabs.contains_key("h3"));
}

/// A host that still brings its tabs back says `unavailable`: the close waits for it, on the closed tab's own link too.
#[test]
fn a_close_while_the_host_restores_its_tabs_is_told_when_they_are_back() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with_o1();
    lk(&host).find_not_yet = u32::MAX;
    let c = closes_at(dir.path(), &host);
    c.start(Vec::new());
    let mut r = rig_kept(host, o1(Some("h-old")), fast(), true, Some(Arc::clone(&c)));
    wait_for("the look for it", || r.host.calls("remote.find") >= 1);
    close(&mut r, &c);
    wait_for("the worker's end", || r.live.link() == LinkState::Ended);
    assert_eq!(c.pending().len(), 1);
    lk(&r.host).find_not_yet = 0;
    wait_for("the close", || lk(&r.host).closed == ["h3"]);
}

/// The open's answer was lost, so the tab never knew its host tab: its close still ends what the open made.
#[test]
fn a_close_after_a_lost_open_answer_ends_the_session_it_made() {
    let dir = tempfile::tempdir().unwrap();
    let host = FakeHost::default();
    lk(&host).lose_open_answers = 1;
    let slow = Timing {
        backoff_min: Duration::from_secs(2),
        ..fast()
    };
    let c = closes_at(dir.path(), &host);
    c.start(Vec::new());
    let mut r = rig_kept(host, o1(None), slow, true, Some(Arc::clone(&c)));
    wait_for("the link down", || r.live.link() == LinkState::Down);
    assert_eq!(r.live.host_tab(), None);
    close(&mut r, &c);
    wait_for("the close", || lk(&r.host).closed == ["h1"]);
    wait_for("the end of the list", || c.pending().is_empty());
}

/// "Not there" is not believed yet for an open that was never answered: it can still land on the host.
#[test]
fn an_open_that_lands_after_its_close_is_ended_too() {
    let dir = tempfile::tempdir().unwrap();
    let host = FakeHost::default();
    let c = closes_at(dir.path(), &host);
    c.start(Vec::new());
    c.add("mac", "o-1", false);
    c.free("o-1");
    wait_for("some looks", || host.calls("remote.find") >= 2);
    assert_eq!(c.pending().len(), 1);
    {
        let mut st = lk(&host);
        st.tabs.insert("h3".into(), HostTab::default());
        st.open_ids.insert("o-1".into(), "h3".into());
    }
    wait_for("the close", || lk(&host).closed == ["h3"]);
}

/// The link breaks under the close itself.
#[test]
fn a_close_the_link_broke_under_is_told_again() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with_o1();
    let c = closes_at(dir.path(), &host);
    c.start(Vec::new());
    let slow = Timing {
        poll_max: Duration::from_secs(1),
        poll_min: Duration::from_secs(1),
        ..fast()
    };
    let mut r = rig_kept(host, o1(Some("h3")), slow, true, Some(Arc::clone(&c)));
    r.live_on();
    // The worker waits for its next poll: the first call over the dead link is the close.
    std::thread::sleep(Duration::from_millis(50)); // sync-ok: test code only
    r.host.cut();
    close(&mut r, &c);
    wait_for("the close", || lk(&r.host).closed == ["h3"]);
    wait_for("the end of the list", || c.pending().is_empty());
}

/// Seven tabs closed at once while the host was away go over one link.
#[test]
fn many_closes_for_one_machine_go_over_one_link() {
    let dir = tempfile::tempdir().unwrap();
    let host = FakeHost::default();
    {
        let mut st = lk(&host);
        for i in 0..7 {
            st.tabs.insert(format!("h{i}"), HostTab::default());
            st.open_ids.insert(format!("o-{i}"), format!("h{i}"));
        }
        st.tabs.insert("h-other".into(), HostTab::default());
    }
    let c = closes_at(dir.path(), &host);
    for i in 0..7 {
        c.add("mac", &format!("o-{i}"), true);
    }
    c.flush();
    let again = closes_at(dir.path(), &host);
    again.start(Vec::new());
    wait_for("the end of the list", || {
        again.pending().is_empty() && lk(&host).closed.len() == 7
    });
    assert_eq!(lk(&host).connects, 1);
    assert!(
        lk(&host).tabs.contains_key("h-other"),
        "only what was closed"
    );
}

/// A tab whose link reaches the machine lets the waiting closes go at once.
#[test]
fn a_link_that_reaches_the_machine_sends_the_waiting_closes_now() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with_o1();
    lk(&host).refuse = true;
    let c = Closes::new(
        dir.path(),
        Arc::new(FakeConnector {
            host: host.clone(),
            conns: AtomicU64::new(1000),
        }),
        remote_closes::Times {
            first: Duration::from_secs(600),
            ..remote_closes::Times::default()
        },
    );
    c.start(Vec::new());
    c.add("mac", "o-1", true);
    c.free("o-1");
    lk(&host).refuse = false;
    let other = flare_term::remote_pty::RemoteLive::new(None, 0, Some("o-2".into()));
    let r = rig_kept(host, other, fast(), true, Some(Arc::clone(&c)));
    wait_for("the close", || lk(&r.host).closed == ["h3"]);
    r.live_on();
}

/// An older host gives a tab id again after a restart: a late close by id could end another session, so none goes.
#[test]
fn an_older_host_is_never_told_late_by_tab_id() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_with_o1();
    lk(&host).no_find = true;
    let c = closes_at(dir.path(), &host);
    c.start(Vec::new());
    c.add("mac", "o-1", true);
    c.free("o-1");
    wait_for("the end of the list", || c.pending().is_empty());
    assert_eq!(host.calls("remote.close"), 0);
}

/// The host is asked without starting a Flare there.
#[test]
fn a_quiet_link_never_starts_a_flare_on_the_host() {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let ssh = v(&["ssh", "--", "pc", "cmd /c \"C:\\f.exe\" --serve-remote"]);
    assert_eq!(
        no_start_argv(&ssh, false),
        v(&[
            "ssh",
            "--",
            "pc",
            "cmd /c \"C:\\f.exe\" --serve-remote --no-start"
        ])
    );
    let own = v(&["flare", "--serve-remote"]);
    assert_eq!(
        no_start_argv(&own, true),
        v(&["flare", "--serve-remote", "--no-start"])
    );
}
