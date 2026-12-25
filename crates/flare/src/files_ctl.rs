//! FilesCtl: the Files view of the side panel (the files of the tab's folder).
//!
//! What a tab's view holds (the tree, the filter, the place it is scrolled to, the file opened from it) stays in memory
//! until the tab closes or its folder changes, so the way back from a file finds the tree as it was. The disk is read by
//! one worker thread, which lives only while a Files view is in front and open: it is started by [`FilesCtl::show`] and
//! ended by [`FilesCtl::release`], and nothing is watched without it. It refuses a network folder before it touches the
//! disk (rules 133, 1915), reads one folder at a time, looks at the open folders every [`LOOK_EVERY`], searches by name, and
//! has git say once in a while what it ignores. Its answers carry the number of the worker (`run`) or of the search
//! (`ask`): an old one is dropped.
//!
//! The rules of the tree and of the search are `flare_surfaces::files`, with no window and no thread.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use flare_shells::cwd::is_remote;
use flare_surfaces::files::{self, Found, Ignored, Level, Limits, Reason, Row, Tree, Turn};
use flare_surfaces::preview::shape_line;
use slint::{ModelRc, VecModel};

use crate::appctl::{Post, UiMsg};
use crate::git_watch::{RunOut, Runner, on_local_disk};
use crate::{AppWindow, FilesRow};

/// The window's `panel-kind` of the Files view.
pub const KIND_FILES: i32 = 7;

/// How often the open folders are looked at for a change.
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// How long a search waits for the next letter.
const TYPE_WAIT: Duration = Duration::from_millis(120);
/// The least time between two runs of git.
const GIT_GAP: Duration = Duration::from_secs(10);
/// The longest one run of git may take.
const GIT_TIME: Duration = Duration::from_secs(10);
/// What git is asked: what it ignores under the folder it runs in, a whole folder as one name. It takes no lock and
/// starts no helper of the repo's.
const GIT_ARGS: [&str; 9] = [
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "ls-files",
    "-z",
    "--others",
    "--ignored",
    "--exclude-standard",
    "--directory",
];

const NETWORK: &str = "Flare does not read network folders here.";
const LEADS_OUT: &str = "This link leads out of the folder.";
pub const CANNOT_SHOW: &str = "Flare cannot show this file.";

/// The number a worker's cancel counter holds once its handle is gone.
const ENDED: u64 = u64::MAX;

/// What a worker tells the controller.
pub enum FilesMsg {
    /// The tab's folder as the file system names it, or why it is not read.
    Root {
        run: u64,
        root: Result<PathBuf, String>,
    },
    Level {
        run: u64,
        rel: String,
        level: Result<Level, Reason>,
    },
    Found {
        run: u64,
        ask: u64,
        found: Found,
    },
    /// What git ignores under `root`; None: no git, no repo, or it failed.
    Ignored {
        tab: String,
        root: PathBuf,
        ignored: Option<Ignored>,
    },
    /// The file of a row, cleared to be shown, or the words that say why not. `ask` is the click it answers.
    Open {
        tab: String,
        ask: u64,
        target: Result<String, &'static str>,
    },
    /// A file picked in "Open a file..." that is shown as text only (a script).
    OpenSource {
        tab: String,
        abs: String,
    },
}

/// A `FilesMsg` that can sit in a `UiMsg` (which is `Debug`): it prints its kind only, never a path or a name.
pub struct FilesMsgBox(pub FilesMsg);

impl std::fmt::Debug for FilesMsgBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0 {
            FilesMsg::Root { .. } => "FilesMsg::Root",
            FilesMsg::Level { .. } => "FilesMsg::Level",
            FilesMsg::Found { .. } => "FilesMsg::Found",
            FilesMsg::Ignored { .. } => "FilesMsg::Ignored",
            FilesMsg::Open { .. } => "FilesMsg::Open",
            FilesMsg::OpenSource { .. } => "FilesMsg::OpenSource",
        })
    }
}

/// The view the window is to show now.
pub struct View {
    pub tab: String,
    /// The tab's folder, as its shell reports it.
    pub folder: String,
    /// The name of the machine a remote tab runs on.
    pub machine: Option<String>,
    /// A refusal the panel was told to say (`PanelCtl::refuse`).
    pub refused: Option<String>,
}

/// The waits of the worker; a test makes them short.
#[derive(Clone, Copy)]
pub(crate) struct Waits {
    pub look: Duration,
    pub typed: Duration,
    pub git: Duration,
}

struct Find {
    ask: u64,
    query: String,
    ignored: Ignored,
    hide: bool,
}

enum Cmd {
    /// The folders whose names show: a new one is read, the rest are looked at for a change.
    Show(Vec<String>),
    Find(Find),
}

/// The handle of the one worker. Dropping it ends the thread: the channel closes and a search stops at its next look.
struct Worker {
    tx: Sender<Cmd>,
    /// The search wanted now; [`ENDED`] when the worker is not wanted any more.
    newest: Arc<AtomicU64>,
    run: u64,
    tab: String,
    folder: String,
    /// The folders last handed over (`Cmd::Show`).
    shown: Option<Vec<String>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.newest.store(ENDED, Ordering::SeqCst);
    }
}

/// What one tab's view holds.
struct TabFiles {
    folder: String,
    /// The folder as the file system names it, once the worker said so.
    root: Option<PathBuf>,
    /// Why the folder is not read.
    refused: Option<String>,
    tree: Tree,
    /// The names of the root have been read.
    read: bool,
    query: String,
    found: Option<Found>,
    /// The search for `query` has not answered yet.
    searching: bool,
    /// The picked row of the found files, by its place.
    picked: Option<String>,
    /// The rows on show and a number that moves with them.
    rows: Vec<Row>,
    version: u64,
    /// Where the tree and the found files are scrolled to.
    scroll: [f32; 2],
    /// The file the panel shows, when it was opened from here.
    opened: Option<String>,
    /// An answer of git's was taken.
    #[cfg(test)]
    git_answered: bool,
    /// Words about the last click, for the header's second line.
    said: Option<&'static str>,
}

impl TabFiles {
    fn new(folder: &str) -> Self {
        Self {
            folder: folder.to_string(),
            root: None,
            refused: None,
            tree: Tree::default(),
            read: false,
            query: String::new(),
            found: None,
            searching: false,
            picked: None,
            rows: Vec::new(),
            version: 0,
            scroll: [0.0; 2],
            opened: None,
            #[cfg(test)]
            git_answered: false,
            said: None,
        }
    }

    /// The found files are on show, not the tree.
    fn filtering(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn selected(&self) -> Option<&str> {
        if self.filtering() {
            self.picked.as_deref()
        } else {
            self.tree.selected()
        }
    }

    fn rebuild(&mut self, hide: bool) {
        self.rows = if self.filtering() {
            self.found.as_ref().map_or_else(Vec::new, |f| {
                let more = f.more.map(|m| Row {
                    name: m.to_string(),
                    note: true,
                    ..Row::default()
                });
                f.rows.iter().cloned().chain(more).collect()
            })
        } else {
            self.tree.rows(hide)
        };
        self.version += 1;
    }

    /// The words in place of a list with no row.
    fn empty(&self) -> &'static str {
        if !self.rows.is_empty() {
            ""
        } else if self.filtering() {
            if self.searching {
                "Searching\u{2026}"
            } else {
                "No file has this name."
            }
        } else if !self.read {
            "Opening\u{2026}"
        } else if self.tree.rows(false).is_empty() {
            "This folder is empty."
        } else {
            "Git ignores everything in this folder."
        }
    }
}

/// What the window was last given, so a refresh that changes nothing rebuilds nothing.
#[derive(PartialEq)]
struct Pushed {
    tab: String,
    filtering: bool,
    version: u64,
    selected: i32,
    hide: bool,
    can_hide: bool,
    note: String,
    sub: String,
    empty: &'static str,
}

/// What a click or a key on the list asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Act {
    /// The list or its picked row changed.
    Changed,
    /// The file of this row is to be shown.
    Open(Row),
}

pub struct FilesCtl {
    post: Post,
    tabs: HashMap<String, TabFiles>,
    worker: Option<Worker>,
    runs: u64,
    asks: u64,
    /// The newest click on a file: an older one's answer is dropped.
    opening: u64,
    /// What git ignores is hidden, not dimmed: one switch for the window, off at start.
    hide: bool,
    pushed: Option<Pushed>,
    /// The window's list holds rows of ours.
    populated: bool,
    waits: Waits,
    git: GitShared,
    /// A test's own git.
    #[cfg(test)]
    runner: Option<Arc<dyn Runner>>,
}

impl FilesCtl {
    pub fn new(post: Post) -> Self {
        Self {
            post,
            tabs: HashMap::new(),
            worker: None,
            runs: 0,
            asks: 0,
            opening: 0,
            hide: false,
            pushed: None,
            populated: false,
            waits: Waits {
                look: LOOK_EVERY,
                typed: TYPE_WAIT,
                git: GIT_GAP,
            },
            git: GitShared::default(),
            #[cfg(test)]
            runner: None,
        }
    }

    /// A tab is gone.
    pub fn forget(&mut self, tab: &str) {
        self.tabs.remove(tab);
        if self.worker.as_ref().is_some_and(|w| w.tab == tab) {
            self.worker = None;
        }
    }

    // ---- the window ----

    /// The window shows this view: its worker runs, and what changed since the last time is handed over.
    pub fn show(&mut self, app: &AppWindow, v: &View, runner: Arc<dyn Runner>) {
        self.keep_scroll(app);
        if let Some(machine) = &v.machine {
            self.worker = None;
            self.tabs.remove(&v.tab);
            let words = format!(
                "Files works only for a folder on this computer. This tab runs on {}.",
                shape_line(machine)
            );
            self.push(app, v, Some(words));
            return;
        }
        if self.tabs.get(&v.tab).is_none_or(|t| t.folder != v.folder) {
            self.tabs.insert(v.tab.clone(), TabFiles::new(&v.folder));
            self.worker = None;
            self.pushed = None;
        }
        let runs_here = |w: &Worker| w.tab == v.tab && w.folder == v.folder;
        if !self.worker.as_ref().is_some_and(runs_here) {
            // The old one ends before the new one starts: never two.
            self.worker = None;
            #[cfg(test)]
            let runner = self.runner.clone().unwrap_or(runner);
            self.start(&v.tab, runner);
        }
        self.push(app, v, None);
    }

    /// No Files view shows: the worker ends and the window lets go of the rows.
    pub fn release(&mut self, app: &AppWindow) {
        self.keep_scroll(app);
        self.worker = None;
        self.pushed = None;
        if !std::mem::take(&mut self.populated) {
            return;
        }
        app.set_panel_files_rows(ModelRc::default());
        app.set_panel_files_selected(-1);
        app.set_panel_files_item_count(0);
        app.set_panel_files_query("".into());
        app.set_panel_files_empty("".into());
        app.set_panel_files_can_hide(false);
        if app.get_panel_kind() == KIND_FILES {
            app.set_panel_kind(0);
            app.set_panel_title("".into());
            app.set_panel_sub("".into());
            app.set_panel_note("".into());
        }
    }

    /// The list on show may have been scrolled since it was handed over: its place is kept with its tab.
    pub fn keep_scroll(&mut self, app: &AppWindow) {
        if let Some(p) = &self.pushed
            && let Some(t) = self.tabs.get_mut(&p.tab)
        {
            t.scroll[usize::from(p.filtering)] = app.get_panel_files_scroll_y();
        }
    }

    /// Hands the window what it does not have yet. `words` stand in place of the whole view (a remote tab).
    fn push(&mut self, app: &AppWindow, v: &View, words: Option<String>) {
        let blank;
        let t = match self.tabs.get(&v.tab) {
            Some(t) => t,
            None => {
                blank = TabFiles::new(&v.folder);
                &blank
            }
        };
        let can_hide = !t.tree.ignored().is_empty();
        let key = Pushed {
            tab: v.tab.clone(),
            filtering: t.filtering(),
            version: t.version,
            selected: files::row_of(&t.rows, t.selected()).map_or(-1, to_i32),
            hide: self.hide,
            can_hide,
            note: words.or_else(|| t.refused.clone()).unwrap_or_default(),
            sub: t
                .said
                .map(str::to_string)
                .or_else(|| v.refused.clone())
                .unwrap_or_default(),
            empty: t.empty(),
        };
        let ours = app.get_panel_kind() == KIND_FILES;
        if ours && self.pushed.as_ref() == Some(&key) {
            return;
        }
        let same_list = ours
            && self
                .pushed
                .as_ref()
                .is_some_and(|p| p.tab == key.tab && p.filtering == key.filtering);
        let same_rows = same_list
            && self
                .pushed
                .as_ref()
                .is_some_and(|p| p.version == key.version);
        app.set_panel_kind(KIND_FILES);
        app.set_panel_title("Files".into());
        app.set_panel_sub(key.sub.as_str().into());
        app.set_panel_note(key.note.as_str().into());
        app.set_panel_files_hide_on(key.hide);
        app.set_panel_files_can_hide(key.can_hide);
        app.set_panel_files_empty(key.empty.into());
        if app.get_panel_files_query() != t.query.as_str() {
            app.set_panel_files_query(t.query.as_str().into());
        }
        if !same_rows {
            let rows: Vec<FilesRow> = t.rows.iter().map(|r| view_row(r, key.filtering)).collect();
            app.set_panel_files_item_count(to_i32(rows.iter().filter(|r| r.live).count()));
            app.set_panel_files_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
        }
        app.set_panel_files_selected(key.selected);
        if !same_list {
            app.invoke_panel_files_scroll_to(t.scroll[usize::from(key.filtering)]);
        }
        self.populated = true;
        self.pushed = Some(key);
    }

    // ---- the worker ----

    fn start(&mut self, tab: &str, runner: Arc<dyn Runner>) {
        let Some(t) = self.tabs.get_mut(tab) else {
            return;
        };
        t.refused = None;
        self.runs += 1;
        let (tx, rx) = channel();
        let newest = Arc::new(AtomicU64::new(0));
        let job = Job {
            run: self.runs,
            tab: tab.to_string(),
            folder: t.folder.clone(),
            waits: self.waits,
            newest: Arc::clone(&newest),
            runner,
            post: Arc::clone(&self.post),
            git: Git {
                due: true,
                shared: self.git.clone(),
            },
            read: BTreeMap::new(),
        };
        let folder = t.folder.clone();
        let spawned = std::thread::Builder::new()
            .name("flare-files".into())
            .spawn(move || job.work(&rx));
        if let Err(e) = spawned {
            log::warn!("could not start the files worker: {e}");
            t.refused = Some("The folder could not be read.".to_string());
        }
        self.worker = Some(Worker {
            tx,
            newest,
            run: self.runs,
            tab: tab.to_string(),
            folder,
            shown: None,
        });
        // The switch may have been turned while the tab was behind.
        t.rebuild(self.hide);
        self.tell_levels(tab);
        self.search(tab);
    }

    /// Tells the worker which folders show now, when they are not the ones it knows.
    fn tell_levels(&mut self, tab: &str) {
        let (Some(t), Some(w)) = (self.tabs.get(tab), self.worker.as_mut()) else {
            return;
        };
        if w.tab != tab {
            return;
        }
        let now: Vec<String> = t
            .tree
            .open_levels()
            .into_iter()
            .map(|(rel, _)| rel)
            .collect();
        if w.shown.as_ref() != Some(&now) {
            let _ = w.tx.send(Cmd::Show(now.clone()));
            w.shown = Some(now);
        }
    }

    /// Asks for the files of the filter's text, or only stops the search under way when there is none.
    fn search(&mut self, tab: &str) {
        let (Some(t), Some(w)) = (self.tabs.get_mut(tab), self.worker.as_ref()) else {
            return;
        };
        if w.tab != tab {
            return;
        }
        self.asks += 1;
        w.newest.store(self.asks, Ordering::SeqCst);
        t.searching = t.filtering();
        if t.searching {
            let _ = w.tx.send(Cmd::Find(Find {
                ask: self.asks,
                query: t.query.clone(),
                ignored: t.tree.ignored().clone(),
                hide: self.hide,
            }));
        }
    }

    /// A worker's answer about a list. True when it changed what shows.
    pub fn take(&mut self, m: FilesMsg) -> bool {
        let tab = match &m {
            FilesMsg::Root { run, .. }
            | FilesMsg::Level { run, .. }
            | FilesMsg::Found { run, .. } => match self.worker.as_ref().filter(|w| w.run == *run) {
                Some(w) => w.tab.clone(),
                None => return false,
            },
            FilesMsg::Ignored { tab, .. } => tab.clone(),
            FilesMsg::Open { .. } | FilesMsg::OpenSource { .. } => return false,
        };
        let hide = self.hide;
        let Some(t) = self.tabs.get_mut(&tab) else {
            return false;
        };
        match m {
            FilesMsg::Root { root, .. } => match root {
                Ok(root) => {
                    t.root = Some(root);
                    t.refused = None;
                }
                Err(why) => t.refused = Some(why),
            },
            FilesMsg::Level { rel, level, .. } => {
                t.read |= rel.is_empty();
                t.tree.set_level(&rel, level);
                if !t.filtering() {
                    t.rebuild(hide);
                }
                self.tell_levels(&tab);
            }
            FilesMsg::Found { ask, found, .. } => {
                if ask != self.asks {
                    return false;
                }
                t.searching = false;
                t.found = Some(found);
                t.rebuild(hide);
            }
            FilesMsg::Ignored { root, ignored, .. } => {
                if t.root.as_ref() != Some(&root) {
                    return false;
                }
                #[cfg(test)]
                {
                    t.git_answered = true;
                }
                let ignored = ignored.unwrap_or_default();
                if *t.tree.ignored() == ignored {
                    return false;
                }
                t.tree.set_ignored(ignored);
                if t.filtering() {
                    self.search(&tab);
                } else {
                    t.rebuild(hide);
                }
            }
            FilesMsg::Open { .. } | FilesMsg::OpenSource { .. } => {}
        }
        true
    }

    // ---- what the person does ----

    /// The filter's text changed.
    pub fn edited(&mut self, app: &AppWindow, tab: &str, query: &str) -> bool {
        self.keep_scroll(app);
        let hide = self.hide;
        let Some(t) = self.tabs.get_mut(tab) else {
            return false;
        };
        let was = t.filtering();
        t.query = query.to_string();
        t.said = None;
        t.picked = None;
        if !t.filtering() || !was {
            t.found = None;
        }
        t.scroll[1] = 0.0;
        t.rebuild(hide);
        // Another list, or the same one from its top.
        self.pushed = None;
        self.search(tab);
        true
    }

    /// The switch for what git ignores was turned.
    pub fn hide_toggled(&mut self, tab: &str) {
        self.hide = !self.hide;
        if let Some(t) = self.tabs.get_mut(tab) {
            t.rebuild(self.hide);
        }
        self.search(tab);
    }

    /// The row the window calls `i`.
    pub fn row(&self, tab: &str, i: i32) -> Option<&Row> {
        self.tabs.get(tab)?.rows.get(usize::try_from(i).ok()?)
    }

    /// The tab's folder as the file system names it.
    pub fn root(&self, tab: &str) -> Option<&Path> {
        self.tabs.get(tab)?.root.as_deref()
    }

    /// Row `i` is the picked one.
    pub fn select(&mut self, tab: &str, i: i32) {
        let Some(rel) = self.row(tab, i).filter(|r| !r.note).map(|r| r.rel.clone()) else {
            return;
        };
        if let Some(t) = self.tabs.get_mut(tab) {
            if t.filtering() {
                t.picked = Some(rel);
            } else {
                t.tree.select(&rel);
            }
        }
    }

    /// A click on row `i`, or Enter on it: a folder opens or closes, a file is to be shown.
    pub fn activate(&mut self, tab: &str, i: i32) -> Option<Act> {
        let row = self.row(tab, i).filter(|r| !r.note)?.clone();
        self.select(tab, i);
        let t = self.tabs.get_mut(tab)?;
        t.said = None;
        if !row.dir || row.odd {
            return Some(Act::Open(row));
        }
        if !t.tree.open(&row.rel) {
            t.tree.close(&row.rel);
        }
        t.rebuild(self.hide);
        self.tell_levels(tab);
        Some(Act::Changed)
    }

    /// A key of the list, by the name the window gives it. `page` is how many whole rows fit.
    pub fn key(&mut self, tab: &str, key: &str, page: usize) -> Option<Act> {
        let t = self.tabs.get_mut(tab)?;
        if key == "enter" {
            let i = files::row_of(&t.rows, t.selected())?;
            return self.activate(tab, to_i32(i));
        }
        if t.filtering() {
            let by = isize::try_from(page.saturating_sub(1).max(1)).unwrap_or(isize::MAX);
            let (from, by) = match key {
                "up" => (t.picked.as_deref(), -1),
                "down" => (t.picked.as_deref(), 1),
                "pageup" => (t.picked.as_deref(), -by),
                "pagedown" => (t.picked.as_deref(), by),
                "home" => (None, 1),
                "end" => (None, -1),
                _ => return None,
            };
            t.picked = Some(files::step_from(&t.rows, from, by)?);
            return Some(Act::Changed);
        }
        let turn = match key {
            "right" => t.tree.right(&t.rows),
            "left" => t.tree.left(&t.rows),
            _ => {
                let moved = match key {
                    "up" => t.tree.step(&t.rows, -1),
                    "down" => t.tree.step(&t.rows, 1),
                    "pageup" => t.tree.page(&t.rows, page, false),
                    "pagedown" => t.tree.page(&t.rows, page, true),
                    "home" => t.tree.home(&t.rows),
                    "end" => t.tree.end(&t.rows),
                    _ => return None,
                };
                if moved { Turn::Moved } else { Turn::Nothing }
            }
        };
        match turn {
            Turn::Nothing => return None,
            Turn::Moved => {}
            Turn::Opened(_) | Turn::Closed => {
                t.rebuild(self.hide);
                self.tell_levels(tab);
            }
        }
        Some(Act::Changed)
    }

    /// The row the picked place has now, for the list to scroll to.
    pub fn selected_row(&self, tab: &str) -> Option<i32> {
        let t = self.tabs.get(tab)?;
        files::row_of(&t.rows, t.selected()).map(to_i32)
    }

    /// Words about the last click, for the header's second line.
    pub fn say(&mut self, tab: &str, words: &'static str) {
        if let Some(t) = self.tabs.get_mut(tab) {
            t.said = Some(words);
        }
    }

    // ---- the file opened from a row ----

    /// A file is about to be cleared on a worker: the number its answer must carry.
    pub fn next_open(&mut self) -> u64 {
        self.opening += 1;
        self.opening
    }

    /// The answer `ask` is the newest click's.
    pub fn is_newest_open(&self, ask: u64) -> bool {
        self.opening == ask
    }

    /// The panel shows this file now, opened from the tab's list.
    pub fn set_opened(&mut self, tab: &str, target: &str) {
        if let Some(t) = self.tabs.get_mut(tab) {
            t.opened = Some(target.to_string());
        }
    }

    /// The tab's panel shows `target` (None: the list itself). True when it was opened from the list, so there is a way
    /// back; anything else on show ends that.
    pub fn came_from_here(&mut self, tab: &str, target: Option<&str>) -> bool {
        let Some(t) = self.tabs.get_mut(tab) else {
            return false;
        };
        if target.is_none() || t.opened.as_deref() != target {
            t.opened = None;
        }
        t.opened.is_some()
    }

    // ---- the tests ----

    #[cfg(test)]
    pub(crate) fn set_waits(&mut self, waits: Waits) {
        self.waits = waits;
    }

    #[cfg(test)]
    pub(crate) fn set_runner(&mut self, runner: Arc<dyn Runner>) {
        self.runner = Some(runner);
    }

    /// An answer of git's about the tab's folder was taken, a failed run's too.
    #[cfg(test)]
    pub(crate) fn git_answered(&self, tab: &str) -> bool {
        self.tabs.get(tab).is_some_and(|t| t.git_answered)
    }

    /// The worker's counter, held by its handle and its thread only: gone when both are.
    #[cfg(test)]
    pub(crate) fn worker_mark(&self) -> Option<std::sync::Weak<AtomicU64>> {
        self.worker.as_ref().map(|w| Arc::downgrade(&w.newest))
    }

    /// How many workers were started so far, and the newest search.
    #[cfg(test)]
    pub(crate) fn counts(&self) -> (u64, u64) {
        (self.runs, self.asks)
    }
}

fn to_i32(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

/// A row as the window draws it: hidden characters in a name are marks there, never obeyed.
fn view_row(r: &Row, found: bool) -> FilesRow {
    let name = shape_line(&r.name);
    let dir = if found && !r.note {
        shape_line(
            &files::split(&r.rel)
                .0
                .replace('/', std::path::MAIN_SEPARATOR_STR),
        )
    } else {
        String::new()
    };
    let mut label = String::new();
    if !r.note {
        label.push_str(&name);
        if r.dir {
            label.push_str(", folder");
        }
        if r.link {
            label.push_str(", link");
        }
        if !dir.is_empty() {
            label.push_str(", in ");
            label.push_str(&dir);
        }
        if r.ignored {
            label.push_str(", ignored by git");
        }
    }
    FilesRow {
        name: name.into(),
        dir: dir.into(),
        depth: to_i32(r.depth),
        folder: r.dir,
        open: r.open,
        dim: r.ignored || r.link || r.odd,
        note: r.note,
        label: label.into(),
        live: !r.note,
    }
}

// ---- the worker's side ------------------------------------------------------------------------------------------------

struct Git {
    /// Something changed since the last run (or there was none).
    due: bool,
    shared: GitShared,
}

/// What all workers know of git's runs, so a new worker (the way back from a file, another tab) starts no second run
/// beside one under way, and none too soon after it.
#[derive(Clone, Default)]
struct GitShared {
    running: Arc<AtomicBool>,
    /// The newest run.
    last: Arc<Mutex<Option<GitRun>>>,
}

struct GitRun {
    tab: String,
    root: PathBuf,
    began: Instant,
}

/// A run of git is under way until this is dropped.
struct Running(Arc<AtomicBool>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

struct Job {
    run: u64,
    tab: String,
    folder: String,
    waits: Waits,
    newest: Arc<AtomicU64>,
    runner: Arc<dyn Runner>,
    post: Post,
    git: Git,
    /// The folders that show, each with its time when it was read, or why it could not be.
    read: BTreeMap<String, Result<Option<SystemTime>, Reason>>,
}

impl Job {
    fn say(&self, m: FilesMsg) {
        (self.post)(UiMsg::Files(FilesMsgBox(m)));
    }

    fn ended(&self) -> bool {
        self.newest.load(Ordering::SeqCst) == ENDED
    }

    fn work(mut self, rx: &Receiver<Cmd>) {
        let (mut shown, mut asked) = (None, None);
        let Some(root) = self.wait_root(rx, &mut shown, &mut asked) else {
            return;
        };
        self.say(FilesMsg::Root {
            run: self.run,
            root: Ok(root.clone()),
        });
        // macOS asks the person before a program reads some folders of their home: only a click may bring that up, so
        // neither a search nor git goes into them.
        let home = guarded_home(&root);
        if let Some(rels) = shown {
            self.show(&root, rels);
        }
        let mut find: Option<(Find, Instant)> = asked.map(|f| (f, Instant::now()));
        let mut look_at = Instant::now() + self.waits.look;
        loop {
            if home.is_none() {
                self.run_git(&root);
            }
            let next = find.as_ref().map_or(look_at, |(_, at)| look_at.min(*at));
            let wait = next.saturating_duration_since(Instant::now());
            // sync-ok: the files worker waits for work or its next look
            match rx.recv_timeout(wait) {
                Ok(Cmd::Show(rels)) => self.show(&root, rels),
                // A newer text takes the place of one that still waits.
                Ok(Cmd::Find(f)) => find = Some((f, Instant::now() + self.waits.typed)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if self.ended() {
                return;
            }
            if let Some((f, _)) = find.take_if(|(_, at)| *at <= Instant::now()) {
                self.search(&root, &f, home.as_deref());
            }
            if look_at <= Instant::now() {
                self.look(&root);
                look_at = Instant::now() + self.waits.look;
            }
        }
    }

    /// The folder as the file system names it. One that is not there is looked for again at each look, and what is
    /// asked for meanwhile is kept in `shown` and `asked`. None: the worker is not wanted any more, or the folder is on
    /// the network, where it is asked for once.
    fn wait_root(
        &self,
        rx: &Receiver<Cmd>,
        shown: &mut Option<Vec<String>>,
        asked: &mut Option<Find>,
    ) -> Option<PathBuf> {
        let mut said = None;
        loop {
            let why = match root_of(&self.folder) {
                Ok(root) => return Some(root),
                Err(why) => why,
            };
            let network = why == NETWORK;
            if said.as_ref() != Some(&why) {
                self.say(FilesMsg::Root {
                    run: self.run,
                    root: Err(why.clone()),
                });
                said = Some(why);
            }
            if network {
                return None;
            }
            let look_at = Instant::now() + self.waits.look;
            loop {
                // sync-ok: the files worker waits for its next look
                match rx.recv_timeout(look_at.saturating_duration_since(Instant::now())) {
                    Ok(Cmd::Show(rels)) => *shown = Some(rels),
                    Ok(Cmd::Find(f)) => *asked = Some(f),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return None,
                }
            }
            if self.ended() {
                return None;
            }
        }
    }

    fn show(&mut self, root: &Path, rels: Vec<String>) {
        self.read.retain(|rel, _| rels.contains(rel));
        for rel in rels {
            if self.ended() {
                return;
            }
            if !self.read.contains_key(&rel) {
                self.read_level(root, rel);
            }
        }
    }

    /// Reads one folder. True when there is something new to tell, which is told.
    fn read_level(&mut self, root: &Path, rel: String) -> bool {
        let level = files::list_level(root, &rel);
        let now = match &level {
            Ok(l) => Ok(l.modified),
            Err(why) => Err(why.clone()),
        };
        // A folder that cannot be read is tried again at each look, and told once.
        let same = now.is_err() && self.read.get(&rel) == Some(&now);
        self.read.insert(rel.clone(), now);
        if !same {
            self.say(FilesMsg::Level {
                run: self.run,
                rel,
                level,
            });
        }
        !same
    }

    fn look(&mut self, root: &Path) {
        let changed: Vec<String> = self
            .read
            .iter()
            .filter(|(rel, was)| match was {
                Ok(time) => files::modified_at(root, rel) != *time,
                Err(_) => true,
            })
            .map(|(rel, _)| rel.clone())
            .collect();
        for rel in changed {
            if self.ended() {
                return;
            }
            self.git.due |= self.read_level(root, rel);
        }
    }

    fn search(&self, root: &Path, f: &Find, home: Option<&Path>) {
        let stale = || self.newest.load(Ordering::SeqCst) != f.ask;
        if stale() {
            return;
        }
        let skip = |dir: &Path| home.is_some_and(|h| is_guarded(h, dir));
        if let Some(found) = files::walk(
            root,
            &f.query,
            &f.ignored,
            f.hide,
            &skip,
            Limits::default(),
            &stale,
        ) {
            self.say(FilesMsg::Found {
                run: self.run,
                ask: f.ask,
                found,
            });
        }
    }

    /// Runs git on a short thread of its own when it is due, so the tree never waits for it. One run at a time in the
    /// whole app: `due` stays until it is this worker's turn.
    fn run_git(&mut self, root: &Path) {
        if !self.git.due {
            return;
        }
        let shared = self.git.shared.clone();
        let mut last = shared.last.lock().unwrap_or_else(PoisonError::into_inner);
        let too_soon = last.as_ref().is_some_and(|l| {
            l.tab == self.tab && l.root.as_path() == root && l.began.elapsed() < self.waits.git
        });
        if too_soon || shared.running.swap(true, Ordering::SeqCst) {
            return;
        }
        let running = Running(Arc::clone(&shared.running));
        *last = Some(GitRun {
            tab: self.tab.clone(),
            root: root.to_path_buf(),
            began: Instant::now(),
        });
        self.git.due = false;
        let (runner, post) = (Arc::clone(&self.runner), Arc::clone(&self.post));
        let (tab, root) = (self.tab.clone(), root.to_path_buf());
        let spawned = std::thread::Builder::new()
            .name("flare-files-git".into())
            .spawn(move || {
                // Over only once the answer is posted, so no older answer comes after a newer one.
                let _running = running;
                let args = GIT_ARGS.map(str::to_string);
                let dir = PathBuf::from(plain(&root));
                let ignored = match runner.run("git", &args, Some(&dir), GIT_TIME) {
                    RunOut::Ok(out) => Some(files::parse_ignored(&out)),
                    // Too slow this time says nothing about the folder: the list that is there stays.
                    RunOut::TimedOut => return,
                    RunOut::Failed(_) | RunOut::Missing => None,
                };
                post(UiMsg::Files(FilesMsgBox(FilesMsg::Ignored {
                    tab,
                    root,
                    ignored,
                })));
            });
        if let Err(e) = spawned {
            log::warn!("could not start git for the files: {e}");
        }
    }
}

/// The folder as the file system names it, or the words that say why it is not read. A folder that may leave this
/// computer is refused by its name, before the disk is touched, then by the links on its way, before one is followed
/// (Windows would sign in to the server a link names), and again by its real name (a mapped drive).
fn root_of(folder: &str) -> Result<PathBuf, String> {
    if is_remote(folder) || link_leaves_computer(folder) {
        return Err(NETWORK.to_string());
    }
    // sync-ok: the files worker
    let root = std::fs::canonicalize(folder).map_err(|_| Reason::Gone.to_string())?;
    if is_remote(&root.to_string_lossy()) || !on_local_disk(&root) {
        return Err(NETWORK.to_string());
    }
    Ok(root)
}

/// A path as people write it: without the prefix Windows gives a real name.
pub fn plain(path: &Path) -> String {
    let s = path.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

/// The folders of a home that macOS guards with a question to the person.
const GUARDED: [&str; 7] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Library",
    "Pictures",
    "Movies",
    "Music",
];

/// The person's home when it is `root` or lies under it, on a Mac; None elsewhere.
fn guarded_home(root: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let home = std::env::var_os("HOME")?;
    // sync-ok: the files worker
    let home = std::fs::canonicalize(home).ok()?;
    home.starts_with(root).then_some(home)
}

/// `dir` is one of the guarded folders of `home`.
fn is_guarded(home: &Path, dir: &Path) -> bool {
    dir.parent() == Some(home)
        && dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| GUARDED.iter().any(|g| g.eq_ignore_ascii_case(n)))
}

/// The most links followed on the way to one file.
const LINKS_MAX: usize = 32;

/// Some link on the way from `path` names a server: following it would call that server. Only the links' own words are
/// read here, one part of the path at a time, so no link is read through a folder that has not been looked at.
pub fn link_leaves_computer(path: &str) -> bool {
    let parts = |p: &Path| -> Vec<OsString> {
        p.components()
            .filter(|c| *c != Component::CurDir)
            .map(|c| c.as_os_str().to_os_string())
            .collect()
    };
    // `at` holds no link and no `..`; `todo` is what still comes after it.
    let mut at = PathBuf::new();
    let mut todo = VecDeque::from(parts(Path::new(path)));
    let mut links = 0;
    while let Some(part) = todo.pop_front() {
        if part == ".." {
            at.pop();
            continue;
        }
        // A root or a drive starts `at` again there.
        at.push(&part);
        if at.file_name().is_none() {
            continue;
        }
        if is_remote(&at.to_string_lossy()) {
            return true;
        }
        // sync-ok: runs on a worker thread only
        let Ok(to) = std::fs::read_link(&at) else {
            continue;
        };
        let words = to.to_string_lossy();
        if is_mounted_disk(&words) {
            continue;
        }
        links += 1;
        // A relative link may hold `..`, which is no server.
        if links > LINKS_MAX || (to.has_root() && is_remote(&words)) {
            return true;
        }
        at.pop();
        for part in parts(&to).into_iter().rev() {
            todo.push_front(part);
        }
    }
    false
}

/// A link's words are those of a disk of this computer that Windows shows as a folder (`\\?\Volume{..}\`).
fn is_mounted_disk(to: &str) -> bool {
    to.strip_prefix(r"\\?\Volume{")
        .and_then(|rest| rest.split_once('}'))
        .is_some_and(|(id, rest)| {
            id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') && matches!(rest, "" | "\\")
        })
}

/// The file of the row `rel`, cleared to be shown: inside the folder as the file system names it, and one the viewer
/// shows, by the name it has here and by its real one (rules 13 and 14). Nothing is opened or run.
pub fn clear_to_show(root: &Path, rel: &str, home: &str) -> Result<String, &'static str> {
    let path = files::place(root, rel);
    let shown = plain(&path);
    if link_leaves_computer(&shown) {
        return Err(LEADS_OUT);
    }
    // sync-ok: runs on a worker thread only
    let (Ok(top), Ok(real)) = (std::fs::canonicalize(root), std::fs::canonicalize(&path)) else {
        return Err("The file is gone.");
    };
    if !real.starts_with(&top) {
        return Err(LEADS_OUT);
    }
    if real.is_dir() {
        return Err("Flare does not open links to folders.");
    }
    source_file(&shown, home).ok_or(CANNOT_SHOW)
}

/// A file the person picked itself, as the file system names it, when the viewer shows its kind: what a click shows,
/// and scripts and code as text.
pub fn source_file(abs: &str, home: &str) -> Option<String> {
    flare_term::path_open::resolve_file_by("", abs, home, &|name| {
        flare_term::path_open::plain_name(name)
            && flare_surfaces::preview::classify_source(name).is_some()
    })
    .map(|(_, real)| real)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_draws_the_files_view_for_the_controllers_number() {
        let panel = include_str!("../ui/panel.slint");
        assert!(panel.contains(&format!("files-on: root.kind == {KIND_FILES} &&")));
        // No other view of the panel has that number.
        assert_eq!(
            panel
                .matches(&format!("root.kind == {KIND_FILES} "))
                .count(),
            1
        );
    }

    #[test]
    fn the_home_search_leaves_out_the_guarded_folders() {
        let home = Path::new("/Users/me");
        for name in ["Desktop", "documents", "Library", "Music"] {
            assert!(is_guarded(home, &home.join(name)), "{name}");
        }
        assert!(!is_guarded(home, &home.join("code")));
        // Only the home's own: a project's `Documents` is searched.
        assert!(!is_guarded(home, &home.join("code").join("Documents")));
        assert!(!is_guarded(home, home));
    }

    #[test]
    fn a_files_message_prints_no_path() {
        let all = [
            FilesMsg::Root {
                run: 1,
                root: Ok(PathBuf::from("/secret")),
            },
            FilesMsg::Level {
                run: 1,
                rel: "secret".into(),
                level: Err(Reason::Gone),
            },
            FilesMsg::Found {
                run: 1,
                ask: 1,
                found: Found::default(),
            },
            FilesMsg::Ignored {
                tab: "secret".into(),
                root: PathBuf::from("/secret"),
                ignored: None,
            },
            FilesMsg::Open {
                tab: "secret".into(),
                ask: 1,
                target: Ok("/secret".into()),
            },
            FilesMsg::OpenSource {
                tab: "secret".into(),
                abs: "/secret".into(),
            },
        ];
        for m in all {
            let text = format!("{:?}", UiMsg::Files(FilesMsgBox(m)));
            assert!(text.contains("FilesMsg::"), "{text}");
            assert!(!text.contains("secret"), "{text}");
        }
    }

    #[test]
    fn a_row_says_what_it_is_and_draws_a_hidden_character_as_a_mark() {
        let row = |rel: &str, name: &str| Row {
            rel: rel.into(),
            name: name.into(),
            ..Row::default()
        };
        let folder = view_row(
            &Row {
                dir: true,
                ..row("src", "src")
            },
            false,
        );
        assert_eq!(folder.label.as_str(), "src, folder");
        assert!(folder.live && !folder.dim);
        let log = view_row(
            &Row {
                ignored: true,
                ..row("out/a.log", "a.log")
            },
            true,
        );
        assert_eq!(log.label.as_str(), "a.log, in out, ignored by git");
        assert_eq!(log.dir.as_str(), "out");
        assert!(log.dim);
        let turned = view_row(&row("a", "a\u{202e}txt.exe"), false);
        assert_eq!(turned.name.as_str(), "a[U+202E]txt.exe");
        let note = view_row(
            &Row {
                note: true,
                ..row("src", "More")
            },
            true,
        );
        assert!(!note.live && note.dir.is_empty() && note.label.is_empty());
    }

    #[test]
    fn a_disk_mounted_as_a_folder_is_no_server() {
        let disk = r"\\?\Volume{0a1b2c3d-0000-1111-2222-333344445555}";
        assert!(is_mounted_disk(disk) && is_mounted_disk(&format!("{disk}\\")));
        for other in [
            r"\\?\Volume{0a}\sub",
            r"\\?\Volume{..\UNC\evil\share}",
            r"\\?\UNC\evil\share",
            r"\\evil\share",
            r"C:\a",
        ] {
            assert!(!is_mounted_disk(other), "{other}");
        }
    }

    #[test]
    fn a_plain_file_leaves_no_computer() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("a.txt");
        std::fs::write(&file, "x").unwrap();
        assert!(!link_leaves_computer(&file.to_string_lossy()));
        // Refused by its words, before anything is asked of the server.
        #[cfg(windows)]
        assert!(link_leaves_computer(r"\\flare-test-host\share\a.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_server_is_found_in_any_part_of_the_way() {
        use std::os::unix::fs::symlink;
        let d = tempfile::tempdir().unwrap();
        let at = |name: &str| d.path().join(name);
        let leaves = |name: &str| link_leaves_computer(&at(name).to_string_lossy());
        std::fs::create_dir(at("sub")).unwrap();
        std::fs::write(at("sub/x.py"), "x").unwrap();
        // A folder in the middle of a link's words is itself a link to a server.
        symlink("/net/flare-test-host/share", at("b")).unwrap();
        symlink("b/x.py", at("a.py")).unwrap();
        // The tab's own folder is no exception: refused for good, not looked at again and again.
        for folder in [at("b"), at("b").join("sub")] {
            assert_eq!(root_of(&folder.to_string_lossy()), Err(NETWORK.to_string()));
        }
        assert!(leaves("a.py"));
        assert!(leaves("b/x.py"), "a folder above the file");
        // Up to the root, then down into the automounter.
        let climb = format!("{}net/flare-test-host/x", "../".repeat(40));
        symlink(climb, at("climb.py")).unwrap();
        assert!(leaves("climb.py"));
        // Links that stay here.
        symlink("sub/x.py", at("near.py")).unwrap();
        symlink("./sub/../near.py", at("dots.py")).unwrap();
        symlink("missing.py", at("gone.py")).unwrap();
        for name in ["near.py", "dots.py", "gone.py"] {
            assert!(!leaves(name), "{name}");
        }
        symlink("loop.py", at("loop.py")).unwrap();
        assert!(leaves("loop.py"));
    }

    #[test]
    fn a_network_folder_is_never_read() {
        let windows_only = [
            r"\\evil\share",
            r"\\?\UNC\evil\share",
            r"\\.\UNC\evil\share",
        ];
        let named = if cfg!(windows) {
            &windows_only[..]
        } else {
            &[]
        };
        for folder in named.iter().chain(&["//evil/share"]) {
            assert_eq!(root_of(folder), Err(NETWORK.to_string()), "{folder}");
        }
        assert_eq!(
            root_of("/no/such/folder/of/flare"),
            Err("The folder is gone.".to_string())
        );
    }
}
