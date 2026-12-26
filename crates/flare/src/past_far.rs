//! The past sessions, the places and the folders of a linked computer, on this side: what the history search and the
//! folder window ask it, over links that stay up while they are open.
//!
//! A [`FarDesk`] is one window's line to one computer. Every ask runs on a thread of its own (rule 34) and answers with
//! its number: only the newest ask of each kind is answered, so a slow answer never takes the place of a newer one. An
//! older Flare there, which does not know the method, is a normal answer ([`FarAnswer::Older`]) and no failure.
//!
//! What the other computer says is read and never trusted: ids, paths and account ids must have their form, text is
//! cleaned and cut, counts are bounded. Titles and messages are in the answers only: no log line has them, and
//! [`FarMsg`] prints its kind alone.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use flare_agent::signal::is_session_id;
use flare_convo::search::{Query, marked};
use flare_ctl::remote::{SESSIONS_MAX, SESSIONS_TIME, SESSIONS_WORDS_MAX};
use flare_ctl::text::clean_text;
use flare_ctl::{Method, code};
use serde_json::{Value, json};

use crate::past_sessions::{AGENT, Held, PastSession, Want, Why, add_newest};
use crate::places::Place;
use crate::remote_folder::{LIST_LIMIT, Listing, failure_words, parse_listing, unreachable_line};
use crate::remote_link::{Connector, Link, LinkError};
use crate::remote_status::host_folder;

/// The links a desk has at most: a new search goes over the second one while the first still waits for the old answer.
const LINKS_MAX: usize = 2;
/// How long the keys must rest before words are sent.
const REST: Duration = Duration::from_millis(150);
/// Waits are cut in pieces this long, so an ask that is no longer the newest ends soon.
const SLICE: Duration = Duration::from_millis(25);
/// The longest folder and branch shown, as this computer's own sessions have them.
const SHOWN_MAX: usize = 300;
const BRANCH_MAX: usize = 100;
/// No session is older: a wrong age must not take the clock out of its range.
const AGE_MAX: u64 = 100 * 365 * 24 * 3600;

/// What to ask the computer.
#[derive(Clone)]
pub enum FarAsk {
    Sessions(Want),
    Places,
    /// The names in a folder; `None` is its home.
    Folder(Option<String>),
}

impl FarAsk {
    fn kind(&self) -> usize {
        match self {
            FarAsk::Sessions(_) => 0,
            FarAsk::Places => 1,
            FarAsk::Folder(_) => 2,
        }
    }

    fn method(&self) -> Method {
        match self {
            FarAsk::Sessions(_) => Method::RemoteSessions,
            FarAsk::Places => Method::RemotePlaces,
            FarAsk::Folder(_) => Method::RemoteLs,
        }
    }

    fn typed(&self) -> bool {
        matches!(self, FarAsk::Sessions(w) if w.words.is_some())
    }

    /// How long the window waits before it says that the computer does not answer. A look through many sessions has
    /// its own time on top.
    fn limit(&self) -> Duration {
        match self {
            FarAsk::Sessions(_) => LIST_LIMIT + SESSIONS_TIME,
            _ => LIST_LIMIT,
        }
    }
}

/// The sessions of a computer, the newest first.
pub struct FarSessions {
    pub sessions: Vec<PastSession>,
    /// There can be older ones.
    pub more: bool,
    /// The start of a very long session was not searched.
    pub cut: bool,
    /// The time ran out there: some are missing.
    pub late: bool,
}

pub enum FarAnswer {
    Sessions(FarSessions),
    Places(Vec<Place>),
    Folder(Listing),
    /// The Flare there is older and does not know this. One quiet line, never an error.
    Older,
    /// It has too much to do now; the same ask works in a moment.
    Busy,
    /// The one line that says why there is no answer.
    Failed(String),
}

impl FarAnswer {
    fn kind(&self) -> &'static str {
        match self {
            FarAnswer::Sessions(_) => "FarAnswer::Sessions",
            FarAnswer::Places(_) => "FarAnswer::Places",
            FarAnswer::Folder(_) => "FarAnswer::Folder",
            FarAnswer::Older => "FarAnswer::Older",
            FarAnswer::Busy => "FarAnswer::Busy",
            FarAnswer::Failed(_) => "FarAnswer::Failed",
        }
    }
}

/// The answer to ask `seq` (what [`FarDesk::ask`] gave). It prints its kind only, never what was said.
pub struct FarMsg {
    pub seq: u64,
    pub answer: FarAnswer,
}

impl std::fmt::Debug for FarMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.answer.kind(), self.seq)
    }
}

/// A link to call over, and whether it was up before.
type Ready = (Box<dyn Link>, bool);

#[derive(Default)]
struct Links {
    idle: Vec<Box<dyn Link>>,
    /// The links there are, the idle ones and those at work.
    all: usize,
}

struct Shared {
    connector: Arc<dyn Connector>,
    machine: String,
    name: String,
    /// This desk's searches there: a newer one ends the older one.
    search: String,
    links: Mutex<Links>,
    freed: Condvar,
    /// The newest ask of each kind.
    newest: [AtomicU64; 3],
    closed: AtomicBool,
    post: Arc<dyn Fn(FarMsg) + Send + Sync>,
}

/// A window's line to one computer. Dropping it ends its links and its answers.
pub struct FarDesk {
    shared: Arc<Shared>,
    /// For the tests: how long each ask waits.
    limit: Option<Duration>,
}

impl Drop for FarDesk {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        // Ending ssh takes a moment: not on the UI thread.
        let idle = std::mem::take(&mut self.shared.links().idle);
        if !idle.is_empty() {
            let _ = std::thread::Builder::new()
                .name("flare-far-end".into())
                .spawn(move || drop(idle));
        }
    }
}

impl FarDesk {
    /// Nothing is asked and no link is made before the first [`FarDesk::ask`]. `machine` is the computer's id and
    /// `name` its name for the lines. `post` is called from the desk's threads.
    pub fn new(
        connector: Arc<dyn Connector>,
        machine: &str,
        name: &str,
        post: Arc<dyn Fn(FarMsg) + Send + Sync>,
    ) -> FarDesk {
        FarDesk {
            shared: Arc::new(Shared {
                connector,
                machine: machine.to_string(),
                name: name.to_string(),
                search: flare_term::session::new_ctl_token(),
                links: Mutex::new(Links::default()),
                freed: Condvar::new(),
                newest: Default::default(),
                closed: AtomicBool::new(false),
                post,
            }),
            limit: None,
        }
    }

    /// Another time to wait for each ask, for the tests.
    pub fn limited(mut self, limit: Option<Duration>) -> FarDesk {
        self.limit = limit;
        self
    }

    /// Asks the computer; the number its answer will have. An older ask of the same kind gets no answer any more.
    /// `Failed` can come first and the answer after it, when the computer was slow.
    pub fn ask(&self, ask: FarAsk) -> u64 {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        self.shared.newest[ask.kind()].store(seq, Ordering::SeqCst);
        let limit = self.limit.unwrap_or(ask.limit());
        let shared = Arc::clone(&self.shared);
        let kind = ask.kind();
        let spawned = std::thread::Builder::new()
            .name("flare-far-ask".into())
            .spawn(move || shared.run(seq, &ask, limit));
        if let Err(e) = spawned {
            log::warn!("linked computer: no worker: {:?}", e.kind());
            let failed = FarAnswer::Failed("Flare could not ask the machine.".into());
            self.shared.answer(seq, kind, failed);
        }
        seq
    }
}

impl Shared {
    fn links(&self) -> MutexGuard<'_, Links> {
        self.links.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wanted(&self, seq: u64, kind: usize) -> bool {
        !self.closed.load(Ordering::SeqCst) && self.newest[kind].load(Ordering::SeqCst) == seq
    }

    fn answer(&self, seq: u64, kind: usize, answer: FarAnswer) {
        if self.wanted(seq, kind) {
            (self.post)(FarMsg { seq, answer });
        }
    }

    /// One ask, on its own thread. The call runs on a second one, so a link with no end never holds the answer.
    fn run(self: &Arc<Self>, seq: u64, ask: &FarAsk, limit: Duration) {
        let kind = ask.kind();
        if ask.typed() && !self.rested(seq, kind) {
            return;
        }
        let (tx, rx) = channel();
        let (shared, asked) = (Arc::clone(self), ask.clone());
        let spawned = std::thread::Builder::new()
            .name("flare-far-call".into())
            .spawn(move || {
                if let Some(a) = shared.fetch(seq, &asked) {
                    let _ = tx.send(a);
                }
            });
        if spawned.is_err() {
            let failed = FarAnswer::Failed("Flare could not ask the machine.".into());
            return self.answer(seq, kind, failed);
        }
        use std::sync::mpsc::RecvTimeoutError as E;
        // sync-ok: the ask's own thread waits for its call, at most `limit`
        match rx.recv_timeout(limit) {
            Ok(a) => self.answer(seq, kind, a),
            Err(E::Disconnected) => {}
            Err(E::Timeout) => {
                self.answer(seq, kind, FarAnswer::Failed(unreachable_line(&self.name)));
                // sync-ok: the ask's own thread waits for the late answer; a late failure says nothing new
                if let Ok(a) = rx.recv()
                    && !matches!(a, FarAnswer::Failed(_) | FarAnswer::Busy)
                {
                    self.answer(seq, kind, a);
                }
            }
        }
    }

    /// Waits [`REST`]; false when a newer ask came meanwhile.
    fn rested(&self, seq: u64, kind: usize) -> bool {
        let end = Instant::now() + REST;
        while Instant::now() < end {
            if !self.wanted(seq, kind) {
                return false;
            }
            std::thread::sleep(SLICE); // sync-ok: the ask's own thread waits for the keys to rest
        }
        self.wanted(seq, kind)
    }

    /// A link to call over, and whether it was up before. `None` when the answer is no longer wanted.
    fn link(&self, seq: u64, kind: usize) -> Option<Result<Ready, LinkError>> {
        let mut links = self.links();
        loop {
            if !self.wanted(seq, kind) {
                return None;
            }
            if let Some(link) = links.idle.pop() {
                return Some(Ok((link, true)));
            }
            if links.all < LINKS_MAX {
                links.all += 1;
                break;
            }
            // sync-ok: the ask's own thread waits for a link another ask uses
            links = (self.freed.wait_timeout(links, SLICE))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        drop(links);
        Some(self.connect().map(|link| (link, false)))
    }

    /// A new link in a place that is taken already; the place is given back when there is none.
    fn connect(&self) -> Result<Box<dyn Link>, LinkError> {
        let made = self.connector.connect(&self.machine);
        if made.is_err() {
            self.lost();
        }
        made
    }

    fn lost(&self) {
        self.links().all -= 1;
        self.freed.notify_all();
    }

    /// The link is free for the next ask, or ends when the desk is closed.
    fn keep(&self, link: Box<dyn Link>) {
        let mut links = self.links();
        if self.closed.load(Ordering::SeqCst) {
            drop(links);
            return drop(link);
        }
        links.idle.push(link);
        drop(links);
        self.freed.notify_all();
    }

    /// BLOCKING (the call's thread): the answer, or `None` when it is no longer wanted.
    fn fetch(&self, seq: u64, ask: &FarAsk) -> Option<FarAnswer> {
        let (mut link, mut used) = match self.link(seq, ask.kind())? {
            Ok(got) => got,
            Err(e) => return Some(self.failed(&e)),
        };
        let method = ask.method();
        loop {
            // A link can take long to come up. An ask that is old by then would stop the newer search over there.
            if !self.wanted(seq, ask.kind()) {
                self.keep(link);
                return None;
            }
            if link.can(method) == Some(false) {
                self.keep(link);
                return Some(FarAnswer::Older);
            }
            match link.call(method, self.params(ask), method.timeout()) {
                Ok(v) => {
                    self.keep(link);
                    return Some(self.read(ask, &v));
                }
                Err(e @ LinkError::Refused(_)) => {
                    self.keep(link);
                    return Some(self.failed(&e));
                }
                // A link that was idle can have ended long ago: one new one is tried.
                Err(LinkError::Down(_)) if used => {
                    drop(link);
                    if !self.wanted(seq, ask.kind()) {
                        self.lost();
                        return None;
                    }
                    used = false;
                    link = match self.connect() {
                        Ok(l) => l,
                        Err(e) => return Some(self.failed(&e)),
                    };
                }
                Err(e) => {
                    drop(link);
                    self.lost();
                    return Some(self.failed(&e));
                }
            }
        }
    }

    fn failed(&self, e: &LinkError) -> FarAnswer {
        match e {
            LinkError::Refused(e) if e.code == code::UNKNOWN_METHOD => FarAnswer::Older,
            LinkError::Refused(e) if e.code == code::BUSY || e.code == code::RATE_LIMITED => {
                FarAnswer::Busy
            }
            e => FarAnswer::Failed(failure_words(&self.name, e)),
        }
    }

    fn params(&self, ask: &FarAsk) -> Value {
        match ask {
            FarAsk::Places => json!({}),
            FarAsk::Folder(None) => json!({}),
            FarAsk::Folder(Some(path)) => json!({ "path": path }),
            FarAsk::Sessions(want) => {
                let mut p = json!({"limit": want.limit, "search": self.search});
                if let Some(f) = &want.folder {
                    p["folder"] = json!(f);
                    if want.inside {
                        p["inside"] = json!(true);
                    }
                }
                if let Some(w) = &want.words {
                    let w: String = w.chars().take(SESSIONS_WORDS_MAX).collect();
                    p["words"] = json!(w);
                }
                p
            }
        }
    }

    fn read(&self, ask: &FarAsk, v: &Value) -> FarAnswer {
        let bad =
            || FarAnswer::Failed(format!("Flare could not read the answer of {}.", self.name));
        match ask {
            FarAsk::Places => crate::places::parse(v).map_or_else(bad, FarAnswer::Places),
            FarAsk::Folder(_) => parse_listing(v).map_or_else(|_| bad(), FarAnswer::Folder),
            FarAsk::Sessions(want) => {
                parse_sessions(v, &self.machine, want).map_or_else(bad, FarAnswer::Sessions)
            }
        }
    }
}

/// Another computer's sessions, read and never trusted. `None` for an answer that is no list.
fn parse_sessions(v: &Value, machine: &str, want: &Want) -> Option<FarSessions> {
    let query = want.words.as_deref().and_then(Query::new);
    let now = SystemTime::now();
    let max = want.limit.min(SESSIONS_MAX);
    let mut sessions = Vec::new();
    for s in v["sessions"].as_array()?.iter().take(SESSIONS_MAX) {
        if let Some(s) = parse_session(s, machine, query.as_ref(), now) {
            add_newest(&mut sessions, s, max);
        }
    }
    let flag = |k: &str| v[k].as_bool() == Some(true);
    Some(FarSessions {
        sessions,
        more: flag("more"),
        cut: flag("cut"),
        late: flag("late"),
    })
}

/// One session, or `None` when it has no id, or an agent this Flare cannot open.
fn parse_session(
    s: &Value,
    machine: &str,
    query: Option<&Query>,
    now: SystemTime,
) -> Option<PastSession> {
    let id = s["id"].as_str().filter(|id| is_session_id(id))?;
    if s["agent"].as_str() != Some(AGENT) {
        return None;
    }
    let text = |k: &str| s[k].as_str().unwrap_or_default();
    let account = match &s["account"] {
        Value::Null => None,
        v => Some(v.as_str().filter(|a| account_id(a))?.to_string()),
    };
    let folder = s["folder"].as_str().filter(|f| host_folder(f));
    let held = match text("held") {
        "open" => Held::Tab,
        "hidden" => Held::Hidden,
        _ => Held::None,
    };
    let why = match held {
        Held::Tab => Some(Why::OpenThere),
        Held::Hidden => Some(Why::HiddenHere),
        Held::None => s["why"]
            .as_str()
            .map(Why::parse)
            .or(folder.is_none().then_some(Why::FolderUnknown)),
    };
    let age = Duration::from_secs(s["age"].as_u64()?.min(AGE_MAX));
    let branch = clean_text(text("branch"), BRANCH_MAX);
    Some(PastSession {
        machine: Some(machine.to_string()),
        id: id.to_string(),
        agent: AGENT,
        title: marked(text("title"), query),
        line: marked(text("line"), query),
        folder: folder.map(str::to_string),
        folder_shown: clean_text(folder.unwrap_or_default(), SHOWN_MAX),
        branch: (!branch.is_empty()).then_some(branch),
        modified: now.checked_sub(age).unwrap_or(SystemTime::UNIX_EPOCH),
        account,
        aside: false,
        why,
        held,
        working: s["working"].as_bool() == Some(true),
    })
}

/// An extra account's id.
pub fn account_id(id: &str) -> bool {
    id != crate::accounts::DEFAULT_ID && flare_settings::accounts::valid_id(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, RecvTimeoutError};

    use flare_ctl::CtlError;

    const LONG: Duration = Duration::from_secs(30);
    const SOON: Duration = Duration::from_millis(400);

    type Answers = dyn Fn(usize, Method, &Value) -> Result<Value, LinkError> + Send + Sync;

    /// A computer: `answers` gets the number of the link, the method and its params.
    struct Far {
        answers: Arc<Answers>,
        can: Option<bool>,
        connects: AtomicU64,
        ended: Arc<AtomicU64>,
        refuse: bool,
    }

    struct FarLink {
        n: usize,
        answers: Arc<Answers>,
        can: Option<bool>,
        ended: Arc<AtomicU64>,
    }

    impl Drop for FarLink {
        fn drop(&mut self) {
            self.ended.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl Link for FarLink {
        fn call(&mut self, m: Method, p: Value, _: Duration) -> Result<Value, LinkError> {
            (self.answers)(self.n, m, &p)
        }

        fn can(&self, _: Method) -> Option<bool> {
            self.can
        }
    }

    impl Connector for Far {
        fn connect(&self, machine: &str) -> Result<Box<dyn Link>, LinkError> {
            assert_eq!(machine, "mac");
            if self.refuse {
                return Err(LinkError::Down("no route to host".into()));
            }
            Ok(Box::new(FarLink {
                n: self.connects.fetch_add(1, Ordering::SeqCst) as usize,
                answers: Arc::clone(&self.answers),
                can: self.can,
                ended: Arc::clone(&self.ended),
            }))
        }
    }

    fn far(
        answers: impl Fn(usize, Method, &Value) -> Result<Value, LinkError> + Send + Sync + 'static,
    ) -> Far {
        Far {
            answers: Arc::new(answers),
            can: Some(true),
            connects: AtomicU64::new(0),
            ended: Arc::default(),
            refuse: false,
        }
    }

    fn desk(far: Far) -> (FarDesk, Receiver<FarMsg>, Arc<Far>) {
        let (tx, rx) = channel();
        let far = Arc::new(far);
        let post = Arc::new(move |m| {
            let _ = tx.send(m);
        });
        let connector: Arc<dyn Connector> = far.clone();
        (FarDesk::new(connector, "mac", "Mac Mini", post), rx, far)
    }

    fn id(n: usize) -> String {
        format!("{n:08x}-0000-4000-8000-000000000000")
    }

    fn session(n: usize, age: u64) -> Value {
        json!({"id": id(n), "agent": "claude", "title": "Parser work", "line": "a Needle here",
            "folder": "/work/a", "branch": "main", "age": age, "account": null, "why": null,
            "held": null, "working": false})
    }

    fn list(v: Vec<Value>) -> Value {
        json!({"sessions": v, "more": true, "cut": false, "late": false})
    }

    fn sessions(m: FarMsg) -> FarSessions {
        match m.answer {
            FarAnswer::Sessions(s) => s,
            other => panic!("{}", other.kind()),
        }
    }

    #[test]
    fn a_computers_sessions_come_newest_first_with_the_words_marked_here() {
        let (d, rx, far) = desk(far(|_, m, p| {
            assert_eq!(m, Method::RemoteSessions);
            assert_eq!(
                (p["words"].as_str(), p["limit"].as_u64()),
                (Some("needle"), Some(20))
            );
            assert!(
                p["search"]
                    .as_str()
                    .is_some_and(flare_ctl::remote::valid_open_id)
            );
            Ok(list(vec![session(1, 90), session(2, 10)]))
        }));
        let want = Want::with_words("needle", 20).expect("enough");
        let seq = d.ask(FarAsk::Sessions(want));
        let m = rx.recv_timeout(LONG).expect("an answer");
        assert_eq!(m.seq, seq);
        assert!(!format!("{m:?}").contains("Parser"));
        let s = sessions(m);
        assert!(s.more && !s.cut && !s.late);
        let ids: Vec<&str> = s.sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, [id(2), id(1)]);
        let one = &s.sessions[0];
        assert_eq!(one.machine.as_deref(), Some("mac"));
        assert_eq!(one.when(SystemTime::now()), "just now");
        let hits: Vec<&str> =
            (one.line.iter().filter(|p| p.hit).map(|p| p.text.as_str())).collect();
        assert_eq!(hits, ["Needle"]);
        // The link stays up for the next ask, and ends with the desk.
        d.ask(FarAsk::Sessions(
            Want::with_words("needle", 20).expect("enough"),
        ));
        rx.recv_timeout(LONG).expect("an answer");
        assert_eq!(far.connects.load(Ordering::SeqCst), 1);
        drop(d);
        let end = Instant::now() + LONG;
        while far.ended.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < end, "the link was kept");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn an_older_flare_is_a_normal_answer_both_ways_it_shows() {
        let mut without = far(|_, _, _| panic!("not asked"));
        without.can = Some(false);
        let (d, rx, _far) = desk(without);
        d.ask(FarAsk::Places);
        assert!(matches!(
            rx.recv_timeout(LONG).expect("it").answer,
            FarAnswer::Older
        ));
        // The program there is new and the Flare that runs is not.
        let (d, rx, _far) = desk(far(|_, _, _| {
            Err(LinkError::Refused(CtlError::new(
                code::UNKNOWN_METHOD,
                "no",
            )))
        }));
        d.ask(FarAsk::Sessions(Want::latest(9)));
        assert!(matches!(
            rx.recv_timeout(LONG).expect("it").answer,
            FarAnswer::Older
        ));
    }

    #[test]
    fn a_full_or_unreachable_computer_says_so_and_never_repeats_what_was_asked() {
        let (d, rx, _far) = desk(far(|_, _, _| {
            Err(LinkError::Refused(CtlError::new(code::BUSY, "full")))
        }));
        d.ask(FarAsk::Places);
        assert!(matches!(
            rx.recv_timeout(LONG).expect("it").answer,
            FarAnswer::Busy
        ));
        let mut off = far(|_, _, _| panic!("no link"));
        off.refuse = true;
        let (d, rx, _far) = desk(off);
        d.ask(FarAsk::Sessions(
            Want::with_words("secret", 9).expect("enough"),
        ));
        let FarAnswer::Failed(line) = rx.recv_timeout(LONG).expect("it").answer else {
            panic!("a line");
        };
        assert!(
            line.contains("Mac Mini") && !line.contains("secret"),
            "{line}"
        );
    }

    #[test]
    fn only_the_newest_ask_of_a_kind_is_answered() {
        let (go, wait) = channel::<()>();
        let wait = Mutex::new(wait);
        let slow = Arc::new(AtomicBool::new(false));
        let begun = Arc::clone(&slow);
        let (d, rx, far) = desk(far(move |n, m, p| {
            if m == Method::RemotePlaces {
                return Ok(json!({"places": []}));
            }
            if n == 0 && p["path"] == "/slow" {
                begun.store(true, Ordering::SeqCst);
                let _ = wait.lock().map(|w| w.recv());
            }
            Ok(json!({"path": p["path"], "entries": [], "truncated": false}))
        }));
        d.ask(FarAsk::Folder(Some("/slow".into())));
        let end = Instant::now() + LONG;
        while !slow.load(Ordering::SeqCst) {
            assert!(Instant::now() < end, "no call");
            std::thread::sleep(Duration::from_millis(5));
        }
        let new = d.ask(FarAsk::Folder(Some("/new".into())));
        let m = rx.recv_timeout(LONG).expect("the new one");
        assert_eq!(m.seq, new);
        assert!(matches!(&m.answer, FarAnswer::Folder(l) if l.path == "/new"));
        // Another kind is its own.
        d.ask(FarAsk::Places);
        assert!(matches!(
            rx.recv_timeout(LONG).expect("it").answer,
            FarAnswer::Places(_)
        ));
        go.send(()).expect("the slow call");
        assert!(matches!(
            rx.recv_timeout(SOON),
            Err(RecvTimeoutError::Timeout)
        ));
        assert_eq!(far.connects.load(Ordering::SeqCst), 2);
    }

    /// The first link comes up when it is let.
    struct Gated {
        far: Far,
        gate: Mutex<Receiver<()>>,
        begun: AtomicU64,
    }

    impl Connector for Gated {
        fn connect(&self, machine: &str) -> Result<Box<dyn Link>, LinkError> {
            if self.begun.fetch_add(1, Ordering::SeqCst) == 0 {
                let _ = self.gate.lock().map(|g| g.recv());
            }
            self.far.connect(machine)
        }
    }

    #[test]
    fn an_ask_that_is_old_when_its_link_comes_up_is_not_sent() {
        let (go, gate) = channel::<()>();
        let sent: Arc<Mutex<Vec<String>>> = Arc::default();
        let heard = Arc::clone(&sent);
        let far = far(move |_, _, p| {
            let path = p["path"].as_str().unwrap_or_default().to_string();
            heard.lock().expect("the list").push(path);
            Ok(json!({"path": p["path"], "entries": [], "truncated": false}))
        });
        let gated = Arc::new(Gated {
            far,
            gate: Mutex::new(gate),
            begun: AtomicU64::new(0),
        });
        let (tx, rx) = channel();
        let post = Arc::new(move |m| {
            let _ = tx.send(m);
        });
        let connector: Arc<dyn Connector> = gated.clone();
        let d = FarDesk::new(connector, "mac", "Mac Mini", post);
        d.ask(FarAsk::Folder(Some("/old".into())));
        let end = Instant::now() + LONG;
        while gated.begun.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < end, "no link");
            std::thread::sleep(Duration::from_millis(5));
        }
        let new = d.ask(FarAsk::Folder(Some("/new".into())));
        assert_eq!(rx.recv_timeout(LONG).expect("the new one").seq, new);
        go.send(()).expect("the first link");
        while d.shared.links().idle.len() < 2 {
            assert!(Instant::now() < end, "the first link is not free");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*sent.lock().expect("the list"), ["/new"]);
    }

    #[test]
    fn a_link_that_ended_while_idle_is_made_again_once() {
        let (d, rx, far) = desk(far(|n, _, _| match n {
            0 => Ok(json!({"places": []})),
            _ => Ok(json!({"places": [{"name": "Work", "path": "/work", "kind": "folder"}]})),
        }));
        d.ask(FarAsk::Places);
        rx.recv_timeout(LONG).expect("the first");
        // The idle link breaks.
        let broken: Arc<Answers> = Arc::new(|_, _, _| Err(LinkError::Down("ended".into())));
        let end = Instant::now() + LONG;
        loop {
            assert!(Instant::now() < end, "no idle link");
            let mut links = d.shared.links();
            if let Some(old) = links.idle.pop() {
                drop(old);
                links.idle.push(Box::new(FarLink {
                    n: 0,
                    answers: broken,
                    can: None,
                    ended: Arc::default(),
                }));
                break;
            }
        }
        d.ask(FarAsk::Places);
        let m = rx.recv_timeout(LONG).expect("the second");
        assert!(matches!(&m.answer, FarAnswer::Places(p) if p.len() == 1));
        assert_eq!(far.connects.load(Ordering::SeqCst), 2);
        assert_eq!(d.shared.links().all, 1);
    }

    #[test]
    fn a_link_with_no_end_is_told_in_time_and_a_late_answer_still_comes() {
        let (go, wait) = channel::<()>();
        let wait = Mutex::new(wait);
        let (mut d, rx, _far) = desk(far(move |_, _, _| {
            let _ = wait.lock().map(|w| w.recv());
            Ok(json!({"places": []}))
        }));
        d.limit = Some(Duration::from_millis(30));
        let seq = d.ask(FarAsk::Places);
        let m = rx.recv_timeout(LONG).expect("the line");
        assert!(matches!(&m.answer, FarAnswer::Failed(l) if *l == unreachable_line("Mac Mini")));
        go.send(()).expect("the call");
        let m = rx.recv_timeout(LONG).expect("the late answer");
        assert!(m.seq == seq && matches!(m.answer, FarAnswer::Places(_)));
    }

    #[test]
    fn an_answer_is_read_and_never_trusted() {
        let with = |k: &str, v: Value| {
            let mut s = session(1, 5);
            s[k] = v;
            parse_sessions(&list(vec![s]), "mac", &Want::latest(9))
                .expect("a list")
                .sessions
        };
        for (k, v) in [
            ("id", json!("../../x")),
            ("id", json!("--resume")),
            ("agent", json!("other")),
            ("account", json!("../../x")),
            ("account", json!("default")),
            ("age", json!("old")),
        ] {
            assert!(with(k, v.clone()).is_empty(), "{k} {v}");
        }
        for f in ["//server/share", "/a\nb", ""] {
            let s = with("folder", json!(f));
            assert_eq!(
                (s[0].folder.as_deref(), &s[0].why),
                (None, &Some(Why::FolderUnknown))
            );
        }
        let s = with(
            "title",
            json!(format!("a\u{202e}\n\u{1b}b{}", "x".repeat(5000))),
        );
        let title: String = s[0].title.iter().map(|p| p.text.as_str()).collect();
        assert!(
            title.starts_with("a b") && title.chars().count() < 200,
            "{title}"
        );
        assert_eq!(with("age", json!(u64::MAX)).len(), 1);
        assert_eq!(
            with("why", json!("a new reason"))[0].why,
            Some(Why::NotThere)
        );
        assert_eq!(with("held", json!("open"))[0].why, Some(Why::OpenThere));
        assert_eq!(with("held", json!("hidden"))[0].why, Some(Why::HiddenHere));
        assert_eq!(
            with("account", json!("3fa9c2d1"))[0].account.as_deref(),
            Some("3fa9c2d1")
        );
        assert!(parse_sessions(&json!({"sessions": 7}), "mac", &Want::latest(9)).is_none());
        let many = (0..500).map(|n| session(n, n as u64)).collect();
        let got = parse_sessions(&list(many), "mac", &Want::latest(500)).expect("a list");
        assert_eq!(got.sessions.len(), SESSIONS_MAX);
        // The same session twice is one row.
        let twice = list(vec![session(1, 5), session(1, 9)]);
        assert_eq!(
            parse_sessions(&twice, "mac", &Want::latest(9)).map(|s| s.sessions.len()),
            Some(1)
        );
    }
}
