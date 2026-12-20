//! Git marks in the sidebar (rule 1532, docs/features.md "Git marks in the sidebar"): the window's side. Each refresh
//! puts the marks the worker last read on the rows, and tells the worker which folders to read, only when that set
//! changes. A tab's folder is its agent's folder, else its shell's (as file links read them); a remote tab, a network
//! share and a tab with no folder read nothing. While the Settings switch is off there is no worker at all. An agent's
//! turn that ends (its tab leaves the working set) asks the worker to read again at once.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use super::{AppCtl, UiMsg, link_folder};
use crate::git_marks::{Ticks, marks_for};
use crate::git_watch::{GitWatch, NoRunner, ProcRunner, Runner, Snapshot, Want, local_folder};
use crate::tabs_ui::RowData;

/// What the window keeps of the git marks.
#[derive(Default)]
pub struct GitMarks {
    watch: Option<GitWatch>,
    sent: Option<Want>,
    snap: Snapshot,
    working: HashSet<String>,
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

    /// Puts the git marks on the rows (none while the switch is off) and keeps the worker on the folders shown.
    pub(super) fn wear_git(&mut self, rows: &mut [RowData], working: &HashSet<String>) {
        // Off, or tabs along the top (no sidebar to show them): no worker, nothing read, nothing kept.
        if !flare_settings::sidebar::git_on(&self.prefs) || !self.vertical() {
            if self.git.watch.is_some() || !self.git.snap.is_empty() {
                self.git = GitMarks::default();
            }
            return;
        }
        let ticks = ticks_of(&self.prefs);
        let folders: HashMap<String, String> = self
            .model
            .state
            .tabs
            .iter()
            .filter(|t| t.remote.is_none())
            .filter_map(|t| {
                let shell = (!t.cwd.is_empty()).then_some(t.cwd.as_str());
                let f = link_folder(self.hub.agent_folder(&t.id), shell)?;
                local_folder(&f).then(|| (t.id.clone(), f))
            })
            .collect();
        let want = Want {
            folders: folders.values().cloned().collect::<BTreeSet<_>>(),
            github: ticks.wants_github(),
        };
        if self.git.watch.is_none() {
            let post = Arc::clone(&self.deps.post);
            self.git.watch = GitWatch::start(
                self.git_runner(),
                Arc::new(move |snap| post(UiMsg::Git(snap))),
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

        for r in rows.iter_mut().filter(|r| !r.settings) {
            let Some(g) = folders.get(&r.id).and_then(|f| self.git.snap.get(f)) else {
                continue;
            };
            r.git = marks_for(g.local.as_ref(), g.pr.as_ref(), ticks);
            // The row's tooltip names the branch and what the marks say, one line (owner spec 2026-12-12).
            if !r.git.tip.is_empty() {
                let mut tip = if r.tip.is_empty() {
                    r.label.clone()
                } else {
                    r.tip.clone()
                };
                tip.push('\n');
                tip.push_str(&r.git.tip);
                r.tip = tip;
            }
        }
    }

    /// The worker read something new.
    pub(super) fn git_msg(&mut self, snap: Snapshot) {
        if self.git.watch.is_none() {
            return;
        }
        self.git.snap = snap;
        self.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_marks::{LocalGit, PrInfo, PrState};
    use crate::git_watch::FolderGit;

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
                state: PrState::Open,
                draft: false,
                ci_failed: false,
            }),
        };
        let m = marks_for(g.local.as_ref(), g.pr.as_ref(), Ticks::ALL);
        assert_eq!(m.tip, "feat/x: 2 to push, PR #386");
    }
}
