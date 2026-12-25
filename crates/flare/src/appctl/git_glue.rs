//! Git marks in the sidebar (rule 1532, docs/features.md "Git marks in the sidebar"): the window's side. Each refresh
//! puts the marks the worker last read on the rows, and tells the worker which folders to read, only when that set
//! changes. A tab's folder is its agent's folder, else its shell's (as file links read them); a remote tab, a network
//! share and a tab with no folder read nothing. While the Settings switch is off there is no worker at all, unless the
//! rows' second line shows the branch (rule 1819): then the worker reads, but asks GitHub nothing and no mark shows. "Tell the
//! agent about its pull request" runs it too, wherever the tabs are: then it asks GitHub, and still no mark shows. An agent's
//! turn that ends (its tab leaves the working set) asks the worker to read again at once.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use super::{AppCtl, UiMsg, link_folder};
use crate::git_marks::{PrKey, PrLink, Ticks, copy_branch, marks_for, shown_branch};
use crate::git_watch::{
    FolderGit, GitWatch, News, NoRunner, ProcRunner, Runner, Snapshot, Want, local_folder,
};
use crate::pr_news::Answer;
use crate::tabs_ui::RowData;
use flare_settings::agent_prefs::pr_tell_on;
use flare_settings::sidebar::GhTrouble;
use flare_settings::tab_line::{TabLine, tab_line};
use flare_tabs::sidebar_rows::find_keeps;
use flare_tabs::tabs::Tab;

/// What the window keeps of the git marks.
#[derive(Default)]
pub struct GitMarks {
    watch: Option<GitWatch>,
    sent: Option<Want>,
    snap: Snapshot,
    /// Why the worker reads no pull requests, for Settings.
    trouble: Option<GhTrouble>,
    /// The folder read for each tab, by tab id.
    folders: HashMap<String, String>,
    working: HashSet<String>,
    /// How many snapshots this worker posted, for the tests: its first one is always empty there.
    #[cfg(test)]
    got: usize,
}

impl GitMarks {
    /// The branch checked out in `tab`'s folder as it is drawn ([`shown_branch`]), while read; none for a detached HEAD.
    pub fn branch_of(&self, tab: &str) -> Option<String> {
        shown_branch(self.raw_branch_of(tab)?)
    }

    /// What Find a tab also looks in for `tab`: its branch and, with `pr`, its pull request as `#386`, one per line;
    /// empty while nothing is read.
    fn find_text(&self, tab: &str, pr: bool) -> String {
        let number = self
            .folders
            .get(tab)
            .and_then(|f| self.snap.get(f))
            .and_then(|g| g.pr.as_ref())
            .filter(|_| pr)
            .map(|p| format!("#{}", p.number));
        let lines: Vec<String> = self.branch_of(tab).into_iter().chain(number).collect();
        lines.join("\n")
    }

    /// That branch's exact name, for the tab's menu to copy ([`copy_branch`]).
    pub(super) fn copy_branch_of(&self, tab: &str) -> Option<String> {
        copy_branch(self.raw_branch_of(tab)?)
    }

    fn raw_branch_of(&self, tab: &str) -> Option<&str> {
        self.folder_of(tab)?.local.as_ref()?.branch.as_deref()
    }

    /// What was read of `tab`'s folder; nothing while no worker runs.
    fn folder_of(&self, tab: &str) -> Option<&FolderGit> {
        self.snap.get(self.folders.get(tab)?)
    }

    /// Settings came to the front: a `gh` that was missing or signed out is tried again, so the reason there is current.
    pub(super) fn look_again(&self) {
        if let Some(w) = &self.watch {
            w.look_again();
        }
    }

    /// Puts a handle with no worker in place; the answer counts how often it was asked to look again.
    #[cfg(test)]
    pub(super) fn unman(&mut self) -> impl Fn() -> usize + use<> {
        let (watch, looks) = GitWatch::unmanned();
        self.watch = Some(watch);
        looks
    }
}

/// Puts one more line under the row's tooltip (the name comes first when there was none).
fn add_tip_line(r: &mut RowData, line: &str) {
    if r.tip.is_empty() {
        r.tip.clone_from(&r.label);
    }
    r.tip.push('\n');
    r.tip.push_str(line);
}

/// The ticks in force.
pub fn ticks_of(prefs: &flare_settings::kv::PrefStore) -> Ticks {
    use flare_settings::sidebar::git_tick;
    Ticks {
        push: git_tick(prefs, "git-push"),
        pull: git_tick(prefs, "git-pull"),
        pr: git_tick(prefs, "git-pr"),
        fail: git_tick(prefs, "git-fail"),
        merged: git_tick(prefs, "git-merged"),
    }
}

impl AppCtl {
    /// The program runner of the git marks: the real one, but never in the app's own tests or under `--e2e` (nothing
    /// there may start a process or reach the network).
    fn git_runner(&self) -> Arc<dyn Runner> {
        if cfg!(test) || self.deps.e2e {
            Arc::new(NoRunner)
        } else {
            Arc::new(ProcRunner)
        }
    }

    /// The folder whose git is read for `t`: its agent's, else its shell's.
    fn git_folder(&self, t: &Tab) -> Option<String> {
        if t.remote.is_some() {
            return None;
        }
        let shell = (!t.cwd.is_empty()).then_some(t.cwd.as_str());
        link_folder(self.hub.agent_folder(&t.id), shell).filter(|f| local_folder(f))
    }

    /// What GitHub last said of the branch in the folder `t` is in now, for the messages about its pull request.
    pub(super) fn git_news(&self, t: &Tab) -> Option<&(PrKey, Answer)> {
        self.git.snap.get(&self.git_folder(t)?)?.news.as_ref()
    }

    /// Puts the git marks on the rows (none while the switch is off) and keeps the worker on the folders shown, for the
    /// marks, for the branch on the second line (rule 1819) or for the messages about pull requests.
    pub(super) fn wear_git(&mut self, rows: &mut [RowData], working: &HashSet<String>) {
        let marks = flare_settings::sidebar::git_on(&self.prefs);
        let branch = tab_line(&self.prefs) == TabLine::Branch;
        let tell = pr_tell_on(&self.prefs);
        // Tabs along the top: no sidebar to show them.
        let (marks, branch) = (marks && self.vertical(), branch && self.vertical());
        // Nobody wants it: no worker, nothing read, nothing kept.
        if !(marks || branch || tell) {
            if self.git.watch.is_some() || !self.git.snap.is_empty() {
                self.git = GitMarks::default();
                self.tell_gh_trouble();
            }
            return;
        }
        let ticks = ticks_of(&self.prefs);
        // A session another machine opened here has no row, but its agent counts for who is told.
        let hidden = self.model.hidden().iter().filter(|_| tell).map(|h| &h.tab);
        let folders: HashMap<String, String> = self
            .model
            .state
            .tabs
            .iter()
            .chain(hidden)
            .filter_map(|t| Some((t.id.clone(), self.git_folder(t)?)))
            .collect();
        let want = Want {
            folders: folders.values().cloned().collect::<BTreeSet<_>>(),
            github: (marks && ticks.wants_github()) || tell,
            news: tell,
        };
        if self.git.watch.is_none() {
            let post = Arc::clone(&self.deps.post);
            self.git.watch = GitWatch::start(
                self.git_runner(),
                Arc::new(move |news| {
                    post(match news {
                        News::Folders(snap) => UiMsg::Git(snap),
                        News::Gh(why) => UiMsg::GitHub(why),
                    });
                }),
            );
        }
        if self.git.sent.as_ref() != Some(&want) {
            if let Some(w) = &self.git.watch {
                w.want(want.clone());
            }
            self.git.sent = Some(want);
        }
        // A turn ended: the agent may have committed or pushed.
        if self.git.working.iter().any(|id| !working.contains(id))
            && let Some(w) = &self.git.watch
        {
            w.nudge();
        }
        self.git.working.clone_from(working);
        self.git.folders = folders;
        // Read for the messages alone, nothing of it counts in the list.
        if marks || branch {
            self.find_in_git(rows, marks && ticks.wants_github());
        }
        if !marks {
            return;
        }

        for r in rows.iter_mut().filter(|r| !r.settings) {
            let Some(g) = self.git.folder_of(&r.id) else {
                continue;
            };
            let worn = marks_for(g.local.as_ref(), g.pr.as_ref(), ticks);
            // The row's tooltip names the branch and what the marks say, one line (owner spec 2026-12-12).
            if !worn.tip.is_empty() {
                add_tip_line(r, &worn.tip);
            }
            r.git = worn;
        }
    }

    /// Find a tab also keeps a row by its branch and, with `pr`, its pull request's number: only what the worker has
    /// read already, so finding starts no read. Tabs along the top read no git (rule 1532) and never come here.
    fn find_in_git(&self, rows: &mut [RowData], pr: bool) {
        if self.query.trim().is_empty() {
            return;
        }
        for r in rows.iter_mut().filter(|r| !r.settings && !r.kept) {
            let text = self.git.find_text(&r.id, pr);
            if text.is_empty() {
                continue;
            }
            // With the folder, so a query may name both ("web feat").
            if let Some(t) = self.model.state.tabs.iter().find(|t| t.id == r.id) {
                r.kept = find_keeps(&self.query, &r.label, &format!("{}\n{text}", t.cwd));
            }
        }
    }

    /// Whether the rows show each tab's context (rule 1819): only then does a new percent redraw them.
    pub(super) fn context_on_rows(&self) -> bool {
        self.vertical() && tab_line(&self.prefs) == TabLine::Context
    }

    /// Takes what is said of `tab`'s context (rule 1531); its row follows when it shows it.
    pub(super) fn set_context(&mut self, tab: &str, news: crate::usage_feed::ContextNews) {
        let before = self.usage.context_of(tab);
        self.usage.context(tab, news);
        if self.usage.context_of(tab) != before && self.context_on_rows() {
            self.refresh();
        }
    }

    /// Takes what is said of `tab`'s model and effort (rule 1820); its row follows when it shows one of them.
    pub(super) fn set_about(&mut self, tab: &str, news: crate::usage_feed::AboutNews) {
        let shown =
            self.vertical() && matches!(tab_line(&self.prefs), TabLine::Model | TabLine::Effort);
        if self.usage.about(tab, news) && shown {
            self.refresh();
        }
    }

    /// Puts the second line on the rows (rule 1819), after [`AppCtl::wear_git`] read the folders. With Branch the
    /// tooltip has the whole name, as the row cuts a long one.
    pub(super) fn wear_line(&self, rows: &mut [RowData]) {
        let choice = tab_line(&self.prefs);
        crate::tabs_ui::wear_line(
            rows,
            choice,
            // A remote tab's percent is its host's (rule 1581).
            &|id| {
                self.usage
                    .context_of(id)
                    .or_else(|| self.remote_compact.get(id).copied().flatten())
            },
            &|id| self.usage.about_of(id),
            // Tabs along the top have no second line, whoever runs the worker.
            &|id| self.git.branch_of(id).filter(|_| self.vertical()),
        );
        if choice != TabLine::Branch {
            return;
        }
        // The line of the marks starts with the branch already.
        for r in rows
            .iter_mut()
            .filter(|r| !r.settings && r.git.tip.is_empty())
        {
            if let Some(branch) = self.git.branch_of(&r.id) {
                add_tip_line(r, &branch);
            }
        }
    }

    /// Where the pull request of `tab`'s branch is, for its menu. An answer kept from before Git info or the last pull
    /// request tick went off does not count.
    pub(super) fn pr_link_of(&self, tab: &str) -> Option<PrLink> {
        if !flare_settings::sidebar::git_asks_github(&self.prefs) {
            return None;
        }
        self.git.folder_of(tab)?.link.clone()
    }

    /// Whether the worker was told to ask GitHub; `None` while there is no worker.
    #[cfg(test)]
    pub(super) fn git_asked(&self) -> Option<bool> {
        self.git.watch.as_ref()?;
        self.git.sent.as_ref().map(|w| w.github)
    }

    /// Whether that ask carries the news of the pull requests; `None` while there is no worker.
    #[cfg(test)]
    pub(super) fn git_news_asked(&self) -> Option<bool> {
        self.git.watch.as_ref()?;
        self.git.sent.as_ref().map(|w| w.news)
    }

    /// How many snapshots the worker posted since it started.
    #[cfg(test)]
    pub(super) fn git_got(&self) -> usize {
        self.git.got
    }

    /// The worker read something new.
    pub(super) fn git_msg(&mut self, snap: Snapshot) {
        if self.git.watch.is_none() {
            return;
        }
        self.git.snap = snap;
        #[cfg(test)]
        {
            self.git.got += 1;
        }
        self.refresh();
        // The account switch has its turn first, then the messages about the pull requests.
        if pr_tell_on(&self.prefs) {
            self.claude_step();
        }
    }

    /// The worker found out why there are no pull requests, or that `gh` works again.
    pub(super) fn git_trouble_msg(&mut self, why: Option<GhTrouble>) {
        if self.git.watch.is_none() {
            return;
        }
        self.git.trouble = why;
        self.tell_gh_trouble();
    }

    /// Hands the reason in force to Settings. The sidebar never shows it (rule 1532).
    pub(super) fn tell_gh_trouble(&self) {
        if let Some(s) = &self.settings
            && let Ok(mut s) = s.try_borrow_mut()
        {
            s.set_gh_trouble(self.git.trouble);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_marks::{LocalGit, PrInfo, PrState};

    #[test]
    fn the_ticks_follow_the_prefs() {
        let p = flare_settings::kv::PrefStore::memory();
        assert_eq!(ticks_of(&p), Ticks::ALL);
        flare_settings::sidebar::set_git_tick(&p, "git-merged", false);
        assert!(!ticks_of(&p).merged);
        assert!(ticks_of(&p).wants_github());
        for id in ["git-pr", "git-fail"] {
            flare_settings::sidebar::set_git_tick(&p, id, false);
        }
        assert!(!ticks_of(&p).wants_github());
    }

    #[test]
    fn a_folder_snapshot_makes_the_marks() {
        let g = FolderGit {
            local: Some(LocalGit {
                branch: Some("feat/x".into()),
                upstream: Some("origin/feat/x".into()),
                ahead: 2,
                behind: 0,
                counted: true,
            }),
            pr: Some(PrInfo {
                number: 386,
                title: "Fix the sidebar".into(),
                state: PrState::Open,
                draft: true,
                ci_failed: false,
            }),
            link: None,
        };
        let m = marks_for(g.local.as_ref(), g.pr.as_ref(), Ticks::ALL);
        assert_eq!(m.tip, "feat/x: 2 to push, PR #386 draft: Fix the sidebar");
    }

    #[test]
    fn the_find_text_is_the_branch_and_the_number() {
        let git = |branch: Option<&str>| FolderGit {
            local: Some(LocalGit {
                branch: branch.map(str::to_string),
                upstream: None,
                ahead: 0,
                behind: 0,
                counted: false,
            }),
            pr: Some(PrInfo {
                number: 386,
                title: String::new(),
                state: PrState::Open,
                draft: false,
                ci_failed: false,
            }),
            ..Default::default()
        };
        let g = GitMarks {
            snap: Snapshot::from([
                ("/a".to_string(), git(Some("feat/x"))),
                ("/b".to_string(), git(None)),
            ]),
            folders: [("a", "/a"), ("b", "/b"), ("c", "/c")]
                .map(|(t, f)| (t.to_string(), f.to_string()))
                .into(),
            ..GitMarks::default()
        };
        assert_eq!(g.find_text("a", true), "feat/x\n#386");
        assert_eq!(g.find_text("a", false), "feat/x");
        assert_eq!(g.find_text("b", true), "#386", "a detached HEAD");
        assert_eq!(g.find_text("b", false), "");
        assert_eq!(g.find_text("c", true), "", "no repo");
        assert_eq!(g.find_text("d", true), "", "no folder read");
    }
}
