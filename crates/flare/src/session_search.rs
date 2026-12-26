//! The history search, the part between the past sessions (`crate::past_sessions`) and the sheet: the newest sessions
//! before anything is typed, the search the typed text starts, and the rows of this computer and of the linked ones as
//! they arrive.
//!
//! What was said in a session is in these rows only, and only while the sheet is open: nothing here writes, logs a
//! word, a folder or a title of it, or hands it on, and the types that hold it have no `Debug`. The file system is read
//! on the search's own threads, never on the UI thread (rule 34).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use flare_convo::search::{Query, RESULTS_MAX};

use crate::past_sessions::{self, Added, Found, PastSession, Sources, Want, Why, add_newest};

/// The rows the sheet keeps: the newest ones.
pub const ROWS_MAX: usize = RESULTS_MAX;
/// The sessions of each computer that stand there before anything is typed.
pub const LATEST: usize = 50;
/// How long the keys must rest before a search reads anything.
const REST: Duration = Duration::from_millis(150);
/// The rest is slept in pieces this long, so a new keystroke ends the thread soon.
const SLICE: Duration = Duration::from_millis(15);

/// What the workers answer. Each answer names the search it belongs to.
pub enum SearchMsg {
    Hit {
        seq: u64,
        hit: Box<PastSession>,
    },
    Done {
        seq: u64,
        cut: bool,
        capped: bool,
    },
    /// The answer of [`check_open`] for a session: `why` when it cannot be opened.
    Checked {
        seq: u64,
        key: Key,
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
    /// `None`: the newest sessions, whatever is in them.
    query: Option<Query>,
}

/// Runs the search on a worker once the keys have rested. `post` is called from its threads.
pub fn start(ask: Ask, sources: Sources, post: Arc<dyn Fn(SearchMsg) + Send + Sync>) {
    let seq = ask.seq;
    let answer = Arc::clone(&post);
    let spawned = std::thread::Builder::new()
        .name("flare-session-search".into())
        .spawn(move || {
            if ask.query.is_none() || rested(&ask.stop) {
                look(&ask, &sources, &*answer);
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

fn look(ask: &Ask, sources: &Sources, post: &(dyn Fn(SearchMsg) + Send + Sync)) {
    let seq = ask.seq;
    let want = past_sessions::Look {
        query: ask.query.as_ref(),
        folder: None,
        limit: if ask.query.is_some() {
            RESULTS_MAX
        } else {
            LATEST
        },
    };
    past_sessions::look(&want, sources, &ask.stop, &|found| {
        post(match found {
            Found::Session(hit) => SearchMsg::Hit { seq, hit },
            Found::Done { cut, capped } => SearchMsg::Done { seq, cut, capped },
        });
    });
}

/// What the window does with the answer of [`check_open`].
pub enum Answer {
    Open(Box<PastSession>),
    /// It cannot be opened: this row now says why.
    Stays(usize),
}

/// A number no other search of this run has, so an answer for a sheet that was closed never fits the next one.
fn next_seq() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

/// A session's name among those of every computer: the computer it is on and its id.
pub type Key = (Option<String>, String);

pub fn key_of(s: &PastSession) -> Key {
    (s.machine.clone(), s.id.clone())
}

/// How far a linked computer is with its answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Far {
    Waiting,
    Here,
    /// It did not answer; a late answer still counts.
    Silent,
    /// The Flare there does not know the question.
    Older,
}

/// The line at the foot of the sheet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Foot {
    pub text: String,
    /// Something is still to come: a ring stands before it.
    pub waiting: bool,
    /// "Try again" stands after it.
    pub again: bool,
}

/// "Mac Mini", "Mac Mini and Office PC", "A, B and C".
fn named(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_string(),
        [all @ .., last] => format!("{} and {last}", all.join(", ")),
    }
}

/// What the foot says of the linked computers: those that did not answer first, then those still asked. `None` when
/// there is nothing to say.
pub fn far_foot(far: &[(&str, Far)]) -> Option<Foot> {
    let of = |state: Far| -> Vec<&str> {
        far.iter()
            .filter(|(_, s)| *s == state)
            .map(|(n, _)| *n)
            .collect()
    };
    let its = |names: &[&str]| if names.len() > 1 { "Their" } else { "Its" };
    let (silent, waiting, older) = (of(Far::Silent), of(Far::Waiting), of(Far::Older));
    if !silent.is_empty() {
        return Some(Foot {
            text: format!(
                "{} did not answer. {} sessions are not in this list.",
                named(&silent),
                its(&silent)
            ),
            waiting: false,
            again: true,
        });
    }
    if !waiting.is_empty() {
        return Some(Foot {
            text: format!("Getting sessions from {}", named(&waiting)),
            waiting: true,
            again: false,
        });
    }
    if !older.is_empty() {
        let has = if older.len() > 1 {
            "have older Flares"
        } else {
            "has an older Flare"
        };
        return Some(Foot {
            text: format!(
                "{} {has}. {} sessions are not in this list.",
                named(&older),
                its(&older)
            ),
            ..Foot::default()
        });
    }
    None
}

/// The sheet's state while it is open. Closing or dropping it stops its search.
pub struct Sheet {
    query: String,
    seq: u64,
    stop: Arc<AtomicBool>,
    /// Newest first.
    rows: Vec<PastSession>,
    /// The session the person moved to; the top row until then.
    picked: Option<Key>,
    /// Enough is typed to search for; else the newest sessions stand there.
    asked: bool,
    searching: bool,
    cut: bool,
    capped: bool,
    /// The session a worker looks at before it opens.
    opening: Option<Box<PastSession>>,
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

    pub fn rows(&self) -> &[PastSession] {
        &self.rows
    }

    /// The sheet opened: the newest sessions are looked for.
    pub fn latest(&mut self) -> Ask {
        self.begin("", None)
    }

    /// The typed text changed: the running search stops and its rows go. The search to start; `None` when too little is
    /// typed and the newest sessions stand there already.
    pub fn edit(&mut self, text: &str) -> Option<Ask> {
        let query = Query::new(text);
        if query.is_none() && !self.asked {
            self.query = text.to_string();
            return None;
        }
        Some(self.begin(text, query))
    }

    fn begin(&mut self, text: &str, query: Option<Query>) -> Ask {
        self.close();
        self.query = text.to_string();
        self.asked = query.is_some();
        self.searching = true;
        self.cut = false;
        self.capped = false;
        Ask {
            seq: self.seq,
            stop: Arc::clone(&self.stop),
            query,
        }
    }

    /// What the linked computers are asked for the same rows.
    pub fn want(&self) -> Want {
        Want::with_words(&self.query, ROWS_MAX).unwrap_or_else(|| Want::latest(LATEST))
    }

    /// This computer is still searched.
    pub fn searching(&self) -> bool {
        self.searching
    }

    /// The rows have the words that were found; the newest sessions have only their folder and their time.
    pub fn with_words(&self) -> bool {
        self.asked
    }

    /// The word over the rows.
    pub fn heading(&self) -> &'static str {
        if self.asked { "" } else { "Latest" }
    }

    /// Stops the search, forgets everything and makes every answer still under way a late one.
    pub fn close(&mut self) {
        // The old state's drop sets its stop flag.
        *self = Sheet::default();
    }

    /// Puts a session at its place. `None` when nothing changed: a late answer, one older than a full list, or a
    /// session that is there already.
    pub fn add(&mut self, seq: u64, hit: PastSession) -> Option<Added> {
        if seq != self.seq {
            return None;
        }
        let max = if self.asked { ROWS_MAX } else { LATEST };
        let added = add_newest(&mut self.rows, hit, max)?;
        // The picked row fell off: the last one is the nearest.
        if self.picked.is_some() && self.at_picked().is_none() {
            self.picked = self.rows.last().map(key_of);
        }
        Some(added)
    }

    /// The search is over. False for a late answer.
    pub fn done(&mut self, seq: u64, cut: bool, capped: bool) -> bool {
        if seq != self.seq {
            return false;
        }
        self.searching = false;
        self.cut |= cut;
        self.capped |= capped;
        true
    }

    /// A linked computer answered: whether it left the start of long sessions out, and whether it has older ones. That
    /// says something only about words that were looked for.
    pub fn far_done(&mut self, cut: bool, capped: bool) {
        if self.with_words() {
            self.cut |= cut;
            self.capped |= capped;
        }
    }

    fn at_picked(&self) -> Option<usize> {
        self.place_of(self.picked.as_ref()?)
    }

    fn place_of(&self, key: &Key) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| r.id == key.1 && r.machine == key.0)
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
        self.picked = Some(key_of(&self.rows[to]));
    }

    /// The pick goes to row `at`. False when there is no such row.
    pub fn pick(&mut self, at: usize) -> bool {
        let Some(row) = self.rows.get(at) else {
            return false;
        };
        self.picked = Some(key_of(row));
        true
    }

    /// Every row once more through `f` (what the tabs hold changed). The places whose row is another one now.
    pub fn again(&mut self, mut f: impl FnMut(&mut PastSession) -> bool) -> Vec<usize> {
        let rows = self.rows.iter_mut().enumerate();
        rows.filter_map(|(i, r)| f(r).then_some(i)).collect()
    }

    pub fn picked(&self) -> Option<&PastSession> {
        self.rows.get(self.at()?)
    }

    /// The picked session, for a worker that asks [`check_open`]. `None` with no row, and while a worker still looks at
    /// this one: Enter twice never opens two tabs. Another session takes the place of the one looked at, whose answer
    /// is then a late one.
    pub fn begin_open(&mut self) -> Option<PastSession> {
        let hit = self.picked()?.clone();
        if self
            .opening
            .as_ref()
            .is_some_and(|h| key_of(h) == key_of(&hit))
        {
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
    pub fn checked(&mut self, seq: u64, key: &Key, why: Option<Why>) -> Option<Answer> {
        if seq != self.seq || self.opening.as_ref().is_none_or(|h| key_of(h) != *key) {
            return None;
        }
        let hit = self.opening.take()?;
        match why {
            None => Some(Answer::Open(hit)),
            Some(why) => self.refuse(key, why).map(Answer::Stays),
        }
    }

    /// The row of a session says why it cannot be opened. Its place.
    pub fn refuse(&mut self, key: &Key, why: Why) -> Option<usize> {
        let at = self.place_of(key)?;
        self.rows[at].why = Some(why);
        Some(at)
    }

    /// What stands in place of the rows when there are none. `waiting`: a linked computer is still asked.
    pub fn empty(&self, waiting: bool) -> &'static str {
        if self.searching || waiting || !self.rows.is_empty() {
            ""
        } else if self.asked {
            "No session has these words."
        } else {
            "No sessions yet."
        }
    }

    /// The line at the foot about what was searched; empty when there is nothing to say.
    pub fn note(&self) -> &'static str {
        if !self.asked {
            if self.query.trim().is_empty() {
                ""
            } else {
                "Type two characters or more."
            }
        } else if self.searching {
            "Searching..."
        } else if self.rows.len() >= ROWS_MAX && self.capped {
            "Only the newest 100 are shown."
        } else if self.capped {
            "Older sessions were not searched."
        } else if self.cut {
            "Only the newest part of very long sessions was searched."
        } else {
            ""
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    use flare_convo::search::{self, Part, Store};
    use flare_shells::list::ShellDef;
    use flare_tabs::restore::SessionLookup;

    use crate::accounts::account_dir;
    use crate::past_sessions::{Check, Listed, ago_words, check_open, stores_of, why_not};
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
    fn hit(n: usize, s: u64) -> PastSession {
        let part = |text: &str| {
            vec![Part {
                text: text.into(),
                hit: false,
            }]
        };
        PastSession {
            id: id(n),
            title: part("a secret title"),
            line: part("a secret line"),
            folder: Some(CWD.into()),
            folder_shown: CWD.into(),
            branch: None,
            modified: at_second(s),
            ..PastSession::named(&id(n), CWD, None)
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
        let sources = Sources {
            claude_dir: Some(claude.to_path_buf()),
            profile: Some(profile.to_path_buf()),
            accounts: listed(true),
            is_dir,
        };
        start(
            ask,
            sources,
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
        assert_eq!(sheet.empty(true), "", "another computer is still asked");
        assert_eq!(sheet.empty(false), "No session has these words.");
        assert_eq!(sheet.note(), "");
    }

    #[test]
    fn before_anything_is_typed_the_newest_sessions_are_listed() {
        let tmp = tempfile::tempdir().expect("tmp");
        for n in 0..LATEST + 3 {
            transcript(&tmp.path().join("projects"), n, CWD, "some words");
        }
        let mut sheet = Sheet::default();
        let ask = sheet.latest();
        assert!(sheet.want() == Want::latest(LATEST));
        take_all(&mut sheet, &begin(ask, tmp.path(), &tmp.path().join("p")));
        assert_eq!(sheet.rows().len(), LATEST);
        assert_eq!((sheet.heading(), sheet.note()), ("Latest", ""));
        // One letter is too little: they stay.
        assert!(sheet.edit("s").is_none());
        assert_eq!(sheet.rows().len(), LATEST);
        // Words, then none again: the newest ones are looked for once more.
        assert!(sheet.edit("so").is_some());
        assert_eq!(sheet.heading(), "");
        assert!(sheet.want() == Want::with_words("so", ROWS_MAX).expect("enough"));
        let ask = sheet.edit("").expect("the newest again");
        assert!(ask.query.is_none() && sheet.rows().is_empty());
        assert!(sheet.done(ask.seq, false, false));
        assert_eq!(sheet.empty(false), "No sessions yet.");
    }

    #[test]
    fn what_a_linked_computer_left_out_is_said_for_words_only() {
        let mut sheet = Sheet::default();
        let seq = sheet.latest().seq;
        sheet.far_done(true, true);
        assert!(sheet.done(seq, false, false));
        assert_eq!(sheet.note(), "");
        let seq = sheet.edit("words").expect("enough").seq;
        // It can answer before this computer is through.
        sheet.far_done(false, true);
        assert!(sheet.done(seq, true, false));
        assert_eq!(sheet.note(), "Older sessions were not searched.");
        let seq = sheet.edit("other words").expect("enough").seq;
        assert!(sheet.done(seq, false, false));
        assert_eq!(sheet.note(), "", "a new search starts without it");
    }

    #[test]
    fn the_foot_names_the_computers_that_are_missing() {
        let foot = |far: &[(&str, Far)]| far_foot(far);
        assert_eq!(foot(&[]), None);
        assert_eq!(foot(&[("Mac mini", Far::Here)]), None);
        let two = foot(&[("Mac mini", Far::Waiting), ("Office PC", Far::Waiting)]).expect("a line");
        assert_eq!(two.text, "Getting sessions from Mac mini and Office PC");
        assert!(two.waiting && !two.again);
        let one = foot(&[("Mac mini", Far::Waiting), ("Office PC", Far::Silent)]).expect("a line");
        assert_eq!(
            one.text,
            "Office PC did not answer. Its sessions are not in this list."
        );
        assert!(one.again && !one.waiting);
        let old = foot(&[
            ("Mac mini", Far::Older),
            ("B", Far::Older),
            ("C", Far::Older),
        ]);
        let old = old.expect("a line");
        assert_eq!(
            old.text,
            "Mac mini, B and C have older Flares. Their sessions are not in this list."
        );
        assert!(!old.again && !old.waiting);
    }

    #[test]
    fn the_same_id_on_two_computers_is_two_sessions() {
        let mut sheet = Sheet::default();
        let seq = sheet.latest().seq;
        let mut there = hit(1, 2);
        there.machine = Some("mac".into());
        assert!(sheet.add(seq, hit(1, 1)).is_some());
        assert!(sheet.add(seq, there).is_some());
        assert_eq!(sheet.rows().len(), 2);
        sheet.step(true);
        assert_eq!(sheet.at(), Some(1));
        assert_eq!(sheet.picked().and_then(|s| s.machine.clone()), None);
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
        assert!(sheet.checked(ask.seq, &(None, id(1)), None).is_none());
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
    fn check(
        hit: &PastSession,
        accounts: &[Listed],
        is_dir: &dyn Fn(&str) -> bool,
    ) -> Result<(), Why> {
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
            sheet.checked(seq, &(None, id(1)), None).is_none(),
            "another session"
        );
        assert!(matches!(
            sheet.checked(seq, &(None, id(2)), Some(Why::FolderGone)),
            Some(Answer::Stays(0))
        ));
        assert_eq!(sheet.rows()[0].why, Some(Why::FolderGone));
        // It is asked again: the folder can be back.
        assert!(sheet.begin_open().is_some());
        assert!(matches!(
            sheet.checked(seq, &(None, id(2)), None),
            Some(Answer::Open(h)) if h.id == id(2)
        ));
        // A new text drops the answer.
        assert!(sheet.begin_open().is_some());
        sheet.edit("needles");
        assert!(sheet.checked(seq, &(None, id(2)), None).is_none());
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
        assert!(
            sheet.checked(seq, &(None, id(2)), None).is_none(),
            "the first one"
        );
        assert!(matches!(
            sheet.checked(seq, &(None, id(1)), None),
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
                key: (None, id(1)),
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
