//! The closes of remote tabs their host has not confirmed yet (rule 2078).
//!
//! Closing a remote tab ends its session on the host (rule 1192). The tab's own link says so when it is up, but a host
//! that is off, restarting or cut off hears nothing, and the session ran on there with no tab on any screen. So the
//! close is written down first (`remote-closes.json`, beside `tabs.json`), and leaves the list only when the host said
//! that the session is gone. One worker for all of them takes what is left to the hosts: at once when any tab's link
//! reaches that machine, else after 10 s, then twice as long each time up to 10 minutes, and after a restart too.
//!
//! - A session is found by its `open_id` (rule 1307), never by a saved tab id: a restarted host gave it a new one.
//! - "Not there" ends a close only from `remote.find`, which a host answers once its saved tabs are back.
//! - Only a close by a person is written down. The quit, a broken link or a missing `tabs.json` writes nothing, so none
//!   of them ever ends a session (rule 288).
//! - A tab that is open here wins: its `open_id` is dropped from the list when the tabs come back.
//! - The worker's links never start a Flare on the host (`Connector::connect_quiet`). A session saved there waits with
//!   the close until somebody starts it.

use crate::remote_link::{Connector, Link, LinkError};
use flare_ctl::{Method, code};
use flare_settings::atomic::{Opened, open_text, write_atomic};
use flare_tabs::restore::valid_open_id;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The most closes kept, the oldest dropped first, and how long one is kept.
pub const MAX_CLOSES: usize = 500;
pub const KEPT_FOR: Duration = Duration::from_secs(90 * 24 * 3600);

/// A close whose open was never answered can overtake that open on the host: "not there" is believed only this long
/// after the close.
pub const OPEN_MAY_LAND: Duration = Duration::from_secs(120);

/// When the worker tries (the tests shorten them).
#[derive(Clone, Copy, Debug)]
pub struct Times {
    /// How long the closed tab's own link has the close to itself.
    pub own_link: Duration,
    pub first: Duration,
    pub longest: Duration,
    /// One call's time.
    pub call: Duration,
    pub open_may_land: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            own_link: Duration::from_secs(120),
            first: Duration::from_secs(10),
            longest: Duration::from_secs(600),
            call: Duration::from_secs(15),
            open_may_land: OPEN_MAY_LAND,
        }
    }
}

/// A remote tab that was closed here and may still run on its host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingClose {
    /// The machine's id in `machines.json`.
    pub machine: String,
    pub open_id: String,
    /// Whether the host ever answered the open.
    pub opened: bool,
    /// When it was closed, in seconds since 1970.
    pub at: u64,
}

/// What a host said to a close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Told {
    /// The session is gone there.
    Gone,
    /// No session with this open id there.
    NotThere,
    /// An older host that cannot look a session up (no `remote.find`).
    TooOld,
    /// Not now: ask again later.
    Later,
}

/// BLOCKING (a link's worker): ends the session `open_id` names on the link's host.
pub fn tell(link: &mut dyn Link, open_id: &str, call: Duration) -> Result<Told, LinkError> {
    let refused = |e: LinkError, none: Told| match e {
        LinkError::Refused(r) if r.code == code::NO_TAB => Ok(none),
        LinkError::Refused(r) if r.code == code::UNKNOWN_METHOD => Ok(Told::TooOld),
        LinkError::Refused(r) => {
            log::info!("a remote close is not taken yet ({})", r.code);
            Ok(Told::Later)
        }
        down => Err(down),
    };
    let found = match link.call(Method::RemoteFind, json!({"open_id": open_id}), call) {
        Ok(v) => v["tab"].as_str().map(str::to_string),
        Err(e) => return refused(e, Told::NotThere),
    };
    let Some(tab) = found else {
        return Ok(Told::Later);
    };
    match link.call(Method::RemoteClose, json!({"tab": tab}), call) {
        Ok(_) => Ok(Told::Gone),
        Err(e) => refused(e, Told::Gone),
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Pure: the closes a file names. An entry that is not shaped right, or is too old, is left out alone (rule 40).
pub fn parse(raw: &str, now: u64) -> Vec<PendingClose> {
    let v: Value = serde_json::from_str(raw).unwrap_or_default();
    let list = v["closes"].as_array().cloned().unwrap_or_default();
    list.iter()
        .filter_map(|e| {
            let machine = e["machine"].as_str().filter(|m| !m.is_empty())?;
            let open_id = e["open_id"].as_str().filter(|o| valid_open_id(o))?;
            let at = e["at"].as_u64()?;
            (now.saturating_sub(at) < KEPT_FOR.as_secs()).then(|| PendingClose {
                machine: machine.to_string(),
                open_id: open_id.to_string(),
                opened: e["opened"].as_bool().unwrap_or(true),
                at,
            })
        })
        .collect()
}

fn to_json<'a>(list: impl Iterator<Item = &'a PendingClose>) -> String {
    let list: Vec<Value> = list
        .map(
            |c| json!({"machine": c.machine, "open_id": c.open_id, "opened": c.opened, "at": c.at}),
        )
        .collect();
    json!({ "closes": list }).to_string()
}

struct Held {
    close: PendingClose,
    /// The closed tab's own link takes it until then.
    own_until: Option<Instant>,
}

#[derive(Default)]
struct State {
    list: Vec<Held>,
    /// Per machine: when it is tried next and how long the wait was.
    next: HashMap<String, (Instant, Duration)>,
    /// The file was read: before that nothing is written, so nothing in it is lost.
    loaded: bool,
    /// The file is there but can be neither read nor set aside: it is never written over.
    read_only: bool,
    dirty: bool,
    /// The worker runs.
    started: bool,
}

/// The list, its file and its worker.
pub struct Closes {
    file: PathBuf,
    connector: Arc<dyn Connector>,
    times: Times,
    st: Mutex<State>,
    cv: Condvar,
    /// Held over a write, so an older list never lands over a newer one.
    writing: Mutex<()>,
}

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Closes {
    pub fn new(profile: &Path, connector: Arc<dyn Connector>, times: Times) -> Arc<Self> {
        Arc::new(Self {
            file: profile.join("remote-closes.json"),
            connector,
            times,
            st: Mutex::new(State::default()),
            cv: Condvar::new(),
            writing: Mutex::new(()),
        })
    }

    /// The tabs are back: the worker starts, reads the file and leaves out every session a tab here shows (`open`).
    /// Never blocks. Only the first call counts.
    pub fn start(self: &Arc<Self>, open: Vec<String>) {
        if std::mem::replace(&mut lk(&self.st).started, true) {
            return;
        }
        let me = Arc::clone(self);
        let r = std::thread::Builder::new()
            .name("flare-remote-closes".into())
            .spawn(move || {
                me.load(&open);
                me.run();
            });
        if let Err(e) = r {
            log::warn!("could not start the remote closes' worker: {e}");
        }
    }

    /// A person closed the tab of session `open_id`. Called before its link hears of it. Never blocks.
    pub fn add(&self, machine: &str, open_id: &str, opened: bool) {
        if !valid_open_id(open_id) {
            return;
        }
        let mut st = lk(&self.st);
        st.list.retain(|h| h.close.open_id != open_id);
        st.list.push(Held {
            close: PendingClose {
                machine: machine.to_string(),
                open_id: open_id.to_string(),
                opened,
                at: now_secs(),
            },
            own_until: Some(Instant::now() + self.times.own_link),
        });
        let over = st.list.len().saturating_sub(MAX_CLOSES);
        st.list.drain(..over);
        st.dirty = true;
        self.cv.notify_all();
    }

    /// The host said that the session is gone.
    pub fn done(&self, open_id: &str) {
        let mut st = lk(&self.st);
        let Some(i) = st.list.iter().position(|h| h.close.open_id == open_id) else {
            return;
        };
        let machine = st.list.remove(i).close.machine;
        // The next close there starts with the short wait again.
        if !st.list.iter().any(|h| h.close.machine == machine) {
            st.next.remove(&machine);
        }
        st.dirty = true;
        self.cv.notify_all();
    }

    /// The closed tab's own link ended without a word from the host: the worker takes the close.
    pub fn free(&self, open_id: &str) {
        let first = self.times.first;
        let mut st = lk(&self.st);
        let Some(h) = st.list.iter_mut().find(|h| h.close.open_id == open_id) else {
            return;
        };
        h.own_until = None;
        let machine = h.close.machine.clone();
        st.next
            .entry(machine)
            .or_insert((Instant::now() + first, first));
        self.cv.notify_all();
    }

    /// A tab's link reached `machine`: what it was not told yet goes now.
    pub fn reached(&self, machine: &str) {
        let mut st = lk(&self.st);
        if st.list.iter().any(|h| h.close.machine == machine) {
            st.next
                .insert(machine.to_string(), (Instant::now(), self.times.first));
            self.cv.notify_all();
        }
    }

    /// The closes not confirmed yet.
    #[cfg(test)]
    pub fn pending(&self) -> Vec<PendingClose> {
        lk(&self.st).list.iter().map(|h| h.close.clone()).collect()
    }

    /// BLOCKING (one small write), the quit's: what is not in the file yet is written now.
    pub fn flush(&self) {
        // Closed before the worker read the file: what is in it stays.
        if lk(&self.st).dirty && !lk(&self.st).loaded {
            self.load(&[]);
        }
        self.write();
    }

    /// BLOCKING: the file joins the closes made since the start.
    fn load(&self, open: &[String]) {
        let (saved, read_only) = match open_text(&self.file) {
            Opened::Text(raw) => (parse(&raw, now_secs()), false),
            Opened::Missing => (Vec::new(), false),
            Opened::Unreadable { moved_aside } => (Vec::new(), !moved_aside),
        };
        let mut st = lk(&self.st);
        if st.loaded {
            return;
        }
        st.loaded = true;
        st.read_only = read_only;
        let new = std::mem::take(&mut st.list);
        let all = saved.len();
        st.list = saved
            .into_iter()
            .filter(|c| !open.contains(&c.open_id))
            .filter(|c| !new.iter().any(|h| h.close.open_id == c.open_id))
            .map(|close| Held {
                close,
                own_until: None,
            })
            .collect();
        st.dirty |= st.list.len() != all;
        st.list.extend(new);
    }

    /// BLOCKING. False when the file could not be written: it stays to be written.
    fn write(&self) -> bool {
        let _one = lk(&self.writing);
        let text = {
            let mut st = lk(&self.st);
            if !st.dirty || !st.loaded || st.read_only {
                return true;
            }
            st.dirty = false;
            to_json(st.list.iter().map(|h| &h.close))
        };
        match write_atomic(&self.file, &text) {
            Ok(()) => true,
            Err(e) => {
                log::warn!("remote-closes.json could not be written: {e}");
                lk(&self.st).dirty = true;
                false
            }
        }
    }

    /// The machine to try now, or how long until one is due (None: nothing waits).
    fn due(&self, st: &mut State, now: Instant) -> Result<String, Option<Duration>> {
        let mut wait: Option<Duration> = None;
        for i in 0..st.list.len() {
            let own = st.list[i].own_until.filter(|t| *t > now);
            let machine = st.list[i].close.machine.clone();
            let at = match own {
                Some(t) => t,
                // A close with no try planned (saved by an earlier run, or whose tab never had a link) goes at once.
                None => {
                    st.next
                        .entry(machine.clone())
                        .or_insert((now, self.times.first))
                        .0
                }
            };
            if at <= now {
                return Ok(machine);
            }
            let left = at - now;
            wait = Some(wait.map_or(left, |w| w.min(left)));
        }
        Err(wait)
    }

    fn run(&self) {
        loop {
            let wrote = self.write();
            let machine = {
                let mut st = lk(&self.st);
                match self.due(&mut st, Instant::now()) {
                    Ok(m) => m,
                    Err(_) if st.dirty && wrote => continue,
                    Err(wait) => {
                        // A write that failed is tried again too.
                        let wait = if wrote {
                            wait
                        } else {
                            Some(wait.map_or(self.times.first, |w| w.min(self.times.first)))
                        };
                        // sync-ok: the closes' own worker waits for its next try
                        match wait {
                            Some(d) => drop(self.cv.wait_timeout(st, d)),
                            None => drop(self.cv.wait(st)),
                        }
                        continue;
                    }
                }
            };
            self.deliver(&machine);
        }
    }

    /// One link to `machine`, and every close it has not heard goes over it.
    fn deliver(&self, machine: &str) {
        let now = Instant::now();
        let mine: Vec<PendingClose> = {
            let mut st = lk(&self.st);
            // The next try is planned first, so a machine reached meanwhile is not planned later again.
            let waited = st.next.get(machine).map_or(self.times.first, |n| n.1);
            let next = (waited * 2).min(self.times.longest);
            st.next.insert(machine.to_string(), (now + waited, next));
            st.list
                .iter()
                .filter(|h| h.close.machine == machine && h.own_until.is_none_or(|t| t <= now))
                .map(|h| h.close.clone())
                .collect()
        };
        let mut link = match self.connector.connect_quiet(machine) {
            Ok(l) => l,
            Err(e) => {
                log::info!(
                    "{} closed remote tab(s) wait for {machine}: {e}",
                    mine.len()
                );
                return;
            }
        };
        for c in mine {
            let told = match tell(&mut *link, &c.open_id, self.times.call) {
                Ok(t) => t,
                Err(e) => {
                    log::info!("the link to {machine} broke under a close: {e}");
                    return;
                }
            };
            let age = Duration::from_secs(now_secs().saturating_sub(c.at));
            let over = match told {
                Told::Gone => true,
                Told::NotThere => c.opened || age >= self.times.open_may_land,
                // An older host gives an id again after a restart, so a late close by id could end another session.
                Told::TooOld => true,
                Told::Later => false,
            };
            log::info!("a closed remote tab on {machine}: {told:?}");
            if over {
                self.done(&c.open_id);
            }
        }
    }
}

#[cfg(test)]
#[path = "remote_closes_tests.rs"]
mod tests;
