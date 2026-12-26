//! The past agent sessions of a computer: one type for a session and one question (by folder or by words, newest first,
//! with a limit), the same for this computer and for a linked one (`crate::past_far`).
//!
//! It reads what the session search reads (`flare_convo::search`): Claude Code's own transcripts, in the person's Claude
//! folder and in the folders of the accounts Flare lists. Codex and other agents keep their sessions elsewhere and are not
//! read.
//!
//! A session's words are in these rows only, and only while a window that shows them is open: nothing here writes or logs
//! a word, a folder or a title, and the types that hold them have no `Debug`. The file system is read on worker threads,
//! never on the UI thread (rule 34).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use flare_convo::search::{self, Event, Match, Of, Part, Query, RESULTS_MAX, Store};
use flare_shells::list::{ShellDef, shell_by_id};
use flare_shells::resume::with_fork;
use flare_tabs::restore::{SessionLookup, is_unsafe_restore_folder};

use crate::accounts::{OWN_SUFFIX, account_dir, is_link};

/// The agent whose sessions are read.
pub const AGENT: &str = "claude";

/// What to list.
#[derive(Clone, PartialEq, Eq)]
pub struct Want {
    /// Only the sessions that resume in this folder.
    pub folder: Option<String>,
    /// Those of the folders inside `folder` in place of its own.
    pub inside: bool,
    /// Only the sessions that hold these words.
    pub words: Option<String>,
    /// At most this many, the newest ones.
    pub limit: usize,
}

impl Want {
    /// The newest sessions of a computer.
    pub fn latest(limit: usize) -> Want {
        Want {
            folder: None,
            inside: false,
            words: None,
            limit,
        }
    }

    /// The newest sessions of one folder.
    pub fn in_folder(folder: &str, limit: usize) -> Want {
        Want {
            folder: Some(folder.to_string()),
            ..Want::latest(limit)
        }
    }

    /// The newest sessions of the folders inside one, at any depth.
    pub fn inside(folder: &str, limit: usize) -> Want {
        Want {
            inside: true,
            ..Want::in_folder(folder, limit)
        }
    }

    /// What [`Look::folder`] takes.
    pub fn of(&self) -> Option<Of<'_>> {
        let folder = self.folder.as_deref()?;
        Some(Of {
            folder,
            inside: self.inside,
        })
    }

    /// The newest sessions that hold `words`; `None` when too little is typed to search for.
    pub fn with_words(words: &str, limit: usize) -> Option<Want> {
        Query::new(words)?;
        Some(Want {
            words: Some(words.to_string()),
            ..Want::latest(limit)
        })
    }
}

/// [`Want`] with its words ready to look for.
pub struct Look<'a> {
    pub query: Option<&'a Query>,
    pub folder: Option<Of<'a>>,
    pub limit: usize,
}

/// Who runs a session now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Held {
    #[default]
    None,
    /// A tab: one of this window's own, or (a session of a linked computer) one there.
    Tab,
    /// A hidden session that serves another computer (rule 1302).
    Hidden,
}

/// One past session. `title`, `line`, `folder_shown` and `branch` are clean and short, ready to draw.
#[derive(Clone)]
pub struct PastSession {
    /// The linked computer it is on (its id in `machines.json`); `None` for this one.
    pub machine: Option<String>,
    pub id: String,
    pub agent: &'static str,
    pub title: Vec<Part>,
    /// The newest message with the words; without words the last message.
    pub line: Vec<Part>,
    /// NOT cleaned: only to open the session in.
    pub folder: Option<String>,
    pub folder_shown: String,
    pub branch: Option<String>,
    pub modified: SystemTime,
    /// The account whose own folder holds it, `None` for the store every account shares.
    pub account: Option<String>,
    pub aside: bool,
    /// Set when it cannot be opened.
    pub why: Option<Why>,
    pub held: Held,
    /// Its agent works now.
    pub working: bool,
}

impl PastSession {
    fn new(m: Match, stores: &[Store]) -> PastSession {
        let store = stores.get(m.found.store);
        PastSession {
            machine: None,
            id: m.found.id,
            agent: AGENT,
            title: m.title,
            line: m.line,
            folder: m.folder,
            folder_shown: m.folder_shown,
            branch: m.branch,
            modified: m.found.modified,
            account: store.and_then(|s| s.account.clone()),
            aside: store.is_some_and(|s| s.aside),
            why: None,
            held: Held::None,
            working: false,
        }
    }

    /// A session known by its name only: what [`check_open`] needs, and nothing to draw.
    pub fn named(id: &str, folder: &str, account: Option<&str>) -> PastSession {
        PastSession {
            machine: None,
            id: id.to_string(),
            agent: AGENT,
            title: Vec::new(),
            line: Vec::new(),
            folder: Some(folder.to_string()),
            folder_shown: String::new(),
            branch: None,
            modified: SystemTime::UNIX_EPOCH,
            account: account.map(str::to_string),
            aside: false,
            why: None,
            held: Held::None,
            working: false,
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
    // sync-ok: runs on a worker of the past sessions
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
    /// A tab of the linked computer it is on holds it.
    OpenThere,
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
            Why::OpenThere => "It is open in a tab on that computer.".into(),
            Why::NotThere => "Claude can no longer resume it.".into(),
        }
    }

    /// Its word between two computers.
    pub fn word(&self) -> &'static str {
        match self {
            Why::FolderGone => "folder-gone",
            Why::FolderUnknown => "folder-unknown",
            Why::FolderFar => "folder-far",
            Why::AccountRemoved => "account-removed",
            Why::Apart => "apart",
            Why::Shell(_) => "shell",
            Why::HiddenHere => "hidden",
            Why::OpenThere => "open",
            Why::NotThere => "not-there",
        }
    }

    /// The reason of a word another computer sent; one this Flare does not know is that it cannot be resumed.
    pub fn parse(word: &str) -> Why {
        [
            Why::FolderGone,
            Why::FolderUnknown,
            Why::FolderFar,
            Why::AccountRemoved,
            Why::Apart,
            Why::HiddenHere,
            Why::OpenThere,
        ]
        .into_iter()
        .find(|w| w.word() == word)
        .unwrap_or(Why::NotThere)
    }
}

/// What the account and the folder of a session say against opening it. A folder that can be on another computer is
/// never handed to `is_dir`. BLOCKING (a worker).
pub(crate) fn why_not(
    session: &PastSession,
    accounts: &[Listed],
    is_dir: &dyn Fn(&str) -> bool,
) -> Option<Why> {
    if let Some(id) = &session.account {
        match accounts.iter().find(|a| a.id == *id) {
            None => return Some(Why::AccountRemoved),
            Some(a) if session.aside || !a.reached => return Some(Why::Apart),
            Some(_) => {}
        }
    }
    match session.folder.as_deref() {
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
pub fn check_open(session: &PastSession, by: &Check) -> Result<(), Why> {
    if let Some(why) = why_not(session, by.accounts, by.is_dir) {
        return Err(why);
    }
    let folder = session.folder.as_deref().unwrap_or_default();
    if !by
        .lookup
        .used_in(folder, &session.id, session.account.as_deref())
    {
        return Err(Why::NotThere);
    }
    let shell = shell_by_id(by.shell, by.shells);
    // A shell has a launch that forks a session exactly when it has one that resumes it; a plain resume launch comes
    // without a word when the shell has none.
    if shell.is_none_or(|s| with_fork(s, &session.id, false).is_none()) {
        let name = shell.map_or("an unknown shell", |s| s.name.as_str());
        return Err(Why::Shell(name.to_string()));
    }
    Ok(())
}

/// Where the sessions of this computer are, and what it takes to say which of them can be opened.
#[derive(Clone)]
pub struct Sources {
    pub claude_dir: Option<PathBuf>,
    pub profile: Option<PathBuf>,
    pub accounts: Vec<Listed>,
    pub is_dir: Arc<dyn Fn(&str) -> bool + Send + Sync>,
}

/// What a look at this computer's sessions gives, from its threads.
pub enum Found {
    /// A session, in no exact order and a few more than the limit at most: [`add_newest`] puts it at its place.
    Session(Box<PastSession>),
    /// It is over (never sent for one that was stopped).
    Done {
        /// The start of a very long session was not searched.
        cut: bool,
        /// There can be older sessions.
        capped: bool,
    },
}

/// BLOCKING (a worker): looks through this computer's sessions, the newest first. A set `stop` ends it soon.
pub fn look(want: &Look, sources: &Sources, stop: &AtomicBool, on: &(dyn Fn(Found) + Sync)) {
    let stores = stores_of(sources.claude_dir.as_deref(), sources.profile.as_deref());
    // Many sessions share a folder, and one on a drive that is gone answers slowly: its answer is kept for this search.
    let asked: Mutex<HashMap<String, bool>> = Mutex::new(HashMap::new());
    let is_dir = |folder: &str| {
        let answers = || asked.lock().unwrap_or_else(PoisonError::into_inner);
        // The lock is let go before the folder is looked at: the other threads go on meanwhile.
        let kept = answers().get(folder).copied();
        if let Some(there) = kept {
            return there;
        }
        let there = (sources.is_dir)(folder);
        answers().insert(folder.to_string(), there);
        there
    };
    let want = search::Want {
        query: want.query,
        folder: want.folder,
        limit: want.limit,
    };
    search::list(&stores, &want, stop, &|event| {
        on(match event {
            Event::Hit(m) => {
                let mut session = PastSession::new(*m, &stores);
                session.why = why_not(&session, &sources.accounts, &is_dir);
                Found::Session(Box::new(session))
            }
            Event::Done { cut, capped } => Found::Done { cut, capped },
        });
    });
}

/// A look under way on its own worker. Dropping it stops the look, and nothing is sent after that but what was on its
/// way.
pub struct Looking(Arc<AtomicBool>);

impl Drop for Looking {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Starts a look at this computer's sessions. `post` is called from its threads.
pub fn start(want: Want, sources: Sources, post: Arc<dyn Fn(Found) + Send + Sync>) -> Looking {
    let stop = Arc::new(AtomicBool::new(false));
    let looking = Looking(Arc::clone(&stop));
    let answer = Arc::clone(&post);
    let nothing = Found::Done {
        cut: false,
        capped: false,
    };
    let spawned = std::thread::Builder::new()
        .name("flare-past-sessions".into())
        .spawn(move || {
            let query = want.words.as_deref().map(Query::new);
            if let Some(None) = query {
                // Too little to search for.
                return answer(Found::Done {
                    cut: false,
                    capped: false,
                });
            }
            let query = query.flatten();
            let by = Look {
                query: query.as_ref(),
                folder: want.of(),
                limit: want.limit.min(RESULTS_MAX),
            };
            look(&by, &sources, &stop, &*answer);
        });
    if let Err(e) = spawned {
        log::warn!("past sessions: no worker: {:?}", e.kind());
        post(nothing);
    }
    looking
}

/// How the list of rows changed: first a row went, then the new one came in, then the last one fell off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Added {
    /// The place of a row for the same session that the new one takes over from.
    pub removed: Option<usize>,
    /// The new row's place (after `removed` went).
    pub at: usize,
    /// The last row went: there were more than the list holds.
    pub popped: bool,
}

/// Puts a session at its place among `rows` (newest first, `max` at most). `None` when nothing changed: it is older than
/// a full list, or it is there already.
pub fn add_newest(rows: &mut Vec<PastSession>, new: PastSession, max: usize) -> Option<Added> {
    // A session can be in two stores: the row that can be opened stays, then the one of the store every account
    // shares, then the newer one.
    let rank = |s: &PastSession| (s.why.is_none(), s.account.is_none(), s.modified);
    let removed = rows
        .iter()
        .position(|r| r.id == new.id && r.machine == new.machine);
    if removed.is_some_and(|i| rank(&rows[i]) >= rank(&new)) {
        return None;
    }
    if let Some(i) = removed {
        rows.remove(i);
    }
    // Newest first; two of the same time stand in the order of their ids.
    let at = rows.partition_point(|r| (new.modified, &r.id) < (r.modified, &new.id));
    if at >= max {
        return None;
    }
    rows.insert(at, new);
    let popped = rows.len() > max;
    rows.truncate(max);
    Some(Added {
        removed,
        at,
        popped,
    })
}
