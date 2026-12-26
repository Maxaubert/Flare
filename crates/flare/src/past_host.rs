//! `remote.sessions` and the check before a picked past session opens, on the host: this computer's past sessions for
//! another computer of the same person.
//!
//! Every input is checked here whatever the other side says it did. The window only says which folders and accounts are
//! its own and what runs now ([`Facts`]); the disk is read on the call's own threads, never on the UI thread (rule 34).
//! An answer is bounded in rows, bytes and time, and so is the number of looks at once. The words asked for, the titles
//! and the messages are in no log line and no error text.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use flare_convo::search::{Part, Query};
use flare_ctl::remote::{SESSIONS_AT_ONCE, SESSIONS_BYTES};
use flare_ctl::{CtlError, code};
use flare_shells::list::ShellDef;
use flare_tabs::restore::SessionLookup;
use serde_json::{Value, json};

use crate::past_sessions::{
    self, Check, Found, Held, Listed, Look, PastSession, Sources, Want, Why, add_newest,
};
use crate::places::Place;
use crate::remote_status::host_folder;

/// How long a look waits for one of the others to end before it is `busy`.
const ROOM_WAIT: Duration = Duration::from_secs(2);

/// What the window gives the host's workers at its start.
pub struct Deps {
    pub is_dir: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    pub lookup: Arc<dyn SessionLookup>,
    pub shells: Arc<dyn Fn() -> Vec<ShellDef> + Send + Sync>,
    pub places: Arc<dyn Fn() -> Vec<Place> + Send + Sync>,
}

/// What the window says now, for one call.
#[derive(Default)]
pub struct Facts {
    pub claude_dir: Option<PathBuf>,
    pub profile: Option<PathBuf>,
    pub accounts: Vec<Listed>,
    /// The sessions a tab or a hidden session holds, and whether the agent works there.
    pub held: HashMap<String, (Held, bool)>,
    /// The shell new tabs open in.
    pub shell: Option<String>,
}

impl Facts {
    /// As the window's op answers. It stays in this process.
    pub fn to_json(&self) -> Value {
        let path = |p: &Option<PathBuf>| p.as_ref().map(|p| p.to_string_lossy().into_owned());
        let held: Vec<Value> = self
            .held
            .iter()
            .map(|(id, (held, working))| json!([id, *held == Held::Hidden, working]))
            .collect();
        let accounts: Vec<Value> = self
            .accounts
            .iter()
            .map(|a| json!([a.id, a.reached]))
            .collect();
        json!({
            "claude_dir": path(&self.claude_dir),
            "profile": path(&self.profile),
            "accounts": accounts,
            "held": held,
            "shell": self.shell,
        })
    }

    pub fn parse(v: &Value) -> Facts {
        let path = |k: &str| v[k].as_str().map(PathBuf::from);
        let list = |k: &str| v[k].as_array().map(Vec::as_slice).unwrap_or_default();
        Facts {
            claude_dir: path("claude_dir"),
            profile: path("profile"),
            accounts: list("accounts")
                .iter()
                .filter_map(|a| {
                    Some(Listed {
                        id: a[0].as_str()?.to_string(),
                        reached: a[1].as_bool()?,
                    })
                })
                .collect(),
            held: list("held")
                .iter()
                .filter_map(|h| {
                    let held = if h[1].as_bool()? {
                        Held::Hidden
                    } else {
                        Held::Tab
                    };
                    Some((h[0].as_str()?.to_string(), (held, h[2].as_bool()?)))
                })
                .collect(),
            shell: v["shell"].as_str().map(str::to_string),
        }
    }
}

/// One look under way.
struct Run {
    n: u64,
    /// Who asks again with other words: its newer look ends this one.
    search: Option<String>,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
struct Runs {
    list: Mutex<(u64, Vec<Run>)>,
    left: Condvar,
}

impl Runs {
    fn lock(&self) -> MutexGuard<'_, (u64, Vec<Run>)> {
        self.list.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A look's place among the [`SESSIONS_AT_ONCE`]. The look's own thread holds it: one that hangs on a dead drive keeps
/// its place.
struct Room {
    runs: Arc<Runs>,
    n: u64,
    stop: Arc<AtomicBool>,
}

impl Drop for Room {
    fn drop(&mut self) {
        self.runs.lock().1.retain(|r| r.n != self.n);
        self.runs.left.notify_all();
    }
}

/// The past sessions of this computer for the others.
#[derive(Default)]
pub struct PastHost {
    deps: OnceLock<Deps>,
    runs: Arc<Runs>,
}

fn busy() -> CtlError {
    CtlError::new(
        code::BUSY,
        "this computer already looks through its sessions",
    )
}

impl PastHost {
    pub fn set(&self, deps: Deps) {
        let _ = self.deps.set(deps);
    }

    fn deps(&self) -> Result<&Deps, CtlError> {
        self.deps
            .get()
            .ok_or_else(|| CtlError::new(code::UNAVAILABLE, "this Flare shows no window yet"))
    }

    /// BLOCKING (the call's worker): this computer's places.
    pub fn places(&self) -> Result<Value, CtlError> {
        Ok(crate::places::to_json(&(self.deps()?.places)()))
    }

    /// BLOCKING, at most [`ROOM_WAIT`]. A newer look of the same `search` stops the older one.
    fn room(&self, search: Option<String>) -> Result<Room, CtlError> {
        let runs = self.runs.lock();
        if search.is_some() {
            for r in runs.1.iter().filter(|r| r.search == search) {
                r.stop.store(true, Ordering::Relaxed);
            }
        }
        // sync-ok: the control channel's worker waits for another look to end, never the UI thread
        let (mut runs, _) = (self.runs.left)
            .wait_timeout_while(runs, ROOM_WAIT, |r| r.1.len() >= SESSIONS_AT_ONCE)
            .unwrap_or_else(PoisonError::into_inner);
        if runs.1.len() >= SESSIONS_AT_ONCE {
            return Err(busy());
        }
        runs.0 += 1;
        let (n, stop) = (runs.0, Arc::new(AtomicBool::new(false)));
        runs.1.push(Run {
            n,
            search,
            stop: Arc::clone(&stop),
        });
        Ok(Room {
            runs: Arc::clone(&self.runs),
            n,
            stop,
        })
    }

    /// BLOCKING (the call's worker), about `limit` at most: the answer of `remote.sessions`. What was found by then is
    /// the answer when the time runs out (`late`).
    pub fn sessions(
        &self,
        want: Want,
        search: Option<String>,
        facts: Facts,
        limit: Duration,
    ) -> Result<Value, CtlError> {
        let sources = Sources {
            claude_dir: facts.claude_dir,
            profile: facts.profile,
            accounts: facts.accounts,
            is_dir: Arc::clone(&self.deps()?.is_dir),
        };
        let query = match &want.words {
            None => None,
            Some(w) => Some(Query::new(w).ok_or_else(|| {
                CtlError::new(code::BAD_PARAMS, "words holds too little to search for")
            })?),
        };
        let room = self.room(search)?;
        let stop = Arc::clone(&room.stop);
        let end = Instant::now() + limit;
        let max = want.limit;
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("flare-far-sessions".into())
            .spawn(move || {
                let look = Look {
                    query: query.as_ref(),
                    folder: want.of(),
                    limit: want.limit,
                };
                past_sessions::look(&look, &sources, &room.stop, &|found| {
                    let _ = tx.send(found);
                });
                drop(room);
            })
            .map_err(|_| busy())?;
        let mut rows = Vec::new();
        let mut over = None;
        // sync-ok: the control channel's worker waits for the look's thread, at most the call's own time
        while let Ok(found) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            match found {
                Found::Session(s) => {
                    add_newest(&mut rows, *s, max);
                }
                Found::Done { cut, capped } => {
                    over = Some((cut, capped));
                    break;
                }
            }
        }
        // A newer look of the same search ended this one: what it has is no answer.
        if over.is_none() && stop.load(Ordering::Relaxed) {
            return Err(busy());
        }
        stop.store(true, Ordering::Relaxed);
        for row in &mut rows {
            if let Some(&(held, working)) = facts.held.get(&row.id) {
                (row.held, row.working) = (held, working);
                // What runs now says more than its files.
                row.why = None;
            }
        }
        let (cut, more) = over.unwrap_or_default();
        Ok(answer(&rows, more, cut, over.is_none()))
    }

    /// BLOCKING (the call's worker): whether this computer can resume the picked session. The error is one plain line.
    pub fn check(
        &self,
        folder: &str,
        session: &str,
        account: Option<&str>,
        facts: &Facts,
    ) -> Result<(), CtlError> {
        let deps = self.deps()?;
        let by = Check {
            accounts: &facts.accounts,
            is_dir: &*deps.is_dir,
            lookup: &*deps.lookup,
            shell: facts.shell.as_deref(),
            shells: &(deps.shells)(),
        };
        past_sessions::check_open(&PastSession::named(session, folder, account), &by)
            .map_err(|why| refused(&why))
    }
}

/// A picked session that does not open, as the viewer's tab says it.
pub fn refused(why: &Why) -> CtlError {
    CtlError::new(code::NOT_FOUND, why.words())
}

fn plain(parts: &[Part]) -> String {
    parts.iter().map(|p| p.text.as_str()).collect()
}

/// The rows as the link carries them, the newest first, as many as fit in [`SESSIONS_BYTES`].
fn answer(rows: &[PastSession], mut more: bool, cut: bool, late: bool) -> Value {
    let now = SystemTime::now();
    let mut room = SESSIONS_BYTES;
    let mut list = Vec::with_capacity(rows.len());
    for s in rows {
        // The clocks of two computers differ, so the age crosses and not the time.
        let age = now.duration_since(s.modified).unwrap_or_default().as_secs();
        let row = json!({
            "id": s.id,
            "agent": s.agent,
            "title": plain(&s.title),
            "line": plain(&s.line),
            "folder": s.folder.as_deref().filter(|f| host_folder(f)),
            "branch": s.branch,
            "age": age,
            "account": s.account,
            "why": s.why.as_ref().map(Why::word),
            "held": match s.held {
                Held::None => None,
                Held::Tab => Some("open"),
                Held::Hidden => Some("hidden"),
            },
            "working": s.working,
        });
        let size = row.to_string().len() + 1;
        let Some(left) = room.checked_sub(size) else {
            more = true;
            break;
        };
        room = left;
        list.push(row);
    }
    json!({"sessions": list, "more": more, "cut": cut, "late": late})
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::path::Path;

    use flare_agent::resume::encode_cwd;

    pub const CWD: &str = "/work/alpha";

    pub fn id(n: usize) -> String {
        format!("{n:08x}-0000-4000-8000-000000000000")
    }

    /// The sessions Claude can resume: all or none.
    pub struct Lookup(pub bool);

    impl SessionLookup for Lookup {
        fn sessions(&self, _cwd: &str) -> Vec<String> {
            Vec::new()
        }

        fn used(&self, _cwd: &str, _id: &str) -> bool {
            self.0
        }
    }

    pub fn deps(is_dir: impl Fn(&str) -> bool + Send + Sync + 'static) -> Deps {
        Deps {
            is_dir: Arc::new(is_dir),
            lookup: Arc::new(Lookup(true)),
            shells: Arc::new(|| {
                vec![ShellDef {
                    id: "pwsh".into(),
                    name: "PowerShell 7".into(),
                    exe: "pwsh".into(),
                    args: vec!["-Command".into(), "0".into()],
                }]
            }),
            places: Arc::new(Vec::new),
        }
    }

    /// Session `n` of [`CWD`], in which the person said `text`.
    pub fn transcript(claude: &Path, n: usize, text: &str) {
        let dir = claude.join("projects").join(encode_cwd(CWD));
        std::fs::create_dir_all(&dir).expect("a project folder");
        let line = json!({"type": "user", "entrypoint": "cli", "cwd": CWD, "gitBranch": "main",
            "message": {"role": "user", "content": text}});
        std::fs::write(dir.join(format!("{}.jsonl", id(n))), format!("{line}\n")).expect("a file");
    }

    pub fn facts(claude: &Path) -> Facts {
        Facts {
            claude_dir: Some(claude.to_path_buf()),
            ..Facts::default()
        }
    }

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn the_windows_facts_round_trip() {
        let f = Facts {
            claude_dir: Some("/home/.claude".into()),
            profile: None,
            accounts: vec![Listed {
                id: "3fa9c2d1".into(),
                reached: true,
            }],
            held: HashMap::from([(id(1), (Held::Hidden, true)), (id(2), (Held::Tab, false))]),
            shell: Some("pwsh".into()),
        };
        let back = Facts::parse(&f.to_json());
        assert_eq!(back.claude_dir, f.claude_dir);
        assert_eq!(back.profile, None);
        assert_eq!(back.held, f.held);
        assert_eq!(back.shell, f.shell);
        assert_eq!(
            (back.accounts[0].id.as_str(), back.accounts[0].reached),
            ("3fa9c2d1", true)
        );
    }

    #[test]
    fn the_newest_sessions_come_with_what_runs_now() {
        let tmp = tempfile::tempdir().expect("tmp");
        for n in 1..=3 {
            transcript(tmp.path(), n, "a needle");
        }
        let host = PastHost::default();
        assert_eq!(
            host.sessions(Want::latest(9), None, Facts::default(), LONG)
                .map_err(|e| e.code),
            Err(code::UNAVAILABLE.to_string()),
            "no window yet"
        );
        host.set(deps(|_| false));
        let mut now = facts(tmp.path());
        now.held.insert(id(1), (Held::Tab, true));
        now.held.insert(id(2), (Held::Hidden, false));
        let v = host
            .sessions(Want::latest(9), None, now, LONG)
            .expect("an answer");
        assert_eq!(
            (v["more"].as_bool(), v["late"].as_bool()),
            (Some(false), Some(false))
        );
        let of = |n: usize| {
            let all = v["sessions"].as_array().expect("rows");
            all.iter()
                .find(|s| s["id"] == id(n))
                .expect("the row")
                .clone()
        };
        assert_eq!(
            (of(1)["held"].as_str(), of(1)["working"].as_bool()),
            (Some("open"), Some(true))
        );
        assert!(
            of(1)["why"].is_null(),
            "it runs, so its gone folder is no matter"
        );
        assert_eq!(of(2)["held"], "hidden");
        assert_eq!(
            (of(3)["held"].is_null(), of(3)["why"].as_str()),
            (true, Some("folder-gone"))
        );
        assert_eq!(of(3)["branch"], "main");
        assert_eq!(of(3)["line"], "a needle");
        assert!(of(3)["age"].as_u64().is_some_and(|a| a < 600));
        assert!(
            host.runs.lock().1.is_empty(),
            "every look gave its place back"
        );
    }

    #[test]
    fn a_look_that_hangs_ends_with_its_time_and_keeps_its_place() {
        let tmp = tempfile::tempdir().expect("tmp");
        transcript(tmp.path(), 1, "a needle");
        let host = PastHost::default();
        let gate = Arc::new(Mutex::new(()));
        let shut = gate.lock().expect("the gate");
        let waits = Arc::clone(&gate);
        let hung = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hangs = Arc::clone(&hung);
        host.set(deps(move |_| {
            hangs.fetch_add(1, Ordering::SeqCst);
            waits.lock().is_ok()
        }));
        let ask = |search: Option<&str>| {
            host.sessions(
                Want::latest(9),
                search.map(str::to_string),
                facts(tmp.path()),
                Duration::from_millis(50),
            )
        };
        // On a busy computer a look can be out of time before it reads anything: it gives its place back, and is no
        // look that hangs.
        let end = Instant::now() + LONG;
        while hung.load(Ordering::SeqCst) < SESSIONS_AT_ONCE {
            assert!(Instant::now() < end, "the looks never got to read");
            if let Ok(what) = ask(None) {
                assert_eq!(what["late"], true);
            }
        }
        let e = ask(None).expect_err("no room");
        assert_eq!(e.code, code::BUSY);
        drop(shut);
        let end = Instant::now() + LONG;
        while !host.runs.lock().1.is_empty() {
            assert!(Instant::now() < end, "a place was kept");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(host.room(None).is_ok());
    }

    #[test]
    fn a_newer_look_of_the_same_search_stops_the_older_one_only() {
        let host = PastHost::default();
        let one = host.room(Some("a".into())).expect("room");
        let other = host.room(Some("b".into())).expect("room");
        let _new = host.room(Some("a".into())).expect("room");
        assert!(one.stop.load(Ordering::Relaxed));
        assert!(!other.stop.load(Ordering::Relaxed));
    }

    #[test]
    fn a_look_that_a_newer_one_stopped_is_no_answer() {
        let tmp = tempfile::tempdir().expect("tmp");
        for n in 1..=3 {
            transcript(tmp.path(), n, "a needle");
        }
        let host = PastHost::default();
        let gate = Arc::new(Mutex::new(()));
        let shut = gate.lock().expect("the gate");
        let (waits, reads) = (Arc::clone(&gate), Arc::new(AtomicBool::new(false)));
        let began = Arc::clone(&reads);
        host.set(deps(move |_| {
            began.store(true, Ordering::SeqCst);
            waits.lock().is_ok()
        }));
        std::thread::scope(|s| {
            let old = s.spawn(|| {
                let search = Some("a".to_string());
                host.sessions(Want::latest(9), search, facts(tmp.path()), LONG)
            });
            let end = Instant::now() + LONG;
            while !reads.load(Ordering::SeqCst) {
                assert!(Instant::now() < end, "the look never read");
                std::thread::sleep(Duration::from_millis(5));
            }
            let _new = host.room(Some("a".into())).expect("room");
            drop(shut);
            let e = old.join().expect("the look").expect_err("no answer");
            assert_eq!(e.code, code::BUSY);
        });
    }

    #[test]
    fn an_answer_is_bounded_in_bytes_and_says_there_is_more() {
        let long = "x".repeat(900);
        let rows: Vec<PastSession> = (0..2000)
            .map(|n| PastSession::named(&id(n), &format!("/{long}"), None))
            .collect();
        let v = answer(&rows, false, false, false);
        assert!(v.to_string().len() <= SESSIONS_BYTES + 100);
        assert!(
            v["sessions"]
                .as_array()
                .is_some_and(|s| !s.is_empty() && s.len() < 2000)
        );
        assert_eq!(v["more"], true);
        // A folder no other computer may use is not named.
        let far = PastSession::named(&id(1), "//server/share", None);
        assert!(answer(&[far], false, false, false)["sessions"][0]["folder"].is_null());
    }

    #[test]
    fn a_picked_session_is_checked_again_and_the_words_are_not_said() {
        let host = PastHost::default();
        host.set(deps(|f| f == CWD));
        let now = Facts::default();
        assert!(host.check(CWD, &id(1), None, &now).is_ok());
        let e = host.check("/gone", &id(1), None, &now).expect_err("gone");
        assert_eq!(e.message, Why::FolderGone.words());
        let e = host
            .check(CWD, &id(1), Some("3fa9c2d1"), &now)
            .expect_err("gone");
        assert_eq!(e.message, Why::AccountRemoved.words());
        let short = Want {
            words: Some("q".into()),
            ..Want::latest(9)
        };
        let e = host
            .sessions(short, None, now, LONG)
            .expect_err("too short");
        assert_eq!(e.code, code::BAD_PARAMS);
        assert!(!e.message.contains('q'));
    }
}
