//! Session search, the part between the reader (`flare_convo::search`) and the sheet: which folders are searched, the
//! rows as they arrive, and whether a session can be opened again.
//!
//! What was said in a session is in these rows only, and only while the sheet is open: nothing here writes, logs a
//! word, a folder or a title of it, or hands it on, and the types that hold it have no `Debug`. The file system is read
//! on the search's own threads, never on the UI thread (rule 34).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use flare_convo::search::{self, Event, Match, Part, Query, RESULTS_MAX, Store};
use flare_shells::list::{ShellDef, shell_by_id};
use flare_shells::resume::with_fork;
use flare_tabs::restore::{SessionLookup, is_unsafe_restore_folder};

use crate::accounts::{OWN_SUFFIX, account_dir, is_link};

/// The rows the sheet keeps: the newest ones.
pub const ROWS_MAX: usize = RESULTS_MAX;
/// How long the keys must rest before a search reads anything.
const REST: Duration = Duration::from_millis(150);
/// The rest is slept in pieces this long, so a new keystroke ends the thread soon.
const SLICE: Duration = Duration::from_millis(15);

/// An extra Claude account Flare lists, as the window knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    /// A tab for this account gets the account's own folder in its environment. Not so while the accounts share one
    /// live login (rule 1730): Claude then never looks in that folder.
    pub reached: bool,
}

/// The `projects` folders to search: the user's own Claude folder, then every account folder of the profile. An
/// account's `projects` counts only when it is a real folder: a link is the user's own store again (rule 1543). The
/// folders kept aside there (`projects.own`, `projects.own-2`) are read too. BLOCKING (the search's worker).
pub fn stores_of(claude_dir: Option<&Path>, profile: Option<&Path>) -> Vec<Store> {
    let mut out: Vec<Store> = claude_dir
        .map(|d| Store {
            projects: d.join("projects"),
            account: None,
            aside: false,
        })
        .into_iter()
        .collect();
    let Some(profile) = profile else {
        return out;
    };
    let aside = format!("projects{OWN_SUFFIX}");
    for id in names_in(&profile.join("accounts").join("claude")) {
        let Some(dir) = account_dir(profile, "claude", &id).filter(|d| is_real_dir(d)) else {
            continue;
        };
        for name in names_in(&dir) {
            let kept_aside = name
                .strip_prefix(&aside)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'));
            let projects = dir.join(&name);
            if (name == "projects" || kept_aside) && is_real_dir(&projects) {
                out.push(Store {
                    projects,
                    account: Some(id.clone()),
                    aside: kept_aside,
                });
            }
        }
    }
    out
}

/// The names in a folder, sorted; none when it cannot be read.
fn names_in(dir: &Path) -> Vec<String> {
    // sync-ok: runs on the session search's worker
    let Ok(listing) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = listing
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

fn is_real_dir(p: &Path) -> bool {
    !is_link(p) && p.is_dir()
}

/// Why a session cannot be opened again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    FolderGone,
    FolderUnknown,
    /// A folder on another computer is never looked at (`is_unsafe_restore_folder`).
    FolderFar,
    AccountRemoved,
    /// It is in a folder Claude does not look in when it resumes.
    Apart,
    /// The shell new tabs open in (its name) has no resume line.
    Shell(String),
    /// A hidden session that serves another computer holds it (rule 1302).
    HiddenHere,
    /// Its transcript is gone, or holds no message of the person any more.
    NotThere,
}

impl Why {
    /// What the row says.
    pub fn words(&self) -> String {
        match self {
            Why::FolderGone => "Its folder is gone.".into(),
            Why::FolderUnknown => "Flare cannot tell its folder.".into(),
            Why::FolderFar => "Its folder is on another computer.".into(),
            Why::AccountRemoved => "Its account was removed from Flare.".into(),
            Why::Apart => "It is in an old account folder where Claude cannot resume it.".into(),
            Why::Shell(name) => {
                format!("New tabs open in {name}. Flare cannot resume Claude there.")
            }
            Why::HiddenHere => "It is open in a session from another computer.".into(),
            Why::NotThere => "Claude can no longer resume it.".into(),
        }
    }
}

/// A session of the list. `title`, `line` and `folder_shown` are clean and short, ready to draw.
#[derive(Clone)]
pub struct Hit {
    pub id: String,
    pub title: Vec<Part>,
    pub line: Vec<Part>,
    /// NOT cleaned: only to open the session in.
    pub folder: Option<String>,
    pub folder_shown: String,
    pub modified: SystemTime,
    /// The account whose own folder holds it, `None` for the store every account shares.
    pub account: Option<String>,
    pub aside: bool,
    /// Set when it cannot be opened.
    pub why: Option<Why>,
}

impl Hit {
    fn new(m: Match, stores: &[Store]) -> Hit {
        let store = stores.get(m.found.store);
        Hit {
            id: m.found.id,
            title: m.title,
            line: m.line,
            folder: m.folder,
            folder_shown: m.folder_shown,
            modified: m.found.modified,
            account: store.and_then(|s| s.account.clone()),
            aside: store.is_some_and(|s| s.aside),
            why: None,
        }
    }

    /// When it was last written to, in words.
    pub fn when(&self, now: SystemTime) -> String {
        ago_words(
            now.duration_since(self.modified)
                .unwrap_or_default()
                .as_secs(),
        )
    }
}

/// "just now", "5 min ago", "3 h ago", "2 days ago".
pub fn ago_words(seconds: u64) -> String {
    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86_400 => format!("{} h ago", seconds / 3600),
        86_400..172_800 => "1 day ago".into(),
        _ => format!("{} days ago", seconds / 86_400),
    }
}

/// What the account and the folder of a session say against opening it. A folder that can be on another computer is
/// never handed to `is_dir`. BLOCKING (a worker).
fn why_not(hit: &Hit, accounts: &[Listed], is_dir: &dyn Fn(&str) -> bool) -> Option<Why> {
    if let Some(id) = &hit.account {
        match accounts.iter().find(|a| a.id == *id) {
            None => return Some(Why::AccountRemoved),
            Some(a) if hit.aside || !a.reached => return Some(Why::Apart),
            Some(_) => {}
        }
    }
    match hit.folder.as_deref() {
        None | Some("") => Some(Why::FolderUnknown),
        Some(f) if is_unsafe_restore_folder(f) => Some(Why::FolderFar),
        Some(f) if !is_dir(f) => Some(Why::FolderGone),
        Some(_) => None,
    }
}

/// What [`check_open`] asks.
pub struct Check<'a> {
    pub accounts: &'a [Listed],
    pub is_dir: &'a dyn Fn(&str) -> bool,
    pub lookup: &'a dyn SessionLookup,
    /// The shell new tabs open in, as the settings name it.
    pub shell: Option<&'a str>,
    pub shells: &'a [ShellDef],
}

/// Whether a new tab can resume the session, looked at again right before it opens. BLOCKING (a worker).
pub fn check_open(hit: &Hit, by: &Check) -> Result<(), Why> {
    if let Some(why) = why_not(hit, by.accounts, by.is_dir) {
        return Err(why);
    }
    let folder = hit.folder.as_deref().unwrap_or_default();
    if !by.lookup.used_in(folder, &hit.id, hit.account.as_deref()) {
        return Err(Why::NotThere);
    }
    let shell = shell_by_id(by.shell, by.shells);
    // A shell has a launch that forks a session exactly when it has one that resumes it; a plain resume launch comes
    // without a word when the shell has none.
    if shell.is_none_or(|s| with_fork(s, &hit.id, false).is_none()) {
        let name = shell.map_or("an unknown shell", |s| s.name.as_str());
        return Err(Why::Shell(name.to_string()));
    }
    Ok(())
}

/// What the workers answer. Each answer names the search it belongs to.
pub enum SearchMsg {
    Hit {
        seq: u64,
        hit: Box<Hit>,
    },
    Done {
        seq: u64,
        cut: bool,
        capped: bool,
    },
    /// The answer of [`check_open`] for session `id`: `why` when it cannot be opened.
    Checked {
        seq: u64,
        id: String,
        why: Option<Why>,
    },
}

/// A [`SearchMsg`] that can sit in a `UiMsg` (which is `Debug`): it prints its kind only, never what was said.
pub struct SearchMsgBox(pub SearchMsg);

impl std::fmt::Debug for SearchMsgBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0 {
            SearchMsg::Hit { .. } => "SearchMsg::Hit",
            SearchMsg::Done { .. } => "SearchMsg::Done",
            SearchMsg::Checked { .. } => "SearchMsg::Checked",
        })
    }
}

/// One search to start: what [`Sheet::edit`] gives for [`start`].
pub struct Ask {
    pub seq: u64,
    stop: Arc<AtomicBool>,
    query: Query,
}

/// Where a search looks, and what it needs to say which sessions can be opened.
pub struct Places {
    pub claude_dir: Option<PathBuf>,
    pub profile: Option<PathBuf>,
    pub accounts: Vec<Listed>,
    pub is_dir: Arc<dyn Fn(&str) -> bool + Send + Sync>,
}

/// Runs the search on a worker once the keys have rested. `post` is called from its threads.
pub fn start(ask: Ask, places: Places, post: Arc<dyn Fn(SearchMsg) + Send + Sync>) {
    let seq = ask.seq;
    let answer = Arc::clone(&post);
    let spawned = std::thread::Builder::new()
        .name("flare-session-search".into())
        .spawn(move || {
            if rested(&ask.stop) {
                look(&ask, &places, &*answer);
            }
        });
    if let Err(e) = spawned {
        log::warn!("session search: no worker: {:?}", e.kind());
        post(SearchMsg::Done {
            seq,
            cut: false,
            capped: false,
        });
    }
}

/// Waits [`REST`]; false when the search was stopped meanwhile.
fn rested(stop: &AtomicBool) -> bool {
    let end = Instant::now() + REST;
    while Instant::now() < end {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(SLICE); // sync-ok: the session search's worker waits for the keys to rest
    }
    !stop.load(Ordering::Relaxed)
}

fn look(ask: &Ask, places: &Places, post: &(dyn Fn(SearchMsg) + Send + Sync)) {
    let seq = ask.seq;
    let stores = stores_of(places.claude_dir.as_deref(), places.profile.as_deref());
    // Many sessions share a folder, and one on a drive that is gone answers slowly: its answer is kept for this search.
    let asked: Mutex<HashMap<String, bool>> = Mutex::new(HashMap::new());
    let is_dir = |folder: &str| {
        let answers = || asked.lock().unwrap_or_else(PoisonError::into_inner);
        // The lock is let go before the folder is looked at: the other threads go on meanwhile.
        let kept = answers().get(folder).copied();
        if let Some(there) = kept {
            return there;
        }
        let there = (places.is_dir)(folder);
        answers().insert(folder.to_string(), there);
        there
    };
    search::run(&stores, &ask.query, &ask.stop, &|event| {
        post(match event {
            Event::Hit(m) => {
                let mut hit = Hit::new(*m, &stores);
                hit.why = why_not(&hit, &places.accounts, &is_dir);
                SearchMsg::Hit {
                    seq,
                    hit: Box::new(hit),
                }
            }
            Event::Done { cut, capped } => SearchMsg::Done { seq, cut, capped },
        });
    });
}

/// How the list of rows changed: first a row went, then the new one came in, then the last one fell off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Added {
    /// The place of a row for the same session that the new one takes over from.
    pub removed: Option<usize>,
    /// The new row's place (after `removed` went).
    pub at: usize,
    /// The last row went: there were more than [`ROWS_MAX`].
    pub popped: bool,
}

/// What the window does with the answer of [`check_open`].
pub enum Answer {
    Open(Box<Hit>),
    /// It cannot be opened: this row now says why.
    Stays(usize),
}

/// A number no other search of this run has, so an answer for a sheet that was closed never fits the next one.
fn next_seq() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

/// The sheet's state while it is open. Closing or dropping it stops its search.
pub struct Sheet {
    query: String,
    seq: u64,
    stop: Arc<AtomicBool>,
    /// Newest first.
    rows: Vec<Hit>,
    /// The session the person moved to; the top row until then.
    picked: Option<String>,
    /// Enough is typed to search for.
    asked: bool,
    searching: bool,
    cut: bool,
    capped: bool,
    /// The session a worker looks at before it opens.
    opening: Option<Box<Hit>>,
}

impl Default for Sheet {
    fn default() -> Self {
        Sheet {
            query: String::new(),
            seq: next_seq(),
            stop: Arc::new(AtomicBool::new(false)),
            rows: Vec::new(),
            picked: None,
            asked: false,
            searching: false,
            cut: false,
            capped: false,
            opening: None,
        }
    }
}

impl Drop for Sheet {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Sheet {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn rows(&self) -> &[Hit] {
        &self.rows
    }

    /// The typed text changed: the running search stops and its rows go. The search to start, when enough is typed.
    pub fn edit(&mut self, text: &str) -> Option<Ask> {
        self.close();
        self.query = text.to_string();
        let query = Query::new(text)?;
        self.asked = true;
        self.searching = true;
        Some(Ask {
            seq: self.seq,
            stop: Arc::clone(&self.stop),
            query,
        })
    }

    /// Stops the search, forgets everything and makes every answer still under way a late one.
    pub fn close(&mut self) {
        // The old state's drop sets its stop flag.
        *self = Sheet::default();
    }

    /// Puts a session at its place. `None` when nothing changed: a late answer, one older than a full list, or a
    /// session that is there already.
    pub fn add(&mut self, seq: u64, hit: Hit) -> Option<Added> {
        if seq != self.seq {
            return None;
        }
        // A session can be in two stores: the row that can be opened stays, then the one of the store every account
        // shares, then the newer one.
        let rank = |h: &Hit| (h.why.is_none(), h.account.is_none(), h.modified);
        let removed = self.rows.iter().position(|r| r.id == hit.id);
        if removed.is_some_and(|i| rank(&self.rows[i]) >= rank(&hit)) {
            return None;
        }
        if let Some(i) = removed {
            self.rows.remove(i);
        }
        // Newest first; two of the same time stand in the order of their ids.
        let at = self
            .rows
            .partition_point(|r| (hit.modified, &r.id) < (r.modified, &hit.id));
        if at >= ROWS_MAX {
            return None;
        }
        self.rows.insert(at, hit);
        let popped = self.rows.len() > ROWS_MAX;
        self.rows.truncate(ROWS_MAX);
        // The picked row fell off: the last one is the nearest.
        if self.picked.is_some() && self.at_picked().is_none() {
            self.picked = self.rows.last().map(|r| r.id.clone());
        }
        Some(Added {
            removed,
            at,
            popped,
        })
    }

    /// The search is over. False for a late answer.
    pub fn done(&mut self, seq: u64, cut: bool, capped: bool) -> bool {
        if seq != self.seq {
            return false;
        }
        self.searching = false;
        self.cut = cut;
        self.capped = capped;
        true
    }

    fn at_picked(&self) -> Option<usize> {
        let id = self.picked.as_ref()?;
        self.rows.iter().position(|r| r.id == *id)
    }

    /// The place of the picked row: the top one until the person moves.
    pub fn at(&self) -> Option<usize> {
        self.at_picked()
            .or_else(|| (!self.rows.is_empty()).then_some(0))
    }

    /// Down or Up: the next row, around the ends as in Find a tab.
    pub fn step(&mut self, down: bool) {
        let Some(at) = self.at() else {
            return;
        };
        let to = if down {
            (at + 1) % self.rows.len()
        } else {
            at.checked_sub(1).unwrap_or(self.rows.len() - 1)
        };
        self.picked = Some(self.rows[to].id.clone());
    }

    /// The pick goes to row `at`. False when there is no such row.
    pub fn pick(&mut self, at: usize) -> bool {
        let Some(row) = self.rows.get(at) else {
            return false;
        };
        self.picked = Some(row.id.clone());
        true
    }

    pub fn picked(&self) -> Option<&Hit> {
        self.rows.get(self.at()?)
    }

    /// The picked session, for a worker that asks [`check_open`]. `None` with no row, and while a worker still looks at
    /// this one: Enter twice never opens two tabs. Another session takes the place of the one looked at, whose answer
    /// is then a late one.
    pub fn begin_open(&mut self) -> Option<Hit> {
        let hit = self.picked()?.clone();
        if self.opening.as_ref().is_some_and(|h| h.id == hit.id) {
            return None;
        }
        self.opening = Some(Box::new(hit.clone()));
        Some(hit)
    }

    /// A worker looks at the picked session now.
    #[cfg(test)]
    pub fn is_opening(&self) -> bool {
        self.opening.is_some()
    }

    /// The worker's answer. `None` for a late one, and when the row that cannot be opened is no longer in the list.
    pub fn checked(&mut self, seq: u64, id: &str, why: Option<Why>) -> Option<Answer> {
        if seq != self.seq || self.opening.as_ref().is_none_or(|h| h.id != id) {
            return None;
        }
        let hit = self.opening.take()?;
        match why {
            None => Some(Answer::Open(hit)),
            Some(why) => self.refuse(id, why).map(Answer::Stays),
        }
    }

    /// The row of session `id` says why it cannot be opened. Its place.
    pub fn refuse(&mut self, id: &str, why: Why) -> Option<usize> {
        let at = self.rows.iter().position(|r| r.id == id)?;
        self.rows[at].why = Some(why);
        Some(at)
    }

    /// The line at the foot; empty when there is nothing to say.
    pub fn note(&self) -> &'static str {
        if !self.asked {
            "Type two characters or more."
        } else if self.searching {
            "Searching..."
        } else if self.rows.len() >= ROWS_MAX && self.capped {
            "Only the newest 100 are shown."
        } else if self.capped {
            "Older sessions were not searched."
        } else if self.cut {
            "Only the newest part of very long sessions was searched."
        } else if self.rows.is_empty() {
            "No session has these words."
        } else {
            ""
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};

    use flare_agent::resume::encode_cwd;
    use serde_json::json;

    const CWD: &str = "/work/alpha";
    const ACCOUNT: &str = "3fa9c2d1";
    const LONG: Duration = Duration::from_secs(30);

    fn id(n: usize) -> String {
        format!("{n:08x}-0000-4000-8000-000000000000")
    }

    fn at_second(s: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + s)
    }

    /// Session `n`, last written at second `s`.
    fn hit(n: usize, s: u64) -> Hit {
        let part = |text: &str| {
            vec![Part {
                text: text.into(),
                hit: false,
            }]
        };
        Hit {
            id: id(n),
            title: part("a secret title"),
            line: part("a secret line"),
            folder: Some(CWD.into()),
            folder_shown: CWD.into(),
            modified: at_second(s),
            account: None,
            aside: false,
            why: None,
        }
    }

    fn ids(sheet: &Sheet) -> Vec<String> {
        sheet.rows().iter().map(|r| r.id.clone()).collect()
    }

    fn picked(sheet: &Sheet) -> Option<String> {
        sheet.picked().map(|h| h.id.clone())
    }

    fn listed(reached: bool) -> Vec<Listed> {
        vec![Listed {
            id: ACCOUNT.into(),
            reached,
        }]
    }

    /// A session file of the folder `cwd` in which the person said `text`.
    fn transcript(projects: &Path, n: usize, cwd: &str, text: &str) {
        let dir = projects.join(encode_cwd(cwd));
        fs::create_dir_all(&dir).expect("a project folder");
        let line = json!({"type": "user", "entrypoint": "cli", "cwd": cwd,
            "message": {"role": "user", "content": text}});
        fs::write(dir.join(format!("{}.jsonl", id(n))), format!("{line}\n")).expect("a transcript");
    }

    fn account_projects(profile: &Path, name: &str) -> PathBuf {
        let dir = account_dir(profile, "claude", ACCOUNT).expect("an account id");
        dir.join(name)
    }

    fn begin(ask: Ask, claude: &Path, profile: &Path) -> Receiver<SearchMsg> {
        begin_with(ask, claude, profile, Arc::new(|_: &str| true))
    }

    fn begin_with(
        ask: Ask,
        claude: &Path,
        profile: &Path,
        is_dir: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    ) -> Receiver<SearchMsg> {
        let (tx, rx) = channel();
        let places = Places {
            claude_dir: Some(claude.to_path_buf()),
            profile: Some(profile.to_path_buf()),
            accounts: listed(true),
            is_dir,
        };
        start(
            ask,
            places,
            Arc::new(move |m| {
                let _ = tx.send(m);
            }),
        );
        rx
    }

    /// Hands every answer to the sheet until the search is over.
    fn take_all(sheet: &mut Sheet, rx: &Receiver<SearchMsg>) {
        loop {
            match rx.recv_timeout(LONG).expect("the search answers") {
                SearchMsg::Hit { seq, hit } => {
                    sheet.add(seq, *hit);
                }
                SearchMsg::Done { seq, cut, capped } => {
                    assert!(sheet.done(seq, cut, capped));
                    return;
                }
                SearchMsg::Checked { .. } => panic!("nothing was opened"),
            }
        }
    }

    #[test]
    fn a_linked_account_folder_is_not_read_twice_and_a_real_one_is() {
        let tmp = tempfile::tempdir().expect("tmp");
        let (claude, profile) = (tmp.path().join("claude"), tmp.path().join("profile"));
        transcript(&claude.join("projects"), 1, CWD, "a needle");
        let own = account_projects(&profile, "projects");
        fs::create_dir_all(own.parent().expect("the account folder")).expect("dir");
        crate::accounts::dir_link(&claude.join("projects"), &own).expect("link");
        // No account ids: never looked in.
        for other in ["default", "notes"] {
            let dir = profile.join("accounts/claude").join(other);
            fs::create_dir_all(dir.join("projects")).expect("dir");
        }
        let main = Store {
            projects: claude.join("projects"),
            account: None,
            aside: false,
        };
        assert_eq!(
            stores_of(Some(&claude), Some(&profile)),
            std::slice::from_ref(&main)
        );
        assert_eq!(stores_of(Some(&claude), None), std::slice::from_ref(&main));

        let profile = tmp.path().join("other");
        let own = account_projects(&profile, "projects");
        transcript(&own, 2, CWD, "a needle");
        let real = Store {
            projects: own,
            account: Some(ACCOUNT.into()),
            aside: false,
        };
        assert_eq!(stores_of(Some(&claude), Some(&profile)), [main, real]);

        let mut sheet = Sheet::default();
        let ask = sheet.edit("needle").expect("enough typed");
        assert_eq!(sheet.note(), "Searching...");
        take_all(&mut sheet, &begin(ask, &claude, &profile));
        let mut found = ids(&sheet);
        found.sort();
        assert_eq!(found, [id(1), id(2)]);
        for row in sheet.rows() {
            let own = row.id == id(2);
            assert_eq!(row.account.as_deref(), own.then_some(ACCOUNT));
            assert_eq!(row.why, None);
        }
        assert_eq!(sheet.note(), "");
    }

    #[test]
    fn a_folder_many_sessions_share_is_not_looked_at_for_each() {
        let tmp = tempfile::tempdir().expect("tmp");
        for n in 0..10 {
            transcript(&tmp.path().join("projects"), n, CWD, "a needle");
        }
        let looks = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&looks);
        let is_dir = Arc::new(move |_: &str| {
            count.fetch_add(1, Ordering::SeqCst);
            false
        });
        let mut sheet = Sheet::default();
        let ask = sheet.edit("needle").expect("enough typed");
        let rx = begin_with(ask, tmp.path(), &tmp.path().join("profile"), is_dir);
        take_all(&mut sheet, &rx);
        assert_eq!(sheet.rows().len(), 10);
        assert!(sheet.rows().iter().all(|r| r.why == Some(Why::FolderGone)));
        // Each thread can ask once before the first answer is kept.
        let looks = looks.load(Ordering::SeqCst);
        assert!((1..=search::THREADS_MAX).contains(&looks), "{looks}");
    }

    #[test]
    fn an_old_set_aside_folder_is_read_and_cannot_open() {
        let tmp = tempfile::tempdir().expect("tmp");
        let (claude, profile) = (tmp.path().join("claude"), tmp.path().join("profile"));
        transcript(
            &account_projects(&profile, "projects.own"),
            1,
            CWD,
            "needle",
        );
        transcript(
            &account_projects(&profile, "projects.own-2"),
            2,
            CWD,
            "needle",
        );
        transcript(
            &account_projects(&profile, "projects.owner"),
            3,
            CWD,
            "needle",
        );
        let mut sheet = Sheet::default();
        let ask = sheet.edit("needle").expect("enough typed");
        take_all(&mut sheet, &begin(ask, &claude, &profile));
        let mut found = ids(&sheet);
        found.sort();
        assert_eq!(found, [id(1), id(2)]);
        assert!(sheet.rows().iter().all(|r| r.why == Some(Why::Apart)));
    }

    #[test]
    fn a_new_query_stops_the_old_search_and_drops_its_late_answers() {
        let mut sheet = Sheet::default();
        assert!(sheet.edit("n").is_none(), "too little is typed");
        assert_eq!(sheet.note(), "Type two characters or more.");
        let old = sheet.edit("ne").expect("enough typed");
        assert!(sheet.add(old.seq, hit(1, 1)).is_some());
        let new = sheet.edit("nee").expect("enough typed");
        assert!(old.stop.load(Ordering::Relaxed));
        assert!(!new.stop.load(Ordering::Relaxed));
        assert!(sheet.rows().is_empty());
        assert!(sheet.add(old.seq, hit(1, 1)).is_none());
        assert!(!sheet.done(old.seq, false, false));
        assert_eq!(sheet.note(), "Searching...");
        // A stopped search ends without a word: its worker lets go of the channel.
        let tmp = tempfile::tempdir().expect("tmp");
        let rx = begin(old, tmp.path(), tmp.path());
        assert!(matches!(
            rx.recv_timeout(LONG),
            Err(RecvTimeoutError::Disconnected)
        ));
        assert!(sheet.done(new.seq, false, false));
        assert_eq!(sheet.note(), "No session has these words.");
    }

    #[test]
    fn closing_stops_the_search_and_forgets_the_rows() {
        let mut sheet = Sheet::default();
        let ask = sheet.edit("needle").expect("enough typed");
        sheet.add(ask.seq, hit(1, 1));
        assert!(sheet.begin_open().is_some());
        sheet.close();
        assert!(ask.stop.load(Ordering::Relaxed));
        assert!(sheet.rows().is_empty() && sheet.query().is_empty());
        assert!(sheet.checked(ask.seq, &id(1), None).is_none());
        // Dropped with no close, and the next sheet takes no answer meant for it.
        let ask = sheet.edit("needle").expect("enough typed");
        drop(sheet);
        assert!(ask.stop.load(Ordering::Relaxed));
        let mut next = Sheet::default();
        assert!(next.add(ask.seq, hit(1, 1)).is_none());
        let again = next.edit("needle").expect("enough typed");
        assert_ne!(again.seq, ask.seq);
    }

    #[test]
    fn rows_stay_newest_first_as_they_arrive_and_the_pick_stays_on_its_session() {
        let mut sheet = Sheet::default();
        let seq = sheet.edit("needle").expect("enough typed").seq;
        let put = |sheet: &mut Sheet, n, s| sheet.add(seq, hit(n, s)).map(|a| a.at);
        assert_eq!(put(&mut sheet, 1, 10), Some(0));
        assert_eq!(put(&mut sheet, 2, 30), Some(0));
        assert_eq!(put(&mut sheet, 3, 20), Some(1));
        assert_eq!(ids(&sheet), [id(2), id(3), id(1)]);
        sheet.step(true);
        assert_eq!(picked(&sheet), Some(id(3)));
        assert_eq!(put(&mut sheet, 4, 40), Some(0));
        assert_eq!(picked(&sheet), Some(id(3)));
        assert_eq!(sheet.at(), Some(2));
        sheet.step(true);
        assert_eq!(picked(&sheet), Some(id(1)));
        sheet.step(true);
        assert_eq!(picked(&sheet), Some(id(4)), "around the end");
        sheet.step(false);
        assert_eq!(picked(&sheet), Some(id(1)), "and back");
        sheet.step(true);
        assert_eq!(put(&mut sheet, 5, 50), Some(0));
        assert_eq!(
            picked(&sheet),
            Some(id(4)),
            "the person moved, so it stays there"
        );
        assert!(sheet.pick(4) && !sheet.pick(5));
        assert_eq!(picked(&sheet), Some(id(1)));
    }

    #[test]
    fn until_the_person_moves_the_pick_is_the_top_row() {
        let mut sheet = Sheet::default();
        assert_eq!(sheet.at(), None);
        sheet.step(true);
        assert!(sheet.begin_open().is_none());
        let seq = sheet.edit("needle").expect("enough typed").seq;
        sheet.add(seq, hit(1, 1));
        assert_eq!(picked(&sheet), Some(id(1)));
        sheet.add(seq, hit(2, 2));
        assert_eq!(picked(&sheet), Some(id(2)));
        sheet.step(true);
        // A new text starts at the top again.
        let seq = sheet.edit("needles").expect("enough typed").seq;
        sheet.add(seq, hit(1, 1));
        sheet.add(seq, hit(2, 2));
        assert_eq!(picked(&sheet), Some(id(2)));
    }

    #[test]
    fn at_most_a_hundred_rows_are_kept() {
        let mut sheet = Sheet::default();
        let seq = sheet.edit("needle").expect("enough typed").seq;
        for n in 1..=ROWS_MAX {
            let added = sheet.add(seq, hit(n, n as u64)).expect("a new row");
            assert!(!added.popped);
        }
        assert!(sheet.pick(ROWS_MAX - 1));
        assert!(sheet.add(seq, hit(500, 0)).is_none(), "older than all");
        assert_eq!(
            sheet.add(seq, hit(501, 1000)),
            Some(Added {
                removed: None,
                at: 0,
                popped: true
            })
        );
        assert_eq!(sheet.rows().len(), ROWS_MAX);
        assert_eq!(picked(&sheet), Some(id(2)), "the row next to the lost one");
        assert!(sheet.done(seq, true, true));
        assert_eq!(sheet.note(), "Only the newest 100 are shown.");
    }

    #[test]
    fn a_session_in_two_stores_is_one_row_the_one_that_opens() {
        let mut sheet = Sheet::default();
        let seq = sheet.edit("needle").expect("enough typed").seq;
        let mut apart = hit(1, 30);
        apart.why = Some(Why::Apart);
        sheet.add(seq, hit(2, 20));
        sheet.add(seq, apart.clone());
        assert_eq!(ids(&sheet), [id(1), id(2)]);
        assert_eq!(
            sheet.add(seq, hit(1, 10)),
            Some(Added {
                removed: Some(0),
                at: 1,
                popped: false
            })
        );
        assert_eq!(ids(&sheet), [id(2), id(1)]);
        assert!(sheet.add(seq, apart).is_none());
        assert_eq!(sheet.rows()[1].why, None);
        // Both open: the one every account can resume stays.
        let mut own = hit(1, 40);
        own.account = Some(ACCOUNT.into());
        assert!(sheet.add(seq, own).is_none());
    }

    /// The transcripts Claude can resume: all or none.
    struct Lookup(bool);

    impl SessionLookup for Lookup {
        fn sessions(&self, _cwd: &str) -> Vec<String> {
            Vec::new()
        }

        fn used(&self, _cwd: &str, _id: &str) -> bool {
            self.0
        }
    }

    fn shell(id: &str, name: &str) -> ShellDef {
        ShellDef {
            id: id.into(),
            name: name.into(),
            exe: id.into(),
            args: vec!["-Command".into(), "0".into()],
        }
    }

    /// [`check_open`] where everything but the session's own facts is well.
    fn check(hit: &Hit, accounts: &[Listed], is_dir: &dyn Fn(&str) -> bool) -> Result<(), Why> {
        check_open(
            hit,
            &Check {
                accounts,
                is_dir,
                lookup: &Lookup(true),
                shell: Some("pwsh"),
                shells: &[shell("pwsh", "PowerShell 7")],
            },
        )
    }

    #[test]
    fn a_network_folder_is_never_looked_at() {
        let never = |f: &str| -> bool { panic!("looked at {f}") };
        for folder in [
            "//server/share/app",
            "\\\\server\\share\\app",
            "\\\\?\\UNC\\server\\share",
            "/work\n/alpha",
        ] {
            let mut h = hit(1, 1);
            h.folder = Some(folder.into());
            assert_eq!(why_not(&h, &[], &never), Some(Why::FolderFar), "{folder:?}");
            assert_eq!(check(&h, &[], &never), Err(Why::FolderFar), "{folder:?}");
        }
    }

    #[test]
    fn each_reason_has_its_own_words() {
        let yes = |_: &str| true;
        assert_eq!(check(&hit(1, 1), &[], &yes), Ok(()));
        assert_eq!(
            check(&hit(1, 1), &[], &|_| false).map_err(|w| w.words()),
            Err("Its folder is gone.".into())
        );
        let mut nowhere = hit(1, 1);
        nowhere.folder = None;
        assert_eq!(check(&nowhere, &[], &yes), Err(Why::FolderUnknown));

        let mut own = hit(1, 1);
        own.account = Some(ACCOUNT.into());
        assert_eq!(check(&own, &listed(true), &yes), Ok(()));
        assert_eq!(check(&own, &listed(false), &yes), Err(Why::Apart));
        assert_eq!(check(&own, &[], &yes), Err(Why::AccountRemoved));
        own.aside = true;
        assert_eq!(check(&own, &listed(true), &yes), Err(Why::Apart));
        assert_eq!(check(&own, &[], &yes), Err(Why::AccountRemoved));

        let gone = Check {
            accounts: &[],
            is_dir: &yes,
            lookup: &Lookup(false),
            shell: None,
            shells: &[shell("pwsh", "PowerShell 7")],
        };
        assert_eq!(check_open(&hit(1, 1), &gone), Err(Why::NotThere));

        let all = [
            Why::FolderGone,
            Why::FolderUnknown,
            Why::FolderFar,
            Why::AccountRemoved,
            Why::Apart,
            Why::Shell("Ubuntu".into()),
            Why::HiddenHere,
            Why::NotThere,
        ];
        let words: std::collections::HashSet<String> = all.iter().map(Why::words).collect();
        assert_eq!(words.len(), all.len());
        assert!(words.iter().all(|w| w.ends_with('.')));
    }

    #[test]
    fn a_shell_with_no_resume_line_says_so() {
        let shells = [
            shell("pwsh", "PowerShell 7"),
            shell("wsl:Ubuntu", "Ubuntu (WSL)"),
            // Its launch has no place for the resume line.
            ShellDef {
                args: Vec::new(),
                ..shell("powershell", "Windows PowerShell")
            },
        ];
        let ask = |shell: &str, shells: &[ShellDef]| {
            check_open(
                &hit(1, 1),
                &Check {
                    accounts: &[],
                    is_dir: &|_| true,
                    lookup: &Lookup(true),
                    shell: Some(shell),
                    shells,
                },
            )
            .map_err(|w| w.words())
        };
        assert_eq!(ask("pwsh", &shells), Ok(()));
        assert_eq!(
            ask("wsl:Ubuntu", &shells),
            Err("New tabs open in Ubuntu (WSL). Flare cannot resume Claude there.".into())
        );
        assert!(ask("powershell", &shells).is_err());
        assert!(ask("pwsh", &[]).is_err());
    }

    #[test]
    fn enter_twice_opens_once_and_a_refused_row_says_why() {
        let mut sheet = Sheet::default();
        let seq = sheet.edit("needle").expect("enough typed").seq;
        sheet.add(seq, hit(1, 1));
        sheet.add(seq, hit(2, 2));
        assert!(sheet.begin_open().is_some_and(|h| h.id == id(2)));
        assert!(sheet.begin_open().is_none());
        assert!(
            sheet.checked(seq, &id(1), None).is_none(),
            "another session"
        );
        assert!(matches!(
            sheet.checked(seq, &id(2), Some(Why::FolderGone)),
            Some(Answer::Stays(0))
        ));
        assert_eq!(sheet.rows()[0].why, Some(Why::FolderGone));
        // It is asked again: the folder can be back.
        assert!(sheet.begin_open().is_some());
        assert!(matches!(
            sheet.checked(seq, &id(2), None),
            Some(Answer::Open(h)) if h.id == id(2)
        ));
        // A new text drops the answer.
        assert!(sheet.begin_open().is_some());
        sheet.edit("needles");
        assert!(sheet.checked(seq, &id(2), None).is_none());
    }

    #[test]
    fn a_second_pick_opens_in_place_of_the_first() {
        let mut sheet = Sheet::default();
        let seq = sheet.edit("needle").expect("enough typed").seq;
        sheet.add(seq, hit(1, 1));
        sheet.add(seq, hit(2, 2));
        assert!(sheet.begin_open().is_some_and(|h| h.id == id(2)));
        assert!(sheet.pick(1));
        assert!(sheet.begin_open().is_some_and(|h| h.id == id(1)));
        assert!(sheet.checked(seq, &id(2), None).is_none(), "the first one");
        assert!(matches!(
            sheet.checked(seq, &id(1), None),
            Some(Answer::Open(h)) if h.id == id(1)
        ));
    }

    #[test]
    fn the_debug_text_of_a_message_holds_nothing_said() {
        let said = |m: SearchMsg| format!("{:?}", SearchMsgBox(m));
        let hit = Box::new(hit(1, 1));
        assert_eq!(said(SearchMsg::Hit { seq: 7, hit }), "SearchMsg::Hit");
        assert_eq!(
            said(SearchMsg::Done {
                seq: 7,
                cut: true,
                capped: true
            }),
            "SearchMsg::Done"
        );
        assert_eq!(
            said(SearchMsg::Checked {
                seq: 7,
                id: id(1),
                why: None
            }),
            "SearchMsg::Checked"
        );
    }

    #[test]
    fn the_time_words() {
        for (seconds, words) in [
            (0, "just now"),
            (59, "just now"),
            (60, "1 min ago"),
            (3599, "59 min ago"),
            (3600, "1 h ago"),
            (86_399, "23 h ago"),
            (86_400, "1 day ago"),
            (172_800, "2 days ago"),
            (400 * 86_400, "400 days ago"),
        ] {
            assert_eq!(ago_words(seconds), words);
        }
        let h = hit(1, 100);
        assert_eq!(h.when(at_second(400)), "5 min ago");
        assert_eq!(h.when(at_second(0)), "just now", "a clock set back");
    }
}
