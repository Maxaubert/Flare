//! Open Claude tabs follow the account in use (rule 1544; Max, 2026-12-13: "i want old tabs to update to the new
//! account, i usually wanna use it when my weekly usage is up").
//!
//! When the quick view switches Claude's account, every local tab whose Claude has a known session is to move: its
//! Claude is ended the safe way (the "Claude sessions" runner's "/exit", typed only while Claude is idle with an empty
//! prompt box), and the tab gets a new shell under the new account that resumes the same session. A busy tab (a turn,
//! a question, text in the box) is never interrupted: it waits, pending, and moves the moment it is idle with an empty
//! box. The latest switch wins; a switch back to the account a tab already has cancels its move.
//!
//! Pure: the window hands in each tab's facts and its account, and carries out what [`Moves`] answers.

use std::collections::BTreeMap;

use crate::claude_sessions::{Outcome, TabFacts};

/// Where one tab is on its way.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    /// Waits for the target account to be signed in, and for Claude to be idle with an empty box.
    Waiting,
    /// Handed to the runner: "/exit" is under way. The session and folder are the ones the move resumes.
    Ending { session: String },
    /// "/exit" and its Enter went to Claude, but the shell was slow to come back: the tab starts again the moment its
    /// shell shows its prompt (the conversation is never left behind at a bare shell).
    Left { session: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Move {
    /// The account id the tab moves to (`default` for the default account).
    to: String,
    phase: Phase,
}

/// A tab ready to start again under its new account: its Claude has ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Respawn {
    pub tab: String,
    /// The account id (`default` for the default account).
    pub to: String,
    /// The session the new shell resumes.
    pub session: String,
}

/// The moves under way, one a tab.
#[derive(Debug, Default)]
pub struct Moves {
    moves: BTreeMap<String, Move>,
    /// Tabs whose slow exit has finished: ready to start again (taken by [`Moves::take_ready`]).
    ready: Vec<Respawn>,
}

/// A tab a switch may move: a local shell tab whose Claude runs with a known session, in a shell whose new start can
/// resume it (pwsh, Windows PowerShell, cmd, the macOS shells). A Claude in WSL or a shell Flare cannot resume in is
/// never ended: its new shell would come back without the conversation.
fn movable(f: &TabFacts) -> bool {
    f.local
        && f.claude
        && f.session.is_some()
        && f.shell
            .as_deref()
            .is_some_and(|s| flare_shells::resume::typed_start_line_prior(s, None, None).is_some())
}

/// Idle with an empty box: the runner's "/exit" can be typed now.
fn at_rest(f: &TabFacts) -> bool {
    !f.busy && !f.at_prompt && f.prompt_box.as_deref() == Some("")
}

impl Moves {
    /// Claude's account in use became `to` (rule 1544). `tabs` are every tab's facts with the account id each runs
    /// under now. Each movable tab under another account is to move there (a move already waiting takes the new
    /// target: the latest choice wins); a tab already under `to` has its waiting move cancelled. A tab whose "/exit" is
    /// under way keeps going and starts again under `to`.
    pub fn switch(&mut self, to: &str, tabs: &[(TabFacts, String)]) {
        for (f, account) in tabs {
            if account == to {
                if self
                    .moves
                    .get(&f.id)
                    .is_some_and(|m| m.phase == Phase::Waiting)
                {
                    self.moves.remove(&f.id);
                } else if let Some(m) = self.moves.get_mut(&f.id) {
                    m.to = to.to_string();
                }
                continue;
            }
            if let Some(m) = self.moves.get_mut(&f.id) {
                m.to = to.to_string();
                continue;
            }
            if movable(f) {
                self.moves.insert(
                    f.id.clone(),
                    Move {
                        to: to.to_string(),
                        phase: Phase::Waiting,
                    },
                );
            }
        }
    }

    /// Moves every waiting tab on with its facts now. A tab that is gone, no longer local, whose Claude left, or that
    /// already runs under its target drops its move. A tab whose target is `ready` and that is at rest is handed to
    /// the runner (the returned tab ids); the rest keep waiting.
    pub fn step(
        &mut self,
        facts: &dyn Fn(&str) -> Option<(TabFacts, String)>,
        ready: &dyn Fn(&str) -> bool,
    ) -> Vec<String> {
        let mut end = Vec::new();
        let ids: Vec<String> = self.moves.keys().cloned().collect();
        for id in ids {
            let Some(m) = self.moves.get(&id).cloned() else {
                continue;
            };
            if let Phase::Left { session } = &m.phase {
                match facts(&id).filter(|(f, _)| f.local) {
                    None => {
                        self.moves.remove(&id);
                    }
                    // The shell showed its prompt after the Enter: Claude has gone at last (the runner's own test).
                    Some((f, _)) if f.at_prompt => {
                        self.moves.remove(&id);
                        self.ready.push(Respawn {
                            tab: id.clone(),
                            to: m.to.clone(),
                            session: session.clone(),
                        });
                    }
                    Some(_) => {}
                }
                continue;
            }
            if m.phase != Phase::Waiting {
                continue;
            }
            let Some((f, account)) = facts(&id).filter(|(f, _)| f.local) else {
                self.moves.remove(&id);
                continue;
            };
            if !movable(&f) || account == m.to {
                self.moves.remove(&id);
                continue;
            }
            if !ready(&m.to) || !at_rest(&f) {
                continue;
            }
            let Some(session) = f.session.clone() else {
                continue;
            };
            self.moves.insert(
                id.clone(),
                Move {
                    to: m.to,
                    phase: Phase::Ending { session },
                },
            );
            end.push(id);
        }
        end
    }

    /// The runner let a tab go. A moving tab whose Claude ended starts again (the answer); one the runner left
    /// alone (a draft typed meanwhile, a question, no box) waits again; one that is gone drops its move. A tab the
    /// runner ended for another reason (the menu's End) while its move only waited is not started again: the move is
    /// dropped once its facts show no Claude.
    pub fn ended(&mut self, tab: &str, why: &Outcome) -> Option<Respawn> {
        let m = self.moves.get(tab)?.clone();
        let Phase::Ending { session } = m.phase else {
            return None;
        };
        match why {
            Outcome::Done => {
                self.moves.remove(tab);
                Some(Respawn {
                    tab: tab.to_string(),
                    to: m.to,
                    session,
                })
            }
            Outcome::Gone => {
                self.moves.remove(tab);
                None
            }
            // The Enter went to Claude: the move is committed, and goes on once the shell is back.
            Outcome::NotBack => {
                self.moves.insert(
                    tab.to_string(),
                    Move {
                        to: m.to,
                        phase: Phase::Left { session },
                    },
                );
                None
            }
            // `Sent` is a compact's outcome (rule 1531) and never comes here; were it to, the move waits again.
            Outcome::KeptDraft | Outcome::NoPrompt | Outcome::GaveUp | Outcome::Sent => {
                self.moves.insert(
                    tab.to_string(),
                    Move {
                        to: m.to,
                        phase: Phase::Waiting,
                    },
                );
                None
            }
        }
    }

    /// The tabs whose slow exit finished in the last [`Moves::step`]: each starts again under its account.
    pub fn take_ready(&mut self) -> Vec<Respawn> {
        std::mem::take(&mut self.ready)
    }

    /// The person ended these tabs' Claude themselves (the "Claude sessions" menu's End): their moves are dropped, so
    /// nothing starts again once Claude has ended.
    pub fn cancel(&mut self, tabs: &[String]) {
        for t in tabs {
            self.moves.remove(t);
        }
    }

    /// Moves are waiting or under way.
    pub fn active(&self) -> bool {
        !self.moves.is_empty() || !self.ready.is_empty()
    }

    /// The tabs with a move, and the account each goes to (the tests read it).
    #[cfg(test)]
    pub fn pending(&self) -> Vec<(String, String)> {
        self.moves
            .iter()
            .map(|(k, m)| (k.clone(), m.to.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SID: &str = "5a1d0c2e-1111-4222-8333-94445555a666";
    const WORK: &str = "3fa9c2d1";
    const SIDE: &str = "5be0a7c4";
    const DEF: &str = "default";

    fn claude(id: &str) -> TabFacts {
        TabFacts {
            id: id.into(),
            local: true,
            polled: true,
            claude: true,
            prompt_box: Some(String::new()),
            shell: Some("pwsh".into()),
            session: Some(SID.into()),
            ..TabFacts::default()
        }
    }

    fn with(f: TabFacts, account: &str) -> (TabFacts, String) {
        (f, account.to_string())
    }

    /// Rule 1544: an idle Claude with an empty box is handed to the runner at once; when it has ended, it starts
    /// again under the new account with the same session.
    #[test]
    fn an_idle_claude_moves_to_the_new_account_with_its_session() {
        let mut m = Moves::default();
        let tabs = [with(claude("a"), DEF)];
        m.switch(WORK, &tabs);
        let end = m.step(&|id| tabs.iter().find(|t| t.0.id == id).cloned(), &|_| true);
        assert_eq!(end, vec!["a".to_string()]);
        assert_eq!(
            m.ended("a", &Outcome::Done),
            Some(Respawn {
                tab: "a".into(),
                to: WORK.into(),
                session: SID.into(),
            })
        );
        assert!(!m.active());
    }

    /// Rule 1544: a busy tab (a turn, a question, text in the box, no box at all) is never interrupted: it waits and
    /// moves the moment it is idle with an empty box.
    #[test]
    fn a_busy_tab_waits_and_moves_once_idle() {
        let mut m = Moves::default();
        let mut busy = claude("a");
        busy.busy = true;
        let mut draft = claude("b");
        draft.prompt_box = Some("half a thought".into());
        let mut no_box = claude("c");
        no_box.prompt_box = None;
        let tabs = [with(busy, DEF), with(draft, DEF), with(no_box, DEF)];
        m.switch(WORK, &tabs);
        let facts = |id: &str| tabs.iter().find(|t| t.0.id == id).cloned();
        assert!(m.step(&facts, &|_| true).is_empty());
        assert_eq!(m.pending().len(), 3);
        let now = [
            with(claude("a"), DEF),
            with(claude("b"), DEF),
            with(claude("c"), DEF),
        ];
        let facts = |id: &str| now.iter().find(|t| t.0.id == id).cloned();
        assert_eq!(m.step(&facts, &|_| true).len(), 3);
    }

    /// Rule 1544: the latest switch wins, and a switch back to the account a tab has cancels its waiting move.
    #[test]
    fn the_latest_switch_wins_and_back_cancels() {
        let mut m = Moves::default();
        let mut busy = claude("a");
        busy.busy = true;
        let tabs = [with(busy.clone(), DEF)];
        m.switch(WORK, &tabs);
        m.switch(SIDE, &tabs);
        assert_eq!(m.pending(), vec![("a".to_string(), SIDE.to_string())]);
        m.switch(DEF, &tabs);
        assert!(m.pending().is_empty(), "back to its own account: no move");
        // A tab already under the new account never moves.
        let tabs = [with(claude("b"), WORK)];
        m.switch(WORK, &tabs);
        assert!(!m.active());
    }

    /// Rule 1544: plain shells, remote tabs, other AIs and a Claude with no known session are left alone.
    #[test]
    fn only_local_claude_tabs_with_a_session_move() {
        let mut m = Moves::default();
        let mut shell = claude("s");
        shell.claude = false;
        let mut remote = claude("r");
        remote.local = false;
        let mut codex = claude("x");
        codex.claude = false;
        codex.other_agent = true;
        let mut fresh = claude("f");
        fresh.session = None;
        m.switch(
            WORK,
            &[
                with(shell, DEF),
                with(remote, DEF),
                with(codex, DEF),
                with(fresh, DEF),
            ],
        );
        assert!(!m.active());
    }

    /// Rule 1544: a target that is not signed in holds every move back until it is.
    #[test]
    fn no_move_to_an_account_that_is_not_signed_in() {
        let mut m = Moves::default();
        let tabs = [with(claude("a"), DEF)];
        m.switch(WORK, &tabs);
        let facts = |id: &str| tabs.iter().find(|t| t.0.id == id).cloned();
        assert!(m.step(&facts, &|_| false).is_empty());
        assert!(m.active());
        assert_eq!(m.step(&facts, &|to| to == WORK), vec!["a".to_string()]);
    }

    /// Rule 1544: a tab the runner left alone waits again; one that closed, or whose Claude left, drops its move; a
    /// menu End of a tab whose move only waited starts nothing.
    #[test]
    fn the_runner_s_outcomes() {
        let mut m = Moves::default();
        let tabs = [
            with(claude("a"), DEF),
            with(claude("b"), DEF),
            with(claude("c"), DEF),
        ];
        m.switch(WORK, &tabs);
        let facts = |id: &str| tabs.iter().find(|t| t.0.id == id).cloned();
        assert_eq!(m.step(&facts, &|_| true).len(), 3);
        assert_eq!(m.ended("a", &Outcome::KeptDraft), None);
        assert_eq!(m.ended("b", &Outcome::Gone), None);
        assert_eq!(m.pending().len(), 2, "a waits again, b is gone");
        assert_eq!(m.ended("zz", &Outcome::Done), None);
        // A waiting move and a menu End: nothing starts, and the move drops once Claude is gone.
        let mut m = Moves::default();
        let mut busy = claude("a");
        busy.busy = true;
        m.switch(WORK, &[with(busy, DEF)]);
        assert_eq!(m.ended("a", &Outcome::Done), None);
        let mut gone = claude("a");
        gone.claude = false;
        let after = [with(gone, DEF)];
        assert!(
            m.step(&|id| after.iter().find(|t| t.0.id == id).cloned(), &|_| {
                true
            })
            .is_empty()
        );
        assert!(!m.active());
    }

    /// Rule 1545: once "/exit" and its Enter went to Claude, a slow exit never leaves the conversation behind at a
    /// bare shell: the tab starts again the moment its shell shows its prompt, under the latest pick.
    #[test]
    fn a_slow_exit_still_starts_again_once_the_shell_is_back() {
        let mut m = Moves::default();
        let tabs = [with(claude("a"), DEF)];
        m.switch(WORK, &tabs);
        let facts = |id: &str| tabs.iter().find(|t| t.0.id == id).cloned();
        assert_eq!(m.step(&facts, &|_| true).len(), 1);
        assert_eq!(m.ended("a", &Outcome::NotBack), None);
        // Claude is still on its way out: nothing yet.
        let mut leaving = claude("a");
        leaving.prompt_box = None;
        let now = [with(leaving, DEF)];
        assert!(
            m.step(&|id| now.iter().find(|t| t.0.id == id).cloned(), &|_| true)
                .is_empty()
        );
        assert!(m.take_ready().is_empty());
        m.switch(SIDE, &now);
        let mut back = claude("a");
        back.at_prompt = true;
        let now = [with(back, DEF)];
        assert!(
            m.step(&|id| now.iter().find(|t| t.0.id == id).cloned(), &|_| true)
                .is_empty()
        );
        assert_eq!(
            m.take_ready(),
            vec![Respawn {
                tab: "a".into(),
                to: SIDE.into(),
                session: SID.into(),
            }]
        );
        assert!(!m.active());
    }

    /// Rule 1545: a Claude in a shell whose new start cannot resume it (WSL, a shell not known) is never ended; and
    /// the person's own End drops a move, so nothing starts again after it.
    #[test]
    fn a_shell_that_cannot_resume_is_left_alone_and_an_end_cancels() {
        let mut m = Moves::default();
        let mut wsl = claude("w");
        wsl.shell = Some("wsl-Arch".into());
        let mut unknown = claude("u");
        unknown.shell = None;
        m.switch(WORK, &[with(wsl, DEF), with(unknown, DEF)]);
        assert!(!m.active());
        let tabs = [with(claude("a"), DEF), with(claude("b"), DEF)];
        m.switch(WORK, &tabs);
        let facts = |id: &str| tabs.iter().find(|t| t.0.id == id).cloned();
        assert_eq!(m.step(&facts, &|_| true).len(), 2);
        m.cancel(&["a".to_string()]);
        assert_eq!(
            m.ended("a", &Outcome::Done),
            None,
            "the person's End stands"
        );
        assert!(m.ended("b", &Outcome::Done).is_some());
    }

    /// Rule 1544: a switch while "/exit" is under way changes where the tab starts again (the latest wins), even
    /// back to the account it had.
    #[test]
    fn a_switch_during_the_exit_changes_the_target() {
        let mut m = Moves::default();
        let tabs = [with(claude("a"), DEF)];
        m.switch(WORK, &tabs);
        let facts = |id: &str| tabs.iter().find(|t| t.0.id == id).cloned();
        assert_eq!(m.step(&facts, &|_| true).len(), 1);
        m.switch(SIDE, &tabs);
        assert_eq!(
            m.ended("a", &Outcome::Done).map(|r| r.to),
            Some(SIDE.to_string())
        );
    }
}
