//! Attach (issue #66): the "Attach files" and "Attach folder" rows of the terminal menu open the system's picker,
//! and the paths picked go into the prompt of the tab that asked, through the step a file drop ends in
//! (`TermUi::send_files`): quoted, never followed by Enter, and copied to the host first on a remote tab.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use flare_agent::question::looks_like_question;
use flare_term::handle::TermHandle;
use flare_win::pick::PickWhat;

use super::{AppCtl, UiMsg};
use crate::agent_send::{CHAT_CANNOT, ChatSend, Typed};
use crate::ask_agent::NOTE_QUESTION_UP;
use crate::drop_flow::path_text;

/// Where the picker's answer goes, on whichever thread it comes. An empty list is a cancel.
pub type PathsAnswer = Arc<dyn Fn(Vec<PathBuf>) + Send + Sync>;
/// The system's picker: what to pick, the folder it starts in, and where its answer goes.
pub type PickAttach = Rc<dyn Fn(PickWhat, Option<PathBuf>, PathsAnswer)>;

/// The paths picked, in a `UiMsg` (which is `Debug`): it prints how many, never a path.
pub struct PickedPaths(pub Vec<PathBuf>);

impl std::fmt::Debug for PickedPaths {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} paths", self.0.len())
    }
}

impl AppCtl {
    /// Hands in the system's picker (the window); without one the two rows do nothing.
    pub fn set_pick_attach(&mut self, pick: PickAttach) {
        self.pick_attach = Some(pick);
    }

    /// Whether something in the tab could take a path for an answer or a part of its own words: an agent's question
    /// box, a Remote Control or account screen (rule 1798), or Flare itself typing there, a form's answer included
    /// (rule 1800). A tab with no agent is never held, whatever its screen says: Attach works in a plain shell too.
    fn attach_held(&self, tab: &str, h: &TermHandle) -> bool {
        self.hub.question_up(tab)
            || (self.hub.agent_here(tab)
                && (looks_like_question(&h.question_rows())
                    || self.claude_asks_on_screen(tab)
                    || self.flare_types_in(tab)
                    || self.form_not_running(tab).is_err()))
    }

    /// Opens the picker for `tab`, starting in the folder the tab shows. A remote tab's folder is on its host, so it
    /// is never looked up here: the picker then starts where the window says (the user's home). With a question up in the
    /// tab the picker stays closed and the note says why.
    pub(super) fn attach(&mut self, tab: &str, what: PickWhat) {
        let Some(handle) = self
            .handle_of(tab)
            .filter(|h| h.shell_id().is_some() && self.is_shell_tab(tab))
        else {
            return;
        };
        // A chat that cannot take files says so before the person picks some.
        if self.is_chat(tab) {
            if !self.chat_port.as_ref().is_some_and(|p| p.takes_files()) {
                self.ask_note(CHAT_CANNOT);
                return;
            }
        } else if self.attach_held(tab, &handle) {
            self.ask_note(NOTE_QUESTION_UP);
            return;
        }
        let Some(pick) = self.pick_attach.clone() else {
            log::info!("no attach picker in this run");
            return;
        };
        let dir = self
            .model
            .state
            .tabs
            .iter()
            .find(|t| t.id == tab && t.remote.is_none() && !t.cwd.is_empty())
            .map(|t| PathBuf::from(&t.cwd));
        let post = Arc::clone(&self.deps.post);
        let tab = tab.to_string();
        // It may run on a worker, or at once in here (a seam): it only posts.
        let answer: PathsAnswer = Arc::new(move |paths: Vec<PathBuf>| {
            if !paths.is_empty() {
                post(UiMsg::Attached {
                    tab: tab.clone(),
                    paths: PickedPaths(paths),
                });
            }
        });
        pick(what, dir, answer);
    }

    /// The paths picked for `tab`: into its prompt, in front or not. They are let go when that tab has gone or its
    /// shell has ended; no other tab ever gets them. The keys move only when the tab is the one in front.
    /// The answer comes long after the click, so a question that came up meanwhile refuses them, with the note.
    pub(super) fn attached(&mut self, tab: &str, paths: &[PathBuf]) {
        let remote = self
            .model
            .state
            .tabs
            .iter()
            .find(|t| t.id == tab)
            .map(|t| t.remote.is_some());
        let handle = self.handle_of(tab).filter(|h| h.shell_id().is_some());
        let (Some(remote), Some(handle)) = (remote, handle) else {
            log::info!("attach: the tab that asked is gone; nothing is typed");
            return;
        };
        let paths: Vec<String> = paths.iter().filter_map(|p| path_text(p)).collect();
        if self.to_chat_said(tab, ChatSend::Files(&paths)).is_some() {
            return;
        }
        if self.attach_held(tab, &handle) {
            self.ask_note(NOTE_QUESTION_UP);
            return;
        }
        let _ = self.send_to_agent(tab, None, Typed::Files { paths, remote });
        if self.model.active_shell().is_some_and(|t| t.id == tab) {
            self.keys_to_main();
            self.focus_terminal();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picked_path_never_reaches_the_debug_text() {
        let m = UiMsg::Attached {
            tab: "t1".into(),
            paths: PickedPaths(vec!["C:\\secret\\a.txt".into(), "C:\\secret\\b.txt".into()]),
        };
        let text = format!("{m:?}");
        assert!(text.contains("2 paths"), "{text}");
        assert!(!text.contains("secret"), "{text}");
    }
}
