//! The Changes panel's git sources ("Not committed", "This branch"): when git is read, and by whom. `git_review` does
//! the reading and `ConvoCtl` keeps the answers.
//!
//! A read starts when a git source begins to show in front (the panel opens, the tab comes to front, the source is
//! picked), when its source is pressed again, and when a turn ends in the tab in front. No timer and no watch; a closed
//! panel and a tab behind read nothing. Each read is a thread of its own, one at a time per tab: what is asked meanwhile
//! becomes one more read. Only local tabs: a remote tab's files are not here. Only a person picks a source (rule 188).
//!
//! Here too: when a diff whose panel changed its width is wrapped again (once, after the last step), and the person's
//! notes on the changes (`review_notes`): the lines they are on, added, removed, and typed at the agent's prompt, never
//! submitted.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use flare_agent::kinds::{AgentKind, DetectedAgent};
use flare_term::prompt_keys::{BoxScreen, agent_prompt, read_prompt};

use super::{AppCtl, UiMsg, WRAP_SETTLE_MS, link_folder};
use crate::AppWindow;
use crate::ask_agent::{NOTE_PROMPT_NOT_EMPTY, NOTE_PROMPT_UNREAD};
use crate::convo_ctl::{ConvoMsg, ConvoMsgBox, GitAnswer, GitAsk, Source};
use crate::git_review::{READ_TIMEOUT, read_file, read_list};
use crate::git_watch::Runner;

/// The timer that waits for the panel's width to hold still (`timer_registry`).
const WRAP_TIMER: &str = "panel.diff-wrap";

/// What a read is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    /// The list, and the picked file with it.
    All,
    /// The file just picked, against the list that is there.
    File,
}

/// What the window keeps of the git reads.
#[derive(Default)]
pub struct Review {
    /// The tab whose git source is on show, and that source.
    front: Option<(String, Source)>,
    /// The tabs at work at the last refresh: one that left is a turn that ended.
    working: HashSet<String>,
    /// The tabs with a read under way.
    busy: HashSet<String>,
    /// What was asked while a read was under way.
    waiting: HashMap<String, Read>,
    #[cfg(test)]
    runner: Option<Arc<dyn Runner>>,
}

/// BLOCKING. Runs on the read's own thread. The list and the picked file share one time limit: the tab reads nothing else
/// meanwhile.
fn answer(runner: &dyn Runner, folder: &str, ask: GitAsk, what: Read) -> GitAnswer {
    let end = Instant::now() + READ_TIMEOUT;
    let (list, fresh) = match (what, ask.list) {
        (Read::File, Some(list)) => (Some(list), None),
        _ => {
            let read = read_list(runner, folder, ask.source, end).map(Arc::new);
            (read.as_ref().ok().cloned(), Some(read))
        }
    };
    let file = list.zip(ask.picked).and_then(|(list, path)| {
        let there = list.files.iter().any(|f| f.path == path);
        there.then(|| {
            let diff = read_file(runner, &list, &path, end);
            (path, diff)
        })
    });
    GitAnswer { list: fresh, file }
}

/// Why notes may not be typed at the prompt on `screen`, if they may not: they would join a draft, or run as a command of
/// the mode the prompt is in (`!` is a shell). A box that cannot be read is never taken for an empty one.
pub(super) fn prompt_refusal(kind: AgentKind, screen: &BoxScreen) -> Option<&'static str> {
    let Ok(t) = read_prompt(agent_prompt(kind), screen) else {
        return Some(NOTE_PROMPT_UNREAD);
    };
    // Claude's other modes have marks of their own, which the reader does not name.
    let mode = screen
        .lines
        .iter()
        .find(|l| l.row == t.rows.0)
        .and_then(|l| l.cells.first())
        .is_some_and(|c| matches!(c.c, '#' | '&'));
    let empty = t.is_empty() && !t.shell && !t.scrolled() && !mode;
    (!empty).then_some(NOTE_PROMPT_NOT_EMPTY)
}

impl AppCtl {
    /// Whether the tab runs on this computer, so git can be read for it.
    pub(super) fn review_local(&self, tab: &str) -> bool {
        self.is_shell_tab(tab) && self.model.remote_of(tab).is_none()
    }

    /// Gives the reads a git of the test's own.
    #[cfg(test)]
    pub(crate) fn set_review_runner(&mut self, runner: Arc<dyn Runner>) {
        self.review.runner = Some(runner);
    }

    /// The git marks' runner: none in the app's own tests (unless one was given) and under `--e2e`.
    fn review_runner(&self) -> Arc<dyn Runner> {
        #[cfg(test)]
        {
            if let Some(r) = &self.review.runner {
                return Arc::clone(r);
            }
        }
        self.git_runner()
    }

    /// A segment of the header's switch was pressed. The one on show reads again.
    pub(super) fn review_source_picked(&mut self, i: i32) {
        let (Some(source), Some(tab)) = (Source::of_index(i), self.front_id()) else {
            return;
        };
        if !self.review_local(&tab) || self.panels.open_convo_kind(&tab).is_none() {
            return;
        }
        if self.convo.set_source(&tab, source) {
            // The refresh sees a source that begins to show, and reads it.
            self.refresh();
        } else {
            self.review_read(&tab, Read::All);
        }
    }

    /// The window is about to show the Changes panel of `front` (None: of no tab). Reads when a git source begins to
    /// show.
    pub(super) fn review_shown(&mut self, app: &AppWindow, front: Option<&str>) {
        let local = front.filter(|t| self.review_local(t));
        app.set_panel_convo_sources(local.is_some());
        let now = local
            .map(|t| (t.to_string(), self.convo.source(t)))
            .filter(|(_, s)| *s != Source::Session);
        if self.review.front == now {
            return;
        }
        self.review.front.clone_from(&now);
        if let Some((tab, _)) = now {
            self.review_read(&tab, Read::All);
        }
    }

    /// A turn that ended in the tab on show may have changed files.
    pub(super) fn review_turns(&mut self, working: &HashSet<String>) {
        let front = self.front_id();
        let ended = self
            .review
            .front
            .as_ref()
            .map(|(t, _)| t.clone())
            .filter(|t| front.as_ref() == Some(t))
            .filter(|t| self.review.working.contains(t) && !working.contains(t));
        self.review.working.clone_from(working);
        if let Some(tab) = ended {
            self.review_read(&tab, Read::All);
        }
    }

    /// A file was picked in the list (or the list again).
    pub(super) fn review_picked(&mut self, tab: &str) {
        if self.convo.selected(tab).is_some() {
            self.review_read(tab, Read::File);
        }
    }

    /// Reads the git source on show in `tab`, or after the read under way. A tab that shows none reads nothing.
    fn review_read(&mut self, tab: &str, what: Read) {
        if self.review.front.as_ref().is_none_or(|(t, _)| t != tab) {
            return;
        }
        if self.review.busy.contains(tab) {
            let next = self.review.waiting.entry(tab.to_string()).or_insert(what);
            if what == Read::All {
                *next = Read::All;
            }
            return;
        }
        let Some(ask) = self.convo.git_ask(tab) else {
            return;
        };
        let shell = self
            .shell_tabs()
            .into_iter()
            .find(|t| t.0 == tab)
            .map(|t| t.1)
            .filter(|cwd| !cwd.is_empty());
        let folder = link_folder(self.hub.agent_folder(tab), shell.as_deref()).unwrap_or_default();
        let runner = self.review_runner();
        let post = Arc::clone(&self.deps.post);
        let id = tab.to_string();
        let spawned = std::thread::Builder::new()
            .name("flare-review-git".into())
            .spawn(move || {
                let generation = ask.generation;
                let answer = answer(&*runner, &folder, ask, what);
                post(UiMsg::Convo(ConvoMsgBox(ConvoMsg::Git {
                    tab: id,
                    generation,
                    answer,
                })));
            });
        match spawned {
            Ok(_) => {
                self.review.busy.insert(tab.to_string());
            }
            Err(e) => log::warn!("could not start the git read: {e}"),
        }
    }

    /// A read ended: what it brought is kept while it still counts, and what was asked meanwhile is read now.
    pub(super) fn review_answer(&mut self, tab: &str, generation: u64, answer: GitAnswer) {
        self.review.busy.remove(tab);
        let next = self.review.waiting.remove(tab);
        let news = self.convo.on_git(tab, generation, answer);
        if let Some(what) = next {
            self.review_read(tab, what);
        }
        if news && self.front_id().as_deref() == Some(tab) {
            self.refresh();
        }
    }

    // ---- wrapping a diff to the panel's width ----

    /// The diff view holds another number of columns now (a step of the splitter or of a window edge): the rows are made
    /// again once, a moment after the last step.
    pub(super) fn diff_wrap_moved(&mut self) {
        let Some(app) = self.app() else { return };
        if self.convo.wrap_due(&app) {
            self.diff_wrap_later(&app);
        }
    }

    /// The same for a width that settled without a step the window told of: the splitter let go after a rest, the end of
    /// the sidebar's slide. A refresh while the width still moves starts nothing new.
    pub(super) fn diff_wrap_follow(&self, app: &AppWindow) {
        if self.convo.wrap_due(app) && !crate::timer_registry::running(WRAP_TIMER) {
            self.diff_wrap_later(app);
        }
    }

    fn diff_wrap_later(&self, app: &AppWindow) {
        // A held splitter and the sidebar's slide end in a refresh, which comes back here.
        if app.get_panel_splitting() || app.get_sidebar_sliding() {
            return;
        }
        let weak = self.me.clone();
        crate::timer_registry::set(WRAP_TIMER, WRAP_SETTLE_MS, false, move || {
            if let Some(rc) = weak.upgrade()
                && let Ok(mut c) = rc.try_borrow_mut()
                && let Some(app) = c.app()
                && !app.get_panel_splitting()
                && !app.get_sidebar_sliding()
            {
                c.convo.wrap_again(&app);
            }
        });
    }
}

/// The person's notes on the changes. Only the panel's own controls call these (rule 188), and only for the tab in front.
impl AppCtl {
    /// The tab in front when it can have notes: a local one.
    fn review_tab(&self) -> Option<String> {
        self.front_id().filter(|t| self.review_local(t))
    }

    /// The left button went down on the row `line` of the diff on show (below 0: under the last one), with Shift or not.
    pub(super) fn review_line_down(&mut self, line: i32, shift: bool) {
        if let Some(tab) = self.review_tab() {
            self.convo
                .pick_line(&tab, usize::try_from(line).ok(), shift);
            self.review_show_selection(&tab);
        }
    }

    /// It moved to the row `line` while held.
    pub(super) fn review_line_move(&mut self, line: i32) {
        if let Some(tab) = self.review_tab()
            && let Ok(line) = usize::try_from(line)
        {
            self.convo.drag_line(&tab, line);
            self.review_show_selection(&tab);
        }
    }

    /// The keys of the panel in a diff: 0 selects the first line in view, 1 goes to the next line and -1 to the one before,
    /// with Shift or not. The line comes into view.
    pub(super) fn review_line_step(&mut self, by: i32, shift: bool) {
        let (Some(tab), Some(app)) = (self.review_tab(), self.app()) else {
            return;
        };
        if by == 0 {
            self.convo.mark_line(&app, &tab);
        } else {
            self.convo.step_line(&tab, by < 0, shift);
        }
        self.review_show_selection(&tab);
        self.convo.reveal_selection(&app, &tab);
    }

    /// Not a refresh: a drag comes here for every step of the pointer.
    fn review_show_selection(&self, tab: &str) {
        if let Some(app) = self.app() {
            self.convo.show_selection(&app, tab);
        }
    }

    /// The person typed in the note field.
    pub(super) fn review_draft_edited(&mut self, text: &str) {
        let Some(tab) = self.review_tab() else { return };
        // The panel has the keys now, also when no press gave them to it: they go to the terminal when it closes.
        self.panel_focus_seen = true;
        if let Some(kept) = self.convo.set_draft(&tab, text)
            && let Some(app) = self.app()
        {
            app.set_panel_convo_note_draft(kept.into());
        }
    }

    /// "Add note": the field's words on the selected lines.
    pub(super) fn review_note_written(&mut self, text: &str) {
        if let Some(tab) = self.review_tab()
            && let Some((a, b)) = self.convo.selection(&tab)
        {
            self.review_note_add(a, b, text);
        }
    }

    /// Keeps a note on the rows `a` to `b` of the diff on show (`ConvoDiffRow.line`). False when it was refused, with the
    /// reason over the terminal: what the person wrote then stays in the field, and the lines stay selected.
    pub(super) fn review_note_add(&mut self, a: usize, b: usize, text: &str) -> bool {
        let Some(tab) = self.review_tab() else {
            return false;
        };
        match self.convo.add_note(&tab, a, b, text) {
            Ok(()) => {
                self.convo.note_written(&tab);
                self.refresh();
                true
            }
            Err(why) => {
                self.ask_note(why);
                false
            }
        }
    }

    /// The remove button of the note at place `i`.
    pub(super) fn review_note_remove(&mut self, i: usize) {
        if let Some(tab) = self.front_id()
            && self.convo.remove_note(&tab, i)
        {
            self.refresh();
        }
    }

    /// "Send to agent": every note of the tab in front, as one text at its agent's empty prompt. It is never submitted
    /// (`deliver_ask`). The notes go once they are typed; refused, they stay.
    pub(super) fn review_send(&mut self) {
        let Some(tab) = self.review_tab() else {
            return;
        };
        let Some(text) = self.convo.notes_text(&tab) else {
            return;
        };
        // A question first: it stands in the prompt box's place.
        let why = self
            .ask_refusal(&tab)
            .or_else(|| self.review_prompt_refusal(&tab));
        // A chat has no prompt to read: it says itself whether it takes them.
        if let Some(why) = why.filter(|_| !self.is_chat(&tab)) {
            self.ask_note(why);
            return;
        }
        if self.deliver_ask(&tab, &text) {
            self.convo.clear_notes(&tab);
            self.refresh();
        }
    }

    /// Why the prompt of the tab's agent takes no notes now, as read from its screen.
    fn review_prompt_refusal(&self, tab: &str) -> Option<&'static str> {
        let kind = self.hub.agent_kind(tab).and_then(DetectedAgent::resumable);
        let (Some(kind), Some(h)) = (kind, self.handle_of(tab)) else {
            return Some(NOTE_PROMPT_UNREAD);
        };
        // An old prompt box can still stand above a dialog of Claude's, and Flare itself may be typing there (rule 1800).
        if self.claude_asks_on_screen(tab) {
            return Some(NOTE_PROMPT_UNREAD);
        }
        prompt_refusal(kind, &h.with_emu_quiet(|e| e.prompt_screen()))
    }
}
