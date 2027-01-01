//! Git worktree tabs on the UI thread: the sheet that makes a new worktree and opens a tab in it, the tooltip line of
//! a tab in one, the list in Settings > Tabs and the removal of a worktree. The menus and this file read no disk and
//! start no git (rule 34): the workers in `trees_work` do, and they answer with a [`TreesMsg`].
//!
//! The sheet opens at once and waits for what the folder's repository looks like. While git makes the worktree, Cancel
//! only hides the sheet: the tab still opens when git is done, and a failure brings the sheet back with its line.
//!
//! The list is read while its page shows and never else. A removal starts with a press on a row, and only there: a
//! check, the question, the yes, a second check, a look at the open tabs, and then git, which never gets a force. The
//! same sheet asks. Anything a check does not know refuses.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use flare_ctl::text::clean_text;
use flare_settings::page::worktrees::{RepoTrees, TreeRow, WorktreesInfo};
use flare_settings::recent_roots::{forget_root, recent_labels, recent_roots};
use slint::{ModelRc, VecModel};

use super::git_glue::add_tip_line;
use super::{AppCtl, UiMsg};
use crate::git_marks::BRANCH_MAX;
use crate::git_watch::Runner;
use crate::menus_ui::{MenuRowData, NEW_WORKTREE, OpenAs, worktree_rows};
use crate::tabs_ui::RowData;
use crate::trees::{
    Checked, Facts, Refusal, TreeRecord, Walk, age_words, branch_clash, clash_words,
    default_branch, free_folder, is_inside, refusal, removal_words, short_ref, size_words,
    worktree_of,
};
use crate::trees_work::{self, Cancel, Removed, RepoList, RowNews, TreesMsg};
use crate::{SetOption, WorktreeLook};

/// The line when no thread could be started for git.
const NO_WORKER: &str = "Flare could not start git.";
/// The line when git removed a worktree and its folder is still there. Flare deletes no file itself.
const LEFT: &str = "Git removed the worktree but left some files in this folder.";

/// What the window keeps of the worktrees.
#[derive(Default)]
pub struct Trees {
    /// The number of the last sheet or check, which its worker's answer carries.
    seq: u64,
    sheet: Option<NewTree>,
    /// The sheet is on the screen. It is not while git makes a worktree the person no longer waits for, or while its
    /// failure waits for a question to be answered.
    shown: bool,
    /// The worktree that is to be removed. One of the two sheets is on the screen at a time.
    removal: Option<Removal>,
    list: List,
    /// What a test runs git with.
    runner: Option<Arc<dyn Runner>>,
}

impl Trees {
    /// The failure the sheet shows, or will show when no question is over it.
    #[cfg(test)]
    pub(super) fn failure(&self) -> Option<&str> {
        let s = self.sheet.as_ref()?;
        (s.step == Step::Ready && !s.error.is_empty()).then_some(s.error.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// A worker reads the repository.
    Reading,
    /// The person fills the sheet in, or there is nothing to fill in and the error says why.
    Ready,
    /// Git makes the worktree.
    Creating,
}

/// One sheet for a new worktree tab, from its menu row to its tab.
struct NewTree {
    seq: u64,
    step: Step,
    /// `None` until they are read, and when no worktree can be made from this sheet.
    facts: Option<Box<Facts>>,
    /// The branch as it is typed.
    branch: String,
    /// The [`crate::trees::Base::rev`] picked.
    base: String,
    /// One model for the sheet's life: a new one at each letter would build the segments again.
    bases: ModelRc<SetOption>,
    path: String,
    error: String,
}

impl NewTree {
    fn reading(seq: u64) -> Self {
        Self {
            seq,
            step: Step::Reading,
            facts: None,
            branch: String::new(),
            base: String::new(),
            bases: ModelRc::default(),
            path: String::new(),
            error: String::new(),
        }
    }

    /// The branch as git gets it.
    fn name(&self) -> &str {
        self.branch.trim()
    }

    /// What the worker read of the repository.
    fn learned(&mut self, facts: Result<Box<Facts>, String>) {
        self.step = Step::Ready;
        let facts = match facts {
            Ok(facts) => facts,
            Err(why) => {
                self.error = why;
                return;
            }
        };
        let options: Vec<SetOption> = facts
            .bases
            .iter()
            .map(|b| SetOption {
                id: b.rev.as_str().into(),
                name: b.label.as_str().into(),
                ..SetOption::default()
            })
            .collect();
        self.bases = ModelRc::new(Rc::new(VecModel::from(options)));
        self.base = facts
            .bases
            .first()
            .map(|b| b.rev.clone())
            .unwrap_or_default();
        self.branch = default_branch(&facts.branches, &facts.place);
        self.facts = Some(facts);
        self.find_place();
    }

    /// The folder the branch gets; the folder it goes in while there is no name.
    fn find_place(&mut self) {
        let Some(facts) = &self.facts else { return };
        let path = match self.name() {
            "" => facts.place.dir.clone(),
            name => free_folder(&facts.place, name),
        };
        self.path = path.display().to_string();
    }

    /// The person changed something: the last failure is about what was there before.
    fn edited(&mut self) {
        self.error.clear();
        self.find_place();
    }

    /// Why this name cannot be used, as far as it is known here. Git has the last word on a name.
    fn clash(&self) -> Option<String> {
        let other = branch_clash(self.name(), &self.facts.as_ref()?.branches)?;
        Some(clash_words(self.name(), other))
    }

    fn can_go(&self) -> bool {
        self.step == Step::Ready
            && self.facts.is_some()
            && !self.name().is_empty()
            && self.clash().is_none()
    }

    /// Git failed. A sheet that was put away comes back only to say so: its field and its button are off, so what is
    /// typed for the shell at that moment names no branch and starts no second try.
    fn failed(&mut self, why: String, put_away: bool) {
        self.step = Step::Ready;
        self.error = why;
        if put_away {
            self.facts = None;
            self.bases = ModelRc::default();
        }
    }

    fn look(&self) -> WorktreeLook {
        let error = if self.error.is_empty() && self.step == Step::Ready {
            self.clash().unwrap_or_default()
        } else {
            self.error.clone()
        };
        let busy = self.step == Step::Creating;
        WorktreeLook {
            removing: false,
            title: NEW_WORKTREE.into(),
            body: "".into(),
            branch: self.branch.as_str().into(),
            bases: self.bases.clone(),
            base: self.base.as_str().into(),
            path: self.path.as_str().into(),
            error: error.into(),
            loading: self.step == Step::Reading,
            busy,
            can_go: self.can_go(),
            primary: if busy { "Creating" } else { "Create" }.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemoveStep {
    /// A worker looks at the worktree: before the question, and once more after the yes.
    Checking,
    /// The question is up.
    Asking,
    /// It says why the worktree stays, or what git left behind. There is only Cancel.
    Said,
    /// Git removes it.
    Removing,
}

/// One removal, from the press on Remove to git's answer.
struct Removal {
    seq: u64,
    step: RemoveStep,
    /// Its sheet is on the screen.
    shown: bool,
    main: PathBuf,
    /// The worktree's folder, as git writes it.
    path: String,
    /// The question as it was asked.
    asked: Option<String>,
    /// The person said yes to `asked`.
    agreed: bool,
    /// Git removed it.
    done: bool,
    error: String,
}

impl Removal {
    fn say(&mut self, why: String) {
        self.step = RemoveStep::Said;
        self.error = why;
    }

    fn look(&self) -> WorktreeLook {
        let busy = self.step == RemoveStep::Removing;
        let asks = busy || self.step == RemoveStep::Asking;
        let body = self.asked.as_deref().filter(|_| asks).unwrap_or_default();
        WorktreeLook {
            removing: true,
            title: if self.done {
                "Worktree removed"
            } else {
                "Remove this worktree?"
            }
            .into(),
            body: body.into(),
            path: folder_text(&self.path).into(),
            error: self.error.as_str().into(),
            loading: self.step == RemoveStep::Checking,
            busy,
            can_go: self.step == RemoveStep::Asking,
            primary: if busy { "Removing" } else { "Remove" }.into(),
            ..WorktreeLook::default()
        }
    }
}

/// Git's path as this system writes it.
fn folder_text(path: &str) -> String {
    trees_work::native(path).display().to_string()
}

/// The list in Settings > Tabs.
#[derive(Default)]
struct List {
    /// The number of the list in force. A worker with another number stops, and what it still says is dropped.
    live: Arc<AtomicU64>,
    showing: bool,
    /// The first answer is not in yet.
    looking: bool,
    repos: Vec<RepoList>,
    /// What is known of each worktree, by its [`TreeRecord::path`].
    known: HashMap<String, Known>,
    trouble: Option<String>,
}

#[derive(Default)]
struct Known {
    checked: Option<Box<Checked>>,
    used: Option<SystemTime>,
    walk: Option<Walk>,
}

impl List {
    fn is_live(&self, run: u64) -> bool {
        self.live.load(Ordering::SeqCst) == run
    }

    fn info(&self, open: &[String]) -> WorktreesInfo {
        // Two folders of one name are told apart by the folder above them, as in the folder menu.
        let mains: Vec<String> = self
            .repos
            .iter()
            .map(|r| r.main.display().to_string())
            .collect();
        let nothing = Known::default();
        let rows = |repo: &RepoList| -> Vec<TreeRow> {
            let paths: Vec<String> = repo.trees.iter().map(|t| folder_text(&t.path)).collect();
            repo.trees
                .iter()
                .zip(recent_labels(&paths))
                .map(|(t, name)| {
                    let known = self.known.get(&t.path).unwrap_or(&nothing);
                    let (sub, removable) =
                        row_words(t, known, open.iter().any(|f| is_inside(f, &t.path)));
                    TreeRow {
                        path: t.path.clone(),
                        name: name.label,
                        sub,
                        removable,
                    }
                })
                .collect()
        };
        WorktreesInfo {
            looking: self.looking,
            repos: self
                .repos
                .iter()
                .zip(recent_labels(&mains))
                .map(|(repo, name)| RepoTrees {
                    key: name.path,
                    name: name.label,
                    rows: rows(repo),
                })
                .collect(),
            trouble: self.trouble.clone(),
        }
    }
}

/// A row's words and whether Remove can be pressed: the branch, the size, the last use and why it is kept.
/// The size may still be on its way: the check before the question measures again.
fn row_words(t: &TreeRecord, known: &Known, open: bool) -> (String, bool) {
    let mut words = vec![match &t.branch {
        Some(b) => clean_text(short_ref(b), BRANCH_MAX),
        None => "no branch".into(),
    }];
    if let Some(w) = known.walk.filter(|w| !w.unreadable) {
        words.push(size_words(w.bytes));
    }
    if let Some(used) = known.used {
        let ago = SystemTime::now().duration_since(used).unwrap_or_default();
        words.push(age_words(ago.as_secs()));
    }
    let mut removable = false;
    if let Some(checked) = &known.checked {
        let why = refusal(&Checked {
            open_here: Some(open),
            walk: Some(known.walk.unwrap_or_default()),
            ..Checked::clone(checked)
        });
        removable = why.is_none();
        words.extend(why.iter().map(Refusal::short));
        // These two hide the reasons after them: what is not saved is said as well.
        if let (Some(Refusal::Locked(_) | Refusal::Open), Some(s)) = (&why, &checked.state) {
            let unsaved = s.changed + s.untracked;
            let more = [
                (unsaved > 0).then_some(Refusal::Unsaved(unsaved)),
                s.only_here.filter(|n| *n > 0).map(Refusal::OnlyHere),
            ];
            words.extend(more.iter().flatten().map(Refusal::short));
        }
    }
    (words.join(" \u{b7} "), removable)
}

impl AppCtl {
    /// What a test runs git with, in place of the runner that runs nothing.
    #[cfg(test)]
    pub(super) fn set_trees_runner(&mut self, runner: Arc<dyn Runner>) {
        self.trees.runner = Some(runner);
    }

    fn trees_runner(&self) -> Arc<dyn Runner> {
        match &self.trees.runner {
            Some(r) => Arc::clone(r),
            None => self.git_runner(),
        }
    }

    /// The folder menu's "New worktree tab" with its flyout ([`worktree_rows`]), after `rows`. False: it has none.
    pub(super) fn add_worktree_rows(&self, rows: &mut Vec<(MenuRowData, String)>) -> bool {
        let front = self
            .model
            .active_shell()
            .filter(|t| t.remote.is_none() && !t.cwd.is_empty())
            .map(|t| t.cwd.as_str());
        let more = worktree_rows(&self.prefs, front, rows);
        let any = !more.is_empty();
        rows.extend(more);
        any
    }

    /// "Worktree of <repo>" under the tooltip of a local tab in `<repo>/.claude/worktrees/<name>`. From the folder's
    /// path alone, so it is there with Git info off and starts nothing.
    pub(super) fn wear_worktrees(&self, rows: &mut [RowData]) {
        for t in self.model.state.tabs.iter().filter(|t| t.remote.is_none()) {
            if let Some(repo) = worktree_of(&t.cwd)
                && let Some(r) = rows.iter_mut().find(|r| r.id == t.id && !r.settings)
            {
                add_tip_line(r, &format!("Worktree of {repo}"));
            }
        }
    }

    /// Opens the sheet for a new worktree of `folder`'s repository. While git still makes one, its sheet comes back
    /// instead: one at a time.
    pub(super) fn open_new_worktree(&mut self, folder: &str) {
        let creating = |s: &NewTree| s.step == Step::Creating;
        if !self.trees.sheet.as_ref().is_some_and(creating) {
            self.trees.seq += 1;
            let seq = self.trees.seq;
            self.trees.sheet = Some(NewTree::reading(seq));
            let (runner, post) = (self.trees_runner(), Arc::clone(&self.deps.post));
            let folder = folder.to_string();
            let started = trees_work::start("flare-worktree-facts", move || {
                let facts = trees_work::facts(&*runner, &folder).map(Box::new);
                post(UiMsg::Trees(TreesMsg::Facts { seq, facts }));
            });
            if !started && let Some(s) = &mut self.trees.sheet {
                s.learned(Err(NO_WORKER.into()));
            }
        }
        self.show_wtree();
    }

    /// The sheet for a new worktree, in place of a removal's.
    fn show_wtree(&mut self) {
        if self.removal_up() {
            self.put_removal_away();
        }
        self.trees.shown = true;
        self.raise_wtree();
    }

    /// Puts the sheet that is to be shown on the screen: what else is open closes, and the sheet gets the keys.
    fn raise_wtree(&mut self) {
        self.close_menu_quietly();
        self.clear_tip();
        self.term.hide_thumb();
        if let Some(app) = self.app() {
            // The sheet has the keys: a page that holds them gives them back (Escape must reach the sheet).
            self.web.release_focus(crate::window::hwnd_of(&app));
        }
        self.push_wtree();
        self.refresh();
    }

    fn push_wtree(&self) {
        let Some(app) = self.app() else { return };
        let new = self.trees.sheet.as_ref().filter(|_| self.trees.shown);
        let removal = self.trees.removal.as_ref().filter(|r| r.shown);
        let look = new.map(NewTree::look).or(removal.map(Removal::look));
        let open = look.is_some();
        if let Some(look) = look {
            app.set_wtree_look(look);
        }
        app.set_wtree_open(open);
    }

    /// A question or a dialog has the keys: nothing may take them from it.
    fn asking(&self) -> bool {
        self.app().is_some_and(|a| {
            a.get_dialog_open()
                || a.get_pask_open()
                || a.get_rfolder_open()
                || a.get_update_open()
                || a.get_ssearch_open()
        })
    }

    /// Shows the sheet of a failure that waited for a question over it.
    pub(super) fn show_waiting_wtree(&mut self) {
        if self.trees.shown || self.removal_up() || self.asking() {
            return;
        }
        let waits = |s: &NewTree| s.step != Step::Creating;
        if self.trees.sheet.as_ref().is_some_and(waits) {
            self.show_wtree();
        } else if self
            .trees
            .removal
            .as_ref()
            .is_some_and(|r| r.step == RemoveStep::Said)
        {
            self.show_removal();
        }
    }

    /// A worker's answer.
    pub(super) fn trees_msg(&mut self, m: TreesMsg) {
        match m {
            TreesMsg::Facts { seq, facts } => {
                let sheet = self.trees.sheet.as_mut();
                if let Some(s) = sheet.filter(|s| s.seq == seq && s.step == Step::Reading) {
                    s.learned(facts);
                    self.push_wtree();
                }
            }
            TreesMsg::Made { seq, made } => self.worktree_made(seq, made),
            TreesMsg::Page(on) => self.trees_page(on),
            TreesMsg::Listed {
                run,
                repos,
                trouble,
            } => {
                let list = &mut self.trees.list;
                if list.is_live(run) {
                    list.looking = false;
                    list.repos = repos;
                    list.trouble = trouble;
                    list.known.clear();
                    self.push_trees_list();
                }
            }
            TreesMsg::Row { run, path, news } => {
                let list = &mut self.trees.list;
                if list.is_live(run) {
                    let known = list.known.entry(path).or_default();
                    match news {
                        RowNews::State { checked, used } => {
                            known.checked = Some(checked);
                            known.used = used;
                        }
                        RowNews::Walked(walk) => known.walk = Some(walk),
                    }
                    self.push_trees_list();
                }
            }
            TreesMsg::Press(path) => self.press_remove(&path),
            TreesMsg::Checked { seq, checked } => self.removal_checked(seq, checked),
            TreesMsg::Removed { seq, removed } => self.removal_done(seq, removed),
        }
    }

    /// Git is done with a new worktree. A made one always gets its tab, an ordinary new one in that folder: a chat when
    /// new tabs open so.
    fn worktree_made(&mut self, seq: u64, made: Result<std::path::PathBuf, String>) {
        let shown = self.trees.shown;
        match made {
            Ok(path) => {
                if self.trees.sheet.as_ref().is_some_and(|s| s.seq == seq) {
                    self.trees.sheet = None;
                    self.trees.shown = false;
                    // Before the keys go to the terminal: an open sheet keeps them.
                    self.push_wtree();
                }
                self.clear_tip();
                self.open_place(&path.to_string_lossy(), OpenAs::Set);
                if !self.asking() {
                    self.focus_terminal();
                }
            }
            Err(why) => {
                let sheet = self.trees.sheet.as_mut();
                let Some(s) = sheet.filter(|s| s.seq == seq) else {
                    return;
                };
                s.failed(why, !shown);
                if shown {
                    self.push_wtree();
                } else {
                    self.show_waiting_wtree();
                }
            }
        }
    }

    /// The branch's name was typed.
    pub(super) fn wtree_branch(&mut self, text: &str) {
        if let Some(s) = self.wtree_ready() {
            s.branch = text.to_string();
            s.edited();
            self.push_wtree();
        }
    }

    pub(super) fn wtree_base(&mut self, rev: &str) {
        if let Some(s) = self.wtree_ready()
            && let Some(facts) = &s.facts
            && facts.bases.iter().any(|b| b.rev == rev)
        {
            s.base = rev.to_string();
            s.edited();
            self.push_wtree();
        }
    }

    /// The sheet on the screen, while it can be filled in.
    fn wtree_ready(&mut self) -> Option<&mut NewTree> {
        let shown = self.trees.shown;
        let sheet = self.trees.sheet.as_mut();
        sheet.filter(|s| shown && s.step == Step::Ready && s.facts.is_some())
    }

    /// The sheet's button. Create: git makes the worktree the sheet shows. Remove: the yes.
    pub(super) fn wtree_go(&mut self) {
        if self.removal_up() {
            self.removal_agreed();
            return;
        }
        let (runner, post) = (self.trees_runner(), Arc::clone(&self.deps.post));
        let Some(s) = self.wtree_ready().filter(|s| s.can_go()) else {
            return;
        };
        let Some(facts) = s.facts.clone() else { return };
        s.step = Step::Creating;
        s.error.clear();
        let (seq, branch, base) = (s.seq, s.name().to_string(), s.base.clone());
        let started = trees_work::start("flare-worktree-add", move || {
            let made = trees_work::create(&*runner, &facts, &branch, &base);
            post(UiMsg::Trees(TreesMsg::Made { seq, made }));
        });
        if !started {
            s.failed(NO_WORKER.into(), false);
        }
        self.push_wtree();
    }

    /// Cancel, Escape or a press outside. While git makes or removes the worktree this only hides the sheet.
    pub(super) fn wtree_cancel(&mut self) {
        if self.removal_up() {
            self.put_removal_away();
        } else if self.trees.shown {
            self.trees.shown = false;
            self.trees.sheet = self.trees.sheet.take().filter(|s| s.step == Step::Creating);
        } else {
            return;
        }
        self.push_wtree();
        self.clear_tip();
        self.refresh();
        self.focus_terminal();
    }

    // ---- the list in Settings ----

    /// The Tabs page came to the front or went. The worktrees are read then and never else.
    fn trees_page(&mut self, on: bool) {
        // Also when it goes: the worker that runs stops.
        self.trees.list.live.fetch_add(1, Ordering::SeqCst);
        self.trees.list = List {
            live: Arc::clone(&self.trees.list.live),
            showing: on,
            ..List::default()
        };
        if on {
            self.look_for_trees();
        }
    }

    /// Reads the worktrees of the repositories that the open local tabs, the hidden sessions and the recent folders are
    /// in, on a worker. The rows that are shown stay until the answer is in.
    fn look_for_trees(&mut self) {
        let mut folders: Vec<String> = self.local_shells().map(|t| t.cwd.clone()).collect();
        folders.extend(recent_roots(&self.prefs));
        let (runner, post) = (self.trees_runner(), Arc::clone(&self.deps.post));
        let list = &mut self.trees.list;
        list.looking = true;
        let cancel = Cancel {
            run: list.live.fetch_add(1, Ordering::SeqCst) + 1,
            live: Arc::clone(&list.live),
        };
        let started = trees_work::start("flare-worktree-list", move || {
            trees_work::list(&*runner, &folders, &cancel, &|m| post(UiMsg::Trees(m)));
        });
        if !started {
            list.looking = false;
            list.trouble = Some(NO_WORKER.into());
        }
        self.push_trees_list();
    }

    /// Hands the list to its page. A tab that opened or closed changes it too, so each refresh does this while it shows.
    pub(super) fn push_trees_list(&self) {
        if !self.trees.list.showing {
            return;
        }
        if let Some(s) = &self.settings
            && let Ok(mut s) = s.try_borrow_mut()
        {
            s.set_worktrees(self.trees.list.info(&self.open_places()));
        }
    }

    /// The tabs and the hidden sessions with a shell on this computer.
    fn local_shells(&self) -> impl Iterator<Item = &flare_tabs::tabs::Tab> {
        let hidden = self.model.hidden().iter().map(|h| &h.tab);
        let tabs = self.model.state.tabs.iter().chain(hidden);
        tabs.filter(|t| t.remote.is_none() && !t.cwd.is_empty())
    }

    /// The folders on this computer that something of Flare is open in: each shell's, where its agent works and was
    /// started (the agent's own program stays there), and each second shell's, in its drawer or hidden.
    fn open_places(&self) -> Vec<String> {
        self.local_shells()
            .flat_map(|t| {
                [
                    Some(t.cwd.as_str()),
                    self.hub.agent_folder(&t.id),
                    self.hub.agent_start_folder(&t.id),
                ]
            })
            .flatten()
            .map(str::to_string)
            .chain(self.drawer.folders())
            .collect()
    }

    // ---- a removal ----

    fn removal_up(&self) -> bool {
        self.trees.removal.as_ref().is_some_and(|r| r.shown)
    }

    fn show_removal(&mut self) {
        if let Some(r) = &mut self.trees.removal {
            r.shown = true;
            self.raise_wtree();
        }
    }

    /// The removal's sheet goes. Nothing is removed before git runs; once it does, it goes on.
    fn put_removal_away(&mut self) {
        let running = |r: &Removal| r.step == RemoveStep::Removing;
        self.trees.removal = self.trees.removal.take().filter(running);
        if let Some(r) = &mut self.trees.removal {
            r.shown = false;
        }
    }

    /// Remove was pressed on a row. Only a worktree of the list that is shown: a main checkout is in none.
    fn press_remove(&mut self, path: &str) {
        if self.trees.shown || self.asking() {
            return;
        }
        // One at a time: the one that runs, or that still has something to say.
        if self.trees.removal.is_none() {
            let mut repos = self.trees.list.repos.iter();
            let Some(repo) = repos.find(|r| r.trees.iter().any(|t| t.path == path)) else {
                return;
            };
            self.trees.removal = Some(Removal {
                seq: 0,
                step: RemoveStep::Checking,
                shown: false,
                main: repo.main.clone(),
                path: path.to_string(),
                asked: None,
                agreed: false,
                done: false,
                error: String::new(),
            });
            self.check_removal();
        }
        self.show_removal();
    }

    /// Looks at the worktree afresh, on a worker.
    fn check_removal(&mut self) {
        let (runner, post) = (self.trees_runner(), Arc::clone(&self.deps.post));
        let open = self.open_places();
        self.trees.seq += 1;
        let seq = self.trees.seq;
        let Some(r) = &mut self.trees.removal else {
            return;
        };
        r.seq = seq;
        r.step = RemoveStep::Checking;
        let (main, path) = (r.main.clone(), r.path.clone());
        let started = trees_work::start("flare-worktree-check", move || {
            let checked = trees_work::check(&*runner, &main, &path, &open).map(Box::new);
            post(UiMsg::Trees(TreesMsg::Checked { seq, checked }));
        });
        if !started {
            r.say(NO_WORKER.into());
        }
    }

    /// The yes: everything is looked at once more before git runs.
    fn removal_agreed(&mut self) {
        if let Some(r) = &mut self.trees.removal
            && r.step == RemoveStep::Asking
        {
            r.agreed = true;
            self.check_removal();
            self.push_wtree();
        }
    }

    /// A check answered: a reason to keep the worktree, the question, or after the yes git's turn.
    fn removal_checked(&mut self, seq: u64, checked: Result<Box<Checked>, String>) {
        // A tab may have opened there since the worker was asked.
        let open = self.open_places();
        let (runner, post) = (self.trees_runner(), Arc::clone(&self.deps.post));
        let release = self.deps.host.warm_release();
        let Some(r) = &mut self.trees.removal else {
            return;
        };
        if r.seq != seq || r.step != RemoveStep::Checking {
            return;
        }
        let clean = checked.and_then(|mut c| {
            if open.iter().any(|f| is_inside(f, &r.path)) {
                c.open_here = Some(true);
            }
            match refusal(&c) {
                Some(why) => Err(why.words()),
                None => Ok(c),
            }
        });
        match clean {
            Err(why) => r.say(why),
            Ok(c) => {
                let words = removal_words(&c);
                // A yes is for what was asked: another branch or other ignored files are asked about again.
                if r.agreed && r.asked.as_deref() == Some(words.as_str()) {
                    r.step = RemoveStep::Removing;
                    let main = r.main.clone();
                    let started = trees_work::start("flare-worktree-remove", move || {
                        let removed = trees_work::remove(&*runner, &main, &c, &*release);
                        post(UiMsg::Trees(TreesMsg::Removed { seq, removed }));
                    });
                    if !started {
                        r.say(NO_WORKER.into());
                    }
                } else {
                    r.asked = Some(words);
                    r.agreed = false;
                    r.step = RemoveStep::Asking;
                }
            }
        }
        self.push_wtree();
    }

    /// Git is done. The folder leaves the recent folders; the pins are the person's own and stay.
    fn removal_done(&mut self, seq: u64, removed: Result<Removed, String>) {
        let Some(r) = &mut self.trees.removal else {
            return;
        };
        if r.seq != seq || r.step != RemoveStep::Removing {
            return;
        }
        let (shown, path) = (r.shown, r.path.clone());
        let gone = removed == Ok(Removed { left: false });
        match removed {
            Ok(_) => {
                r.done = true;
                r.say(LEFT.into());
                for f in recent_roots(&self.prefs) {
                    if is_inside(&f, &path) {
                        forget_root(&self.prefs, &f);
                    }
                }
            }
            Err(why) => r.say(why),
        }
        if gone {
            self.trees.removal = None;
        }
        self.push_wtree();
        if gone && shown {
            // A question over the sheet keeps the keys, and gives them back when it is answered.
            if !self.asking() {
                self.focus_terminal();
            }
        } else {
            self.show_waiting_wtree();
        }
        if self.trees.list.showing {
            self.look_for_trees();
        }
    }
}
