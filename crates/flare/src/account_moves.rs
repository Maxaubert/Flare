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
    /// What the new shell resumes: a session id, or `CLAUDE_NEW` for a Claude in which nothing was sent (rule 1608).
    pub session: String,
}

/// The moves under way, one a tab.
#[derive(Debug, Default)]
pub struct Moves {
    moves: BTreeMap<String, Move>,
    /// Tabs whose slow exit has finished: ready to start again (taken by [`Moves::take_ready`]).
    ready: Vec<Respawn>,
    /// The last reason noted for each tab since the last switch (rule 1584): the same one is noted once.
    said: BTreeMap<String, Why>,
    /// The notes for the log, taken by [`Moves::take_notes`].
    notes: Vec<(String, Why)>,
}

/// Why a tab's move waits, or why it has none (rule 1584): one fixed word each for the log, never a word of the screen,
/// a session's name or an email.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The target account is not signed in.
    NotSignedIn,
    /// The target account's conversations are not linked yet.
    NotLinked,
    /// Claude works.
    Busy,
    Question,
    /// An End the person asked for is under way.
    Ending,
    /// A Remote Control tick or untick is under way (rule 1799).
    RemoteControl,
    /// The shell's prompt is in front, not Claude.
    AtPrompt,
    TextInBox,
    /// No prompt box was found on the screen.
    BoxNotRead,
    /// "/exit" went to Claude and the shell has not shown its prompt yet.
    ShellNotBack,
    /// No move, and which fact says so.
    NotLocal,
    NoClaude,
    NoSession,
    NoShell,
    ShellCannotResume,
    SameAccount,
}

impl Why {
    /// The word in the log.
    pub fn word(self) -> &'static str {
        match self {
            Why::NotSignedIn => "target-not-signed-in",
            Why::NotLinked => "links-not-done",
            Why::Busy => "busy",
            Why::Question => "question",
            Why::Ending => "end-under-way",
            Why::RemoteControl => "remote-control-under-way",
            Why::AtPrompt => "shell-at-prompt",
            Why::TextInBox => "text-in-box",
            Why::BoxNotRead => "box-not-read",
            Why::ShellNotBack => "shell-not-back",
            Why::NotLocal => "not-movable:not-local",
            Why::NoClaude => "not-movable:no-claude",
            Why::NoSession => "not-movable:no-session",
            Why::NoShell => "not-movable:shell-not-known",
            Why::ShellCannotResume => "not-movable:shell-cannot-resume",
            Why::SameAccount => "not-movable:same-account",
        }
    }
}

/// A tab a switch may move: a local shell tab whose Claude runs with a known session, in a shell whose new start can
/// resume it (pwsh, Windows PowerShell, cmd, the macOS shells). A Claude in WSL or a shell Flare cannot resume in is
/// never ended: its new shell would come back without the conversation.
/// `Err` names the fact that says no.
fn movable(f: &TabFacts) -> Result<(), Why> {
    if !f.local {
        return Err(Why::NotLocal);
    }
    if !f.claude {
        return Err(Why::NoClaude);
    }
    if f.session.is_none() {
        return Err(Why::NoSession);
    }
    let Some(s) = f.shell.as_deref() else {
        return Err(Why::NoShell);
    };
    if flare_shells::resume::typed_start_line_prior(s, None, None).is_none() {
        return Err(Why::ShellCannotResume);
    }
    Ok(())
}

/// Idle with an empty box: the runner's "/exit" can be typed now. `Err` says what it waits for.
fn at_rest(f: &TabFacts) -> Result<(), Why> {
    if f.held {
        return Err(Why::Ending);
    }
    if f.rc_job {
        return Err(Why::RemoteControl);
    }
    if f.question {
        return Err(Why::Question);
    }
    if f.busy {
        return Err(Why::Busy);
    }
    if f.at_prompt {
        return Err(Why::AtPrompt);
    }
    match f.prompt_box.as_deref() {
        Some("") => Ok(()),
        Some(_) => Err(Why::TextInBox),
        None if f.account_dialog => Ok(()),
        None => Err(Why::BoxNotRead),
    }
}

impl Moves {
    /// Notes why `tab` waits or has no move, once per change of the reason.
    fn note(&mut self, tab: &str, why: Why) {
        if self.said.insert(tab.to_string(), why) != Some(why) {
            self.notes.push((tab.to_string(), why));
        }
    }

    /// The reasons noted since the last take, for the log (rule 1584).
    pub fn take_notes(&mut self) -> Vec<(String, Why)> {
        std::mem::take(&mut self.notes)
    }

    /// Claude's account in use became `to` (rule 1544). `tabs` are every tab's facts with the account id each runs
    /// under now. Each movable tab under another account is to move there (a move already waiting takes the new
    /// target: the latest choice wins); a tab already under `to` has its waiting move cancelled. A tab whose "/exit" is
    /// under way keeps going and starts again under `to`.
    pub fn switch(&mut self, to: &str, tabs: &[(TabFacts, String)]) {
        // A new switch says each tab's reason again.
        self.said.clear();
        for (f, account) in tabs {
            if account == to {
                if f.claude {
                    self.note(&f.id, Why::SameAccount);
                }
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
            match movable(f) {
                Ok(()) => {
                    self.moves.insert(
                        f.id.clone(),
                        Move {
                            to: to.to_string(),
                            phase: Phase::Waiting,
                        },
                    );
                }
                Err(why) => self.note(&f.id, why),
            }
        }
    }

    /// A tab whose account is not listed any more is to move to `to`, the one in use (rule 1602): a Claude that was not
    /// running yet when the account was removed, or restored under one. Nothing is noted when it cannot move, and a move
    /// it has already stands.
    pub fn adopt(&mut self, to: &str, f: &TabFacts) {
        if movable(f).is_ok() && !self.moves.contains_key(&f.id) {
            self.moves.insert(
                f.id.clone(),
                Move {
                    to: to.to_string(),
                    phase: Phase::Waiting,
                },
            );
        }
    }

    /// Moves every waiting tab on with its facts now. A tab that is gone, no longer local, whose Claude left, or that
    /// already runs under its target drops its move. A tab whose target is ready (`blocked` says nothing) and that is
    /// at rest is handed to the runner (the returned tab ids); the rest keep waiting, each with its reason noted.
    pub fn step(
        &mut self,
        facts: &dyn Fn(&str) -> Option<(TabFacts, String)>,
        blocked: &dyn Fn(&str) -> Option<Why>,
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
                    Some(_) => self.note(&id, Why::ShellNotBack),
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
            let dropped = movable(&f)
                .err()
                .or((account == m.to).then_some(Why::SameAccount));
            if let Some(why) = dropped {
                self.moves.remove(&id);
                self.note(&id, why);
                continue;
            }
            if let Some(why) = blocked(&m.to).or_else(|| at_rest(&f).err()) {
                self.note(&id, why);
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
            // `Sent` and `Dropped` are a compact's outcomes (rules 1531, 1722) and never come here; were they to, the move
            // waits again.
            Outcome::KeptDraft
            | Outcome::NoPrompt
            | Outcome::GaveUp
            | Outcome::Sent
            | Outcome::NotTyped
            | Outcome::Dropped => {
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

    /// Tab `tab` has a move.
    pub fn has(&self, tab: &str) -> bool {
        self.moves.contains_key(tab) || self.ready.iter().any(|r| r.tab == tab)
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

    /// Rule 1584: a waiting move says why, once per change of the reason; a Claude tab a switch leaves alone says which
    /// fact did it; a new switch says it again.
    #[test]
    fn a_waiting_move_says_why_once_per_change() {
        let mut m = Moves::default();
        let mut fresh = claude("f");
        fresh.session = None;
        let mut wsl = claude("w");
        wsl.shell = Some("wsl-Arch".into());
        let tabs = [
            with(claude("a"), DEF),
            with(fresh, DEF),
            with(wsl, DEF),
            with(claude("s"), WORK),
        ];
        m.switch(WORK, &tabs);
        let words = |m: &mut Moves| -> Vec<(String, &'static str)> {
            m.take_notes()
                .into_iter()
                .map(|(t, w)| (t, w.word()))
                .collect()
        };
        assert_eq!(
            words(&mut m),
            [
                ("f".to_string(), "not-movable:no-session"),
                ("w".to_string(), "not-movable:shell-cannot-resume"),
                ("s".to_string(), "not-movable:same-account"),
            ]
        );
        let mut busy = claude("a");
        busy.busy = true;
        let mut asks = busy.clone();
        asks.question = true;
        let mut held = claude("a");
        held.held = true;
        let mut text = claude("a");
        text.prompt_box = Some("half a thought".into());
        let mut no_box = claude("a");
        no_box.prompt_box = None;
        let mut shell = claude("a");
        shell.at_prompt = true;
        for (f, block, want) in [
            (claude("a"), Some(Why::NotSignedIn), "target-not-signed-in"),
            (claude("a"), Some(Why::NotLinked), "links-not-done"),
            (busy, None, "busy"),
            (asks, None, "question"),
            (held, None, "end-under-way"),
            (text, None, "text-in-box"),
            (no_box, None, "box-not-read"),
            (shell, None, "shell-at-prompt"),
        ] {
            for again in [false, true] {
                let end = m.step(&|_| Some(with(f.clone(), DEF)), &|_| block);
                assert!(end.is_empty(), "{want}");
                let said = words(&mut m);
                if again {
                    assert!(said.is_empty(), "{want} is said once");
                } else {
                    assert_eq!(said, [("a".to_string(), want)]);
                }
            }
        }
        let mut gone = claude("a");
        gone.claude = false;
        m.step(&|_| Some(with(gone.clone(), DEF)), &|_| None);
        assert_eq!(
            words(&mut m),
            [("a".to_string(), "not-movable:no-claude")],
            "a dropped move says why too"
        );
        assert!(!m.active());
    }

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
        let end = m.step(&|id| tabs.iter().find(|t| t.0.id == id).cloned(), &|_| None);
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
        assert!(m.step(&facts, &|_| None).is_empty());
        assert_eq!(m.pending().len(), 3);
        let now = [
            with(claude("a"), DEF),
            with(claude("b"), DEF),
            with(claude("c"), DEF),
        ];
        let facts = |id: &str| now.iter().find(|t| t.0.id == id).cloned();
        assert_eq!(m.step(&facts, &|_| None).len(), 3);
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
        assert!(m.step(&facts, &|_| Some(Why::NotSignedIn)).is_empty());
        assert!(m.active());
        assert_eq!(
            m.step(&facts, &|to| (to != WORK).then_some(Why::NotSignedIn)),
            vec!["a".to_string()]
        );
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
        assert_eq!(m.step(&facts, &|_| None).len(), 3);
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
                None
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
        assert_eq!(m.step(&facts, &|_| None).len(), 1);
        assert_eq!(m.ended("a", &Outcome::NotBack), None);
        // Claude is still on its way out: nothing yet.
        let mut leaving = claude("a");
        leaving.prompt_box = None;
        let now = [with(leaving, DEF)];
        assert!(
            m.step(&|id| now.iter().find(|t| t.0.id == id).cloned(), &|_| None)
                .is_empty()
        );
        assert!(m.take_ready().is_empty());
        m.switch(SIDE, &now);
        let mut back = claude("a");
        back.at_prompt = true;
        let now = [with(back, DEF)];
        assert!(
            m.step(&|id| now.iter().find(|t| t.0.id == id).cloned(), &|_| None)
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
        assert_eq!(m.step(&facts, &|_| None).len(), 2);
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
        assert_eq!(m.step(&facts, &|_| None).len(), 1);
        m.switch(SIDE, &tabs);
        assert_eq!(
            m.ended("a", &Outcome::Done).map(|r| r.to),
            Some(SIDE.to_string())
        );
    }

    /// A tab sitting on Claude's account-mismatch dialog is not trapped on `BoxNotRead`: switching accounts hands it to
    /// the runner (`n` to exit) and respawns it under the new account.
    #[test]
    fn a_tab_on_the_account_mismatch_dialog_moves_on_switch() {
        let mut m = Moves::default();
        let mut stuck = claude("a");
        stuck.prompt_box = None;
        stuck.account_dialog = true;
        let tabs = [with(stuck, WORK)];
        m.switch(DEF, &tabs);
        let facts = |id: &str| tabs.iter().find(|t| t.0.id == id).cloned();
        assert_eq!(m.step(&facts, &|_| None), vec!["a".to_string()]);
        assert_eq!(
            m.ended("a", &Outcome::Done),
            Some(Respawn {
                tab: "a".into(),
                to: DEF.into(),
                session: SID.into(),
            })
        );
    }
}
