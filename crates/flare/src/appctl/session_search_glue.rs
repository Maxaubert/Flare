//! The history search on the UI thread (`crate::session_search` has its rules): the sheet over the window, the newest
//! sessions before anything is typed, the words typed in it, the sessions of every linked computer as they are found, and
//! the way into one.
//!
//! Nothing here waits (rule 34): one worker searches this computer (`session_search::start`), each linked one is asked over
//! a [`FarDesk`] that lives as long as the sheet, and another worker looks at the picked session of this computer once
//! more before its tab opens (`check_open`). A session a tab holds is never opened a second time: Enter goes to that tab.
//! Any other opens through the path of Ctrl+Shift+T (`open_resuming`), so its id is checked by `valid_resume` as every
//! resume is. What was said in a session is on the window only while the sheet is open, or its rows in the sidebar, and no
//! probe, crumb or log line has a word of it.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use flare_tabs::sidebar_rows::PathRules;
use flare_tabs::tabs::Os;
use slint::{Model, ModelRc, VecModel};

use super::session_rows::{folder_name, row_of, show_now};
use super::{AppCtl, UiMsg};
use crate::SessionSearchRow;
use crate::accounts::{CLAUDE_VAR, DEFAULT_ID, account_dir, picks_of_env};
use crate::computer_look::word_of;
use crate::past_far::{FarAnswer, FarAsk, FarDesk, FarMsg};
use crate::past_sessions::{Listed, PastSession, Sources, Why};
use crate::session_search::{
    Answer, Ask, Far, Foot, Key, SearchMsg, SearchMsgBox, Sheet, far_foot, key_of, start,
};

/// The open sheet: its state, and its rows as the window draws them. The rows are one model from the opening to the
/// close: a new one would build every row again under the pointer (rule 1299).
pub(super) struct SearchUi {
    sheet: Sheet,
    /// The rows stand in the sidebar under Find a tab (`side_find_glue`), not in the sheet: whether the find box's mark
    /// is on one of them.
    pub(super) side: Option<bool>,
    rows: Rc<VecModel<SessionSearchRow>>,
    /// The linked computers. Their links stay up from one keystroke to the next and end with the sheet.
    far: Vec<Asked>,
}

impl SearchUi {
    fn waiting(&self) -> bool {
        self.far.iter().any(|f| f.state == Far::Waiting)
    }

    pub(super) fn session_count(&self) -> usize {
        self.sheet.rows().len()
    }

    pub(super) fn session_at(&self) -> Option<usize> {
        self.sheet.at()
    }

    pub(super) fn go_to(&mut self, at: usize) {
        self.sheet.pick(at);
    }

    fn foot(&self) -> Foot {
        let far: Vec<(&str, Far)> = self
            .far
            .iter()
            .map(|f| (f.name.as_str(), f.state))
            .collect();
        far_foot(&far).unwrap_or_else(|| Foot {
            text: self.sheet.note().into(),
            ..Foot::default()
        })
    }

    /// Asks every linked computer for what the sheet shows now.
    fn ask_far(&mut self) {
        let want = self.sheet.want();
        for f in &mut self.far {
            f.ask(FarAsk::Sessions(want.clone()));
        }
    }
}

impl Asked {
    fn ask(&mut self, ask: FarAsk) {
        self.seq = self.desk.ask(ask);
        self.state = Far::Waiting;
        self.again = false;
    }
}

/// Where a session runs now.
pub(super) enum Holder {
    /// A tab of this window, by its id.
    Tab(String),
    /// A hidden session that serves another computer (rule 1302), by its id.
    Hidden(String),
}

/// A linked computer the sheet asks.
struct Asked {
    machine: String,
    name: String,
    os: &'static str,
    kind: Option<Os>,
    desk: FarDesk,
    /// The number of its newest ask.
    seq: u64,
    state: Far,
    /// It had too much to do and is asked once more by itself.
    again: bool,
}

impl AppCtl {
    /// Opens the sheet, its field holding the keys, and looks for the newest sessions of every computer. Not under a
    /// question, a plugin's question or the folder window: the hidden field would take their keys.
    pub(crate) fn open_session_search(&mut self) {
        // The menu bar of a Mac reaches this while the sheet, a question or the update window is up, and the key while
        // any of the dialogs that `blocked` does not know is.
        let dialog_up = self.app().is_some_and(|a| {
            a.get_dialog_open() || a.get_pask_open() || a.get_rfolder_open() || a.get_wtree_open()
        });
        if self.search_sheet_up() || self.ask.is_some() || self.update_up() || dialog_up {
            return;
        }
        // One search at a time: the sidebar's goes.
        if self.side_search_on() {
            self.find_cleared();
        }
        self.close_menu_quietly();
        self.clear_tip();
        self.term.hide_thumb();
        let mut ui = SearchUi {
            sheet: Sheet::default(),
            side: None,
            rows: Rc::new(VecModel::default()),
            far: self.search_far(),
        };
        let ask = ui.sheet.latest();
        if let Some(app) = self.app() {
            app.set_ssearch_query("".into());
            app.set_ssearch_rows(ModelRc::from(Rc::clone(&ui.rows)));
            app.set_ssearch_open(true);
        }
        self.ssearch = Some(ui);
        self.search_begin(ask);
        // To the sheet's field: it is open. A web page that holds the keys gives them back.
        self.focus_terminal();
    }

    /// The sheet is over the window.
    pub(super) fn search_sheet_up(&self) -> bool {
        self.ssearch.as_ref().is_some_and(|ui| ui.side.is_none())
    }

    /// The search for `words` with its rows in the sidebar. The find box keeps the keys.
    pub(super) fn begin_side_search(&mut self, words: &str) {
        let mut ui = SearchUi {
            sheet: Sheet::default(),
            side: Some(true),
            rows: Rc::new(VecModel::default()),
            far: self.search_far(),
        };
        let Some(ask) = ui.sheet.edit(words) else {
            return;
        };
        if let Some(app) = self.app() {
            app.set_ssearch_rows(ModelRc::from(Rc::clone(&ui.rows)));
        }
        self.ssearch = Some(ui);
        self.search_begin(ask);
    }

    /// The linked computers to ask, each on a line of its own; nothing is asked yet.
    fn search_far(&self) -> Vec<Asked> {
        let machines = self.machines.iter();
        machines
            .filter_map(|m| {
                let post = Arc::clone(&self.deps.post);
                let desk = self.far_desk(&m.id, Arc::new(move |m| post(UiMsg::Far(m))))?;
                Some(Asked {
                    machine: m.id.clone(),
                    name: m.name.clone(),
                    os: word_of(m.look()),
                    kind: m.kind,
                    desk,
                    seq: 0,
                    state: Far::Here,
                    again: false,
                })
            })
            .collect()
    }

    /// Starts a look on this computer, and the same one on the linked ones.
    fn search_begin(&mut self, ask: Ask) {
        let post = Arc::clone(&self.deps.post);
        start(
            ask,
            self.past_sources(),
            Arc::new(move |m| post(UiMsg::SessionSearch(SearchMsgBox(m)))),
        );
        if let Some(ui) = self.ssearch.as_mut() {
            ui.ask_far();
        }
        self.push_ssearch();
    }

    /// Puts the pick and the line at the foot on the window. The rows are in their model already: the sheet scrolls to
    /// the pick when it changes, by its place among them.
    fn push_ssearch(&mut self) {
        let (Some(app), Some(ui)) = (self.app(), &self.ssearch) else {
            return;
        };
        let at = (ui.side != Some(false)).then(|| ui.sheet.at()).flatten();
        let at = at.and_then(|i| i32::try_from(i).ok());
        app.set_ssearch_at(at.unwrap_or(-1));
        let foot = ui.foot();
        app.set_ssearch_heading(ui.sheet.heading().into());
        app.set_ssearch_empty(ui.sheet.empty(ui.waiting()).into());
        app.set_ssearch_note(foot.text.into());
        app.set_ssearch_waiting(foot.waiting);
        app.set_ssearch_can_again(foot.again);
        self.update_clock();
    }

    pub(super) fn search_settled(&self) -> bool {
        self.ssearch
            .as_ref()
            .is_none_or(|ui| !ui.waiting() && !ui.sheet.searching())
    }

    /// Whether a ring turns in the sheet.
    pub(super) fn search_moves(&self) -> bool {
        self.ssearch
            .as_ref()
            .is_some_and(|ui| ui.waiting() || ui.sheet.rows().iter().any(|r| r.working))
    }

    /// The tabs changed: the rows say what runs now.
    pub(super) fn search_rows_step(&mut self) {
        let Some(mut ui) = self.ssearch.take() else {
            return;
        };
        for at in ui.sheet.again(|s| self.past_changed(s)) {
            show_now(&ui.rows, at, &ui.sheet.rows()[at]);
        }
        self.ssearch = Some(ui);
    }

    /// The typed text changed: the running search ends, its rows go, and the next one starts.
    pub(super) fn session_search_edited(&mut self, text: &str) {
        let Some(ui) = self.ssearch.as_mut() else {
            return;
        };
        if ui.sheet.query() == text {
            return;
        }
        match ui.sheet.edit(text) {
            Some(ask) => {
                ui.rows.clear();
                self.search_begin(ask);
            }
            None => self.push_ssearch(),
        }
    }

    /// Try again: every computer that did not answer is asked once more.
    pub(super) fn session_search_again(&mut self) {
        let Some(ui) = self.ssearch.as_mut() else {
            return;
        };
        let want = ui.sheet.want();
        for f in ui.far.iter_mut().filter(|f| f.state == Far::Silent) {
            f.ask(FarAsk::Sessions(want.clone()));
        }
        self.push_ssearch();
        if self.side_search_on() {
            self.find_keys();
        } else {
            self.focus_terminal();
        }
    }

    /// A linked computer's answer; it comes back when it is not one of the sheet's.
    pub(super) fn session_search_far(&mut self, m: FarMsg) -> Result<(), FarMsg> {
        let Some(ui) = self.ssearch.as_mut() else {
            return Err(m);
        };
        let Some(i) = ui.far.iter().position(|f| f.seq == m.seq) else {
            return Err(m);
        };
        let seq = ui.sheet.seq();
        let far = &mut ui.far[i];
        let mut found = Vec::new();
        far.state = match m.answer {
            FarAnswer::Sessions(s) => {
                ui.sheet.far_done(s.cut, s.more || s.late);
                found = s.sessions;
                Far::Here
            }
            FarAnswer::Older => Far::Older,
            FarAnswer::Busy if !far.again => {
                let want = ui.sheet.want();
                far.ask(FarAsk::Sessions(want));
                far.again = true;
                Far::Waiting
            }
            _ => Far::Silent,
        };
        for s in found {
            self.session_search_add(seq, s);
        }
        self.push_ssearch();
        Ok(())
    }

    pub(super) fn past_sources(&self) -> Sources {
        Sources {
            claude_dir: self.convo.claude_dir(),
            profile: self.accounts.as_ref().map(|h| h.borrow().profile()),
            accounts: self.search_accounts(),
            is_dir: Arc::clone(&self.deps.is_dir),
        }
    }

    /// The extra Claude accounts Flare lists.
    pub(super) fn search_accounts(&self) -> Vec<Listed> {
        let Some(hub) = &self.accounts else {
            return Vec::new();
        };
        let ids: Vec<String> = hub
            .borrow()
            .store()
            .claude
            .list
            .iter()
            .filter(|a| a.id != DEFAULT_ID)
            .map(|a| a.id.clone())
            .collect();
        ids.into_iter()
            .map(|id| Listed {
                reached: self.own_account_env(&id).is_some(),
                id,
            })
            .collect()
    }

    /// The variables of a new tab that runs under the Claude account `id`, every other AI's as in any new tab. `None`
    /// when they do not name that account's folder: it is not listed any more, or the accounts share one live login
    /// (rule 1730).
    pub(super) fn own_account_env(&self, id: &str) -> Option<Vec<(String, String)>> {
        let profile = self.accounts.as_ref()?.borrow().profile();
        let dir = account_dir(&profile, "claude", id)?;
        let mut picks = picks_of_env(&self.deps.host.account_env());
        picks.retain(|(ai, _)| ai != "claude");
        picks.push(("claude".to_string(), id.to_string()));
        let env = self.restored_account_env(&picks);
        let named = env
            .iter()
            .any(|(k, v)| k == CLAUDE_VAR && Path::new(v) == dir);
        named.then_some(env)
    }

    /// Up or Down.
    pub(super) fn session_search_step(&mut self, down: bool) {
        if let Some(ui) = self.ssearch.as_mut() {
            ui.sheet.step(down);
            self.push_ssearch();
        }
    }

    /// A click on a row: the pick goes there and it opens at once, as in Find a tab.
    pub(super) fn session_search_pick(&mut self, i: i32) {
        let Ok(i) = usize::try_from(i) else { return };
        if self.ssearch.as_mut().is_some_and(|ui| ui.sheet.pick(i)) {
            if self.side_search_on() {
                if let Some(ui) = self.ssearch.as_mut() {
                    ui.side = Some(true);
                }
                // A session that does not open says why on its row, and the box has the keys.
                self.find_keys();
            }
            self.push_ssearch();
            self.session_search_open();
        }
    }

    /// Escape or a press outside.
    pub(super) fn session_search_close(&mut self) {
        if self.drop_session_search() {
            self.refresh();
            self.focus_terminal();
        }
    }

    /// The sheet goes: its search stops (the state's drop), and nothing it showed stays on the window. False when none
    /// was open. The caller gives the keys on, and only after this: an open sheet would take them back.
    pub(super) fn drop_session_search(&mut self) -> bool {
        if self.ssearch.take().is_none() {
            return false;
        }
        if let Some(app) = self.app() {
            app.set_ssearch_open(false);
            app.set_side_old_open(false);
            app.set_ssearch_query("".into());
            app.set_ssearch_rows(ModelRc::default());
            app.set_ssearch_at(-1);
            app.set_ssearch_note("".into());
            app.set_ssearch_empty("".into());
            app.set_ssearch_waiting(false);
            app.set_ssearch_can_again(false);
        }
        self.update_clock();
        true
    }

    /// A worker's answer. One for an older text or a closed sheet is dropped.
    pub(super) fn session_search_msg(&mut self, m: SearchMsg) {
        match m {
            SearchMsg::Hit { seq, hit } => self.session_search_found(seq, *hit),
            SearchMsg::Done { seq, cut, capped } => {
                if let Some(ui) = self.ssearch.as_mut()
                    && ui.sheet.done(seq, cut, capped)
                {
                    self.push_ssearch();
                }
            }
            SearchMsg::Checked { seq, key, why } => self.session_search_checked(seq, &key, why),
        }
    }

    fn session_search_found(&mut self, seq: u64, hit: PastSession) {
        self.session_search_add(seq, hit);
        self.push_ssearch();
    }

    fn session_search_add(&mut self, seq: u64, mut hit: PastSession) {
        if self.ssearch.as_ref().is_none_or(|ui| ui.sheet.seq() != seq) {
            return;
        }
        self.past_now(&mut hit);
        let (here, here_os) = self.here_label();
        let Some(ui) = self.ssearch.as_mut() else {
            return;
        };
        let far = (hit.machine.as_ref()).and_then(|m| ui.far.iter().find(|f| f.machine == *m));
        let rules = match far {
            Some(f) => PathRules::of_host(f.kind, &hit.folder_shown),
            None => PathRules::HERE,
        };
        // With no linked computer there is nothing to tell apart.
        let label =
            (!ui.far.is_empty()).then(|| far.map_or((&*here, here_os), |f| (&*f.name, f.os)));
        let place = folder_name(&hit.folder_shown, rules);
        let mut row = row_of(&hit, place, label, SystemTime::now());
        if !ui.sheet.with_words() {
            row.line = ModelRc::default();
        }
        let Some(added) = ui.sheet.add(seq, hit) else {
            return;
        };
        if let Some(i) = added.removed {
            ui.rows.remove(i);
        }
        ui.rows.insert(added.at, row);
        if added.popped {
            ui.rows.remove(ui.rows.row_count() - 1);
        }
    }

    /// The Claude session tab or hidden session `tab` is in: the hub's word, or the id the tab would be saved with, which
    /// stays while the hub holds none for a moment (rule 1286).
    pub(super) fn session_in(&self, tab: &str) -> Option<String> {
        let now = self.hub.claude_session(tab).map(str::to_string);
        now.or_else(|| self.session_to_save(tab, self.model.agent_kind(tab)))
            .filter(|s| flare_agent::signal::is_session_id(s))
    }

    /// The tab or hidden session whose Claude is in session `session` now.
    pub(super) fn holder_of(&self, session: &str) -> Option<Holder> {
        let in_it = |tab: &str| self.session_in(tab).as_deref() == Some(session);
        if let Some(t) = self.model.state.tabs.iter().find(|t| in_it(&t.id)) {
            return Some(Holder::Tab(t.id.clone()));
        }
        let mut hidden = self.model.hidden().iter();
        let hidden = hidden.find(|h| in_it(&h.tab.id))?;
        Some(Holder::Hidden(hidden.tab.id.clone()))
    }

    /// Enter: to the session's tab, else it opens. One of this computer is looked at by a worker first; the Flare of a
    /// linked one looks at its own.
    pub(super) fn session_search_open(&mut self) {
        // The saved tabs may hold the session: not before they are back.
        if !self.model.restore_done() {
            return;
        }
        let picked = self.ssearch.as_ref().and_then(|ui| ui.sheet.picked());
        let Some(picked) = picked.cloned() else {
            return;
        };
        if picked.machine.is_some() || self.holder_of(&picked.id).is_some() {
            return self.open_found(&picked);
        }
        let post = Arc::clone(&self.deps.post);
        let Some(ui) = self.ssearch.as_mut() else {
            return;
        };
        let seq = ui.sheet.seq();
        let Some(hit) = ui.sheet.begin_open() else {
            return;
        };
        let key = key_of(&hit);
        let of = key.clone();
        let spawned = self.check_past(hit, move |why| {
            let checked = SearchMsg::Checked { seq, key: of, why };
            post(UiMsg::SessionSearch(SearchMsgBox(checked)));
        });
        if let Err(e) = spawned {
            log::warn!("session search: no worker to open with: {:?}", e.kind());
            self.session_search_checked(seq, &key, Some(Why::NotThere));
        }
    }

    /// The worker looked: the session opens, or its row says why not and the sheet stays.
    fn session_search_checked(&mut self, seq: u64, key: &Key, why: Option<Why>) {
        let Some(ui) = self.ssearch.as_mut() else {
            return;
        };
        match ui.sheet.checked(seq, key, why) {
            Some(Answer::Open(hit)) => self.open_found(&hit),
            Some(Answer::Stays(at)) => self.show_refused(at),
            None => {}
        }
    }

    /// Goes to the tab that holds the session, else a new tab at the end resumes it; or its row says why not. The sheet
    /// is gone before the keys go to the tab: an open one would take them back.
    fn open_found(&mut self, hit: &PastSession) {
        if let Some(why) = self.why_not_now(hit) {
            let at = self
                .ssearch
                .as_mut()
                .and_then(|ui| ui.sheet.refuse(&key_of(hit), why));
            if let Some(at) = at {
                self.show_refused(at);
            }
            return;
        }
        if self.side_search_on() {
            self.find_cleared();
        }
        self.drop_session_search();
        // Nothing changed since the line above.
        let _ = self.open_past(hit);
    }

    /// Whether a worker looks at the picked session now; `None` with no sheet open.
    #[cfg(test)]
    pub(super) fn search_opening(&self) -> Option<bool> {
        self.ssearch.as_ref().map(|ui| ui.sheet.is_opening())
    }

    /// The number of the search under way; `None` with no sheet open.
    #[cfg(test)]
    pub(super) fn search_seq(&self) -> Option<u64> {
        self.ssearch.as_ref().map(|ui| ui.sheet.seq())
    }

    /// Row `at` shows its reason in place of its folder.
    fn show_refused(&self, at: usize) {
        if let Some(ui) = &self.ssearch
            && let Some(hit) = ui.sheet.rows().get(at)
        {
            show_now(&ui.rows, at, hit);
        }
    }
}
