//! Git worktree tabs on the UI thread: the sheet that makes a new worktree and opens a tab in it, and the tooltip line of
//! a tab in one. The menus and this file read no disk and start no git (rule 34): the workers in `trees_work` do, and
//! they answer with a [`TreesMsg`].
//!
//! The sheet opens at once and waits for what the folder's repository looks like. While git makes the worktree, Cancel
//! only hides the sheet: the tab still opens when git is done, and a failure brings the sheet back with its line.

use std::rc::Rc;
use std::sync::Arc;

use slint::{ModelRc, VecModel};

use super::git_glue::add_tip_line;
use super::{AppCtl, UiMsg};
use crate::git_watch::Runner;
use crate::menus_ui::{MenuRowData, NEW_WORKTREE, worktree_rows};
use crate::tabs_ui::RowData;
use crate::trees::{Facts, branch_clash, clash_words, default_branch, free_folder, worktree_of};
use crate::trees_work::{self, TreesMsg};
use crate::{SetOption, WorktreeLook};

/// The line when no thread could be started for git.
const NO_WORKER: &str = "Flare could not start git.";

/// What the window keeps of the worktrees.
#[derive(Default)]
pub struct Trees {
    /// The number of the last sheet, which its workers' answers carry.
    seq: u64,
    sheet: Option<NewTree>,
    /// The sheet is on the screen. It is not while git makes a worktree the person no longer waits for, or while its
    /// failure waits for a question to be answered.
    shown: bool,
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

    /// The folder menu's last row with its flyout ([`worktree_rows`]), after `rows`.
    pub(super) fn add_worktree_rows(&self, rows: &mut Vec<(MenuRowData, String)>) {
        let front = self
            .model
            .active_shell()
            .filter(|t| t.remote.is_none() && !t.cwd.is_empty())
            .map(|t| t.cwd.as_str());
        let more = worktree_rows(&self.prefs, front, rows);
        rows.extend(more);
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

    fn show_wtree(&mut self) {
        self.close_menu_quietly();
        self.close_overflow_quietly();
        self.clear_tip();
        self.term.hide_thumb();
        if let Some(app) = self.app() {
            // The sheet has the keys: a page that holds them gives them back (Escape must reach the sheet).
            self.web.release_focus(crate::window::hwnd_of(&app));
        }
        self.trees.shown = true;
        self.push_wtree();
        self.refresh();
    }

    fn push_wtree(&self) {
        let Some(app) = self.app() else { return };
        let sheet = self.trees.sheet.as_ref().filter(|_| self.trees.shown);
        if let Some(s) = sheet {
            app.set_wtree_look(s.look());
        }
        app.set_wtree_open(sheet.is_some());
    }

    /// A question or a dialog has the keys: nothing may take them from it.
    fn asking(&self) -> bool {
        self.app().is_some_and(|a| {
            a.get_dialog_open() || a.get_pask_open() || a.get_rfolder_open() || a.get_update_open()
        })
    }

    /// Shows the sheet of a failure that waited for a question over it.
    pub(super) fn show_waiting_wtree(&mut self) {
        let waits = |s: &NewTree| s.step != Step::Creating;
        if !self.trees.shown && self.trees.sheet.as_ref().is_some_and(waits) && !self.asking() {
            self.show_wtree();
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
            // The Settings list and the removal.
            TreesMsg::Listed { .. }
            | TreesMsg::Row { .. }
            | TreesMsg::Checked { .. }
            | TreesMsg::Removed { .. }
            | TreesMsg::Page(_)
            | TreesMsg::Press(_) => {}
        }
    }

    /// Git is done with a new worktree. A made one always gets its tab, an ordinary new one in that folder.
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
                self.open_folder(&path.to_string_lossy());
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

    /// Create: git makes the worktree the sheet shows.
    pub(super) fn wtree_go(&mut self) {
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

    /// Cancel, Escape or a press outside. While git makes the worktree this only hides the sheet.
    pub(super) fn wtree_cancel(&mut self) {
        if !self.trees.shown {
            return;
        }
        self.trees.shown = false;
        self.trees.sheet = self.trees.sheet.take().filter(|s| s.step == Step::Creating);
        self.push_wtree();
        self.clear_tip();
        self.refresh();
        self.focus_terminal();
    }
}
