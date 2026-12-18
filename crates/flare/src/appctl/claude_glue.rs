//! The session rows in the window (rules 1380 to 1382, 1720 to 1723): the tab menu's "Manage session" flyout, the
//! Flare mark's menu, the picks, the busy question in the dialog's turn, and the runner stepped on every drained batch
//! of terminal events and on the timer. The decisions are `crate::claude_sessions`'s; here the facts are read and its
//! acts are typed.

use flare_agent::kinds::DetectedAgent;
use flare_tabs::keymap::ChordId;
use flare_tabs::tabs::TabKind;
use flare_term::handle::SessionKey;

use super::{AppCtl, BAR_H};
use crate::claude_sessions::{
    Act, Outcome, Pick, Press, Runner, TabFacts, ask_words, busy_among, end_targets, mark_rows,
    tab_rows,
};
use crate::menus_ui::{MenuKind, MenuRowData};

/// Where the Flare mark's menu hangs: under the mark, its left edge 8 px in (rule 1721).
pub(crate) const MARK_MENU_X: f32 = 8.0;

/// The busy question on the dialog: the tabs it is about (the idle ones too).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClaudeAsk {
    pub(crate) tabs: Vec<String>,
}

impl AppCtl {
    /// What the rows know of one tab, read now.
    pub(crate) fn claude_facts(&self, id: &str) -> TabFacts {
        let tab = self.model.state.tabs.iter().find(|t| t.id == id);
        let shell_tab = tab.is_some_and(|t| t.kind == TabKind::Shell);
        let remote = tab.is_some_and(|t| t.remote.is_some()) || self.hub.is_remote(id);
        let local_tab = shell_tab && !remote;
        let handle = self.handle_of(id).filter(|h| h.shell_id().is_some());
        let (Some(h), true) = (handle, local_tab && !self.model.is_hidden(id)) else {
            return TabFacts {
                id: id.to_string(),
                shell_tab,
                remote,
                ..TabFacts::default()
            };
        };
        let here = self.hub.agent_here(id);
        let claude = here && self.hub.agent_kind(id) == Some(DetectedAgent::Claude);
        let armed = self.hub.armed_agent(id).is_some();
        // The screen is read for a Claude tab only, and its box only when Claude is not busy (this runs on every
        // drained batch of terminal output while a job waits).
        let busy = claude
            && (self.hub.working(id)
                || self.hub.question_up(id)
                || flare_agent::question::looks_like_question(&h.question_rows()));
        let prompt_box = (claude && !busy)
            .then(|| {
                flare_agent::question::prompt_text(
                    &h.typed_tail(flare_agent::indicator::SCREEN_TAIL_ROWS),
                )
            })
            .flatten();
        TabFacts {
            id: id.to_string(),
            local: true,
            polled: self.hub.polled(id),
            claude,
            other_agent: !claude && (here || armed),
            agent: self.hub.agent_kind(id).filter(|_| here && !claude),
            shell_tab,
            remote: false,
            busy,
            prompt_box,
            at_prompt: self.hub.at_prompt(id),
            shell: h.shell_id(),
            session: self.hub.last_claude_session(id).map(str::to_string),
            prompts: self.hub.prompts_seen(id),
        }
    }

    /// Every tab's facts, in strip order.
    pub(crate) fn claude_all_facts(&self) -> Vec<TabFacts> {
        self.model
            .state
            .tabs
            .iter()
            .map(|t| self.claude_facts(&t.id))
            .collect()
    }

    /// The "Manage session" row and its flyout for `tab`'s menu (rule 1720).
    pub(super) fn claude_menu_rows(&self, tab: &str, rows: &mut Vec<(MenuRowData, String)>) {
        let this = self.claude_facts(tab);
        let queued = self.claude_run.compact_queued(tab);
        rows.extend(tab_rows(Some(&this), queued, rows.len()));
    }

    /// The tabs "Close all sessions" closes: every tab of the strip (hidden sessions belong to other windows' openers).
    fn closable_tabs(&self) -> Vec<String> {
        self.model
            .state
            .tabs
            .iter()
            .filter(|t| !self.model.is_hidden(&t.id))
            .map(|t| t.id.clone())
            .collect()
    }

    /// The Flare mark was clicked (rule 1721): its menu opens under the mark, or closes when it is up.
    pub(crate) fn mark_clicked(&mut self) {
        if self
            .menu
            .as_ref()
            .is_some_and(|m| matches!(m.kind, MenuKind::Sessions))
        {
            self.close_menu();
            return;
        }
        self.close_overflow_quietly();
        let all = self.claude_all_facts();
        let rows = mark_rows(
            &all,
            &self.claude_run.queued_compacts(),
            self.closable_tabs().len(),
            self.key_label_of(ChordId::Settings),
        );
        self.show_menu(MenuKind::Sessions, rows, MARK_MENU_X, BAR_H);
    }

    /// A pick in a tab's menu or the mark's menu that is a session row: handled (true). `tab` is "" for the mark's.
    pub(super) fn claude_menu_picked(&mut self, tab: &str, path: &str) -> bool {
        let Some(pick) = Pick::of_path(path) else {
            return false;
        };
        self.session_pick(tab, pick);
        true
    }

    /// Runs a session pick: from a menu row, or (macOS, rule 1723) from the menu bar's Sessions menu, `tab` "".
    pub fn session_pick(&mut self, tab: &str, pick: Pick) {
        let all = self.claude_all_facts();
        match pick {
            Pick::CompactTab => {
                let one: Vec<TabFacts> = all.into_iter().filter(|t| t.id == tab).collect();
                self.claude_compact(&one);
            }
            Pick::CancelCompact => {
                self.claude_run.cancel_compact(tab);
                self.claude_note_done();
            }
            Pick::EndTab => {
                let ids: Vec<String> = all
                    .iter()
                    .filter(|t| t.id == tab && t.can_end())
                    .map(|t| t.id.clone())
                    .collect();
                self.claude_end(ids);
            }
            Pick::StartTab => {
                let one: Vec<TabFacts> = all.into_iter().filter(|t| t.id == tab).collect();
                let acts = Runner::start(&one);
                self.claude_acts(acts);
            }
            Pick::CompactAll => self.claude_compact(&all),
            Pick::EndAll => self.claude_end(end_targets(&all)),
            Pick::StartAll => {
                let acts = Runner::start(&all);
                self.claude_acts(acts);
            }
            Pick::CloseAll => self.close_all_sessions(),
            Pick::Settings => {
                // Opens Settings, or brings it in front; never closes it.
                let front = self.model.state.active_id.as_deref();
                let in_front = self
                    .model
                    .state
                    .tabs
                    .iter()
                    .any(|t| Some(t.id.as_str()) == front && t.kind == TabKind::Settings);
                if !in_front {
                    self.toggle_settings();
                }
            }
        }
        self.refresh();
    }

    /// Compacts `tabs` (rule 1722): at once where Claude is idle, queued after the turn where it works.
    fn claude_compact(&mut self, tabs: &[TabFacts]) {
        let now = self.now();
        let acts = self.claude_run.compact(tabs, now);
        self.claude_acts(acts);
        self.claude_note_done();
        self.kick();
    }

    /// "Close all sessions" (rule 1721): every tab closes, through the close question when an agent is at work (the
    /// window's question, worded for all tabs); at once when none is.
    pub(super) fn close_all_sessions(&mut self) {
        let ids = self.closable_tabs();
        if ids.is_empty() {
            return;
        }
        let busy = self.busy_shown_agents();
        if let Some(mut ask) = crate::startup::window_ask(&busy) {
            ask.target = crate::startup::AskTarget::AllTabs;
            self.drop_install_ask();
            self.ask = Some(ask);
            self.show_ask();
            return;
        }
        self.close_all_now();
    }

    /// Closes every tab of the strip now.
    pub(super) fn close_all_now(&mut self) {
        for id in self.closable_tabs() {
            self.close_now(&id);
        }
        self.focus_terminal();
    }

    /// Ends `ids`: at once when none is busy, else after the busy question (rule 1382). Nothing for no
    /// tab, and nothing while another question has the dialog.
    fn claude_end(&mut self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        let facts: Vec<TabFacts> = ids.iter().map(|id| self.claude_facts(id)).collect();
        if busy_among(&ids, &facts).is_empty() {
            self.claude_run_end(&ids, false);
            return;
        }
        if self.ask.is_some()
            || self.claude_ask.is_some()
            || self.downloads.current().is_some()
            || self.app_asks.current().is_some()
        {
            return;
        }
        self.claude_ask = Some(ClaudeAsk { tabs: ids });
        self.show_claude_ask();
    }

    fn claude_run_end(&mut self, ids: &[String], interrupt: bool) {
        let facts: Vec<TabFacts> = ids.iter().map(|id| self.claude_facts(id)).collect();
        let now = self.now();
        let acts = self.claude_run.end(&facts, interrupt, now);
        self.claude_acts(acts);
        self.claude_note_done();
        self.kick();
    }

    /// The busy question (rule 1382): "N sessions are working", Cancel, Wait (the default), End now.
    fn show_claude_ask(&mut self) {
        let Some(a) = self.claude_ask.clone() else {
            return;
        };
        let facts: Vec<TabFacts> = a.tabs.iter().map(|id| self.claude_facts(id)).collect();
        let busy = busy_among(&a.tabs, &facts).len().max(1);
        let w = ask_words(busy);
        let Some(app) = self.app() else { return };
        self.clear_tip();
        self.close_menu_quietly();
        self.close_overflow_quietly();
        app.set_dialog_title(w.title.as_str().into());
        app.set_dialog_body(slint::StyledText::from_plain_text(w.body));
        app.set_dialog_primary(w.primary.into());
        app.set_dialog_alt_label(w.alt.into());
        app.set_dialog_danger(false);
        app.set_dialog_default_cancel(false);
        app.set_dialog_by_key(false);
        app.set_dialog_question(app.get_dialog_question().wrapping_add(1));
        self.web.release_focus(crate::window::hwnd_of(&app));
        app.set_dialog_open(true);
        self.refresh();
    }

    /// The busy question is on the dialog.
    pub(super) fn claude_ask_up(&self) -> bool {
        self.claude_ask.is_some()
    }

    /// The person answered the busy question: None is Cancel (nothing happens, the idle tabs included), `Some(false)`
    /// is Wait, `Some(true)` is End now (Escape first). A question waiting behind it is asked next.
    pub(super) fn answer_claude_ask(&mut self, choice: Option<bool>) {
        let Some(a) = self.claude_ask.take() else {
            return;
        };
        if let Some(app) = self.app() {
            app.set_dialog_alt_label("".into());
            app.set_dialog_open(false);
        }
        if let Some(interrupt) = choice {
            self.claude_run_end(&a.tabs, interrupt);
        }
        self.show_download_ask();
        self.refresh();
        self.focus_terminal();
    }

    /// A close question took the dialog: the busy question goes, as a Cancel.
    pub(super) fn drop_claude_ask(&mut self) {
        if self.claude_ask.take().is_some()
            && let Some(app) = self.app()
        {
            app.set_dialog_alt_label("".into());
        }
    }

    /// Moves the ends on with the tabs as they are now.
    pub(super) fn claude_step(&mut self) {
        if !self.claude_run.active() {
            return;
        }
        let now = self.now();
        let mut run = std::mem::take(&mut self.claude_run);
        let acts = run.step(now, &|id| Some(self.claude_facts(id)));
        self.claude_run = run;
        self.claude_acts(acts);
        self.claude_note_done();
        // A step on the terminal's drain can set a deadline (the Enter after "/exit"): the timer must run for it.
        self.kick();
    }

    /// When the runner is due on its own.
    pub(super) fn claude_next_due(&self) -> Option<u64> {
        self.claude_run.next_due(self.now())
    }

    /// The tabs the runner let go are written to the log (a kept or given-up tab is the person's to look at).
    fn claude_note_done(&mut self) {
        for (tab, why) in self.claude_run.take_done() {
            let word = match why {
                Outcome::Done => "done",
                Outcome::KeptDraft => "kept-draft",
                Outcome::NoPrompt => "no-prompt",
                Outcome::GaveUp => "gave-up",
                Outcome::Gone => "gone",
                Outcome::Sent => "sent",
                Outcome::Dropped => "dropped",
            };
            crate::diag_ctl::crumb(
                "claude-session-end",
                &[
                    ("tab", serde_json::Value::from(tab)),
                    ("outcome", serde_json::Value::from(word)),
                ],
            );
        }
    }

    /// Carries out the runner's acts: each key typed through the session intent, never as free text.
    fn claude_acts(&mut self, acts: Vec<Act>) {
        for act in acts {
            match act {
                Act::Press { tab, key } => {
                    if let Some(h) = self.handle_of(&tab) {
                        h.session_key(match key {
                            Press::Exit => SessionKey::Exit,
                            Press::Compact => SessionKey::Compact,
                            Press::Enter => SessionKey::Enter,
                            Press::Interrupt => SessionKey::Interrupt,
                        });
                    }
                }
                Act::Start { tab, shell, resume } => {
                    if let Some(h) = self.handle_of(&tab) {
                        h.session_key(SessionKey::Start {
                            shell: &shell,
                            resume: resume.as_deref(),
                        });
                    }
                }
                Act::LookSoon => self.hub.look_soon(),
            }
        }
    }

    /// The tabs the runner is at work on (the tests read it).
    #[cfg(test)]
    pub(crate) fn claude_running(&self) -> Vec<String> {
        self.claude_run.tabs()
    }
}
