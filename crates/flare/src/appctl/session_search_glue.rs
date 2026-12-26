//! Session search on the UI thread (`crate::session_search` has its rules): the sheet over the window, the words typed
//! in it, the sessions as they are found, and the way into one.
//!
//! Nothing here waits (rule 34): one worker searches (`session_search::start`), another looks at the picked session
//! once more before its tab opens (`check_open`). A session a tab holds is never opened a second time: Enter goes to
//! that tab. Any other opens through the path of Ctrl+Shift+T (`open_resuming`), so its id is checked by
//! `valid_resume` as every resume is. What was said in a session is on the window only while the sheet is open, and no
//! probe, crumb or log line has a word of it.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use flare_convo::search::Part;
use slint::{Model, ModelRc, VecModel};

use super::{AppCtl, UiMsg};
use crate::accounts::{CLAUDE_VAR, DEFAULT_ID, account_dir, picks_of_env};
use crate::past_sessions::{Held, Listed, PastSession, Sources, Why};
use crate::session_search::{Answer, SearchMsg, SearchMsgBox, Sheet, start};
use crate::{SessionPart, SessionSearchRow};

/// The open sheet: its state, and its rows as the window draws them. The rows are one model from the opening to the
/// close: a new one would build every row again under the pointer (rule 1299).
pub(super) struct SearchUi {
    sheet: Sheet,
    rows: Rc<VecModel<SessionSearchRow>>,
}

/// Where a session runs now.
pub(super) enum Holder {
    /// A tab of this window, by its id.
    Tab(String),
    /// A hidden session that serves another computer (rule 1302), by its id.
    Hidden(String),
}

fn pieces(parts: &[Part]) -> ModelRc<SessionPart> {
    let parts: Vec<SessionPart> = parts
        .iter()
        .map(|p| SessionPart {
            text: p.text.as_str().into(),
            hit: p.hit,
        })
        .collect();
    ModelRc::new(VecModel::from(parts))
}

fn row_of(hit: &PastSession, open: bool, now: SystemTime) -> SessionSearchRow {
    let name: String = hit.title.iter().map(|p| p.text.as_str()).collect();
    SessionSearchRow {
        title: pieces(&hit.title),
        name: name.into(),
        when: hit.when(now).into(),
        line: pieces(&hit.line),
        agent: "Claude".into(),
        folder: hit.folder_shown.as_str().into(),
        open,
        why: words_of(hit).into(),
    }
}

fn words_of(hit: &PastSession) -> String {
    hit.why.as_ref().map(Why::words).unwrap_or_default()
}

impl AppCtl {
    /// Opens the sheet, empty, its field holding the keys. Nothing is read before something is typed. Not under a
    /// question, a plugin's question or the remote folder browser: the hidden field would take their keys.
    pub(crate) fn open_session_search(&mut self) {
        // The menu bar of a Mac reaches this while the sheet, a question or the update window is up, and the key while
        // any of the dialogs that `blocked` does not know is.
        let dialog_up = self.app().is_some_and(|a| {
            a.get_dialog_open() || a.get_pask_open() || a.get_rfolder_open() || a.get_wtree_open()
        });
        if self.ssearch.is_some() || self.ask.is_some() || self.update_up() || dialog_up {
            return;
        }
        self.close_menu_quietly();
        self.clear_tip();
        self.term.hide_thumb();
        let ui = SearchUi {
            sheet: Sheet::default(),
            rows: Rc::new(VecModel::default()),
        };
        if let Some(app) = self.app() {
            app.set_ssearch_query("".into());
            app.set_ssearch_rows(ModelRc::from(Rc::clone(&ui.rows)));
            app.set_ssearch_open(true);
        }
        self.ssearch = Some(ui);
        self.push_ssearch();
        // To the sheet's field: it is open. A web page that holds the keys gives them back.
        self.focus_terminal();
    }

    /// Puts the pick and the line at the foot on the window. The rows are in their model already: the sheet scrolls to
    /// the pick when it changes, by its place among them.
    fn push_ssearch(&self) {
        let (Some(app), Some(ui)) = (self.app(), &self.ssearch) else {
            return;
        };
        let at = ui.sheet.at().and_then(|i| i32::try_from(i).ok());
        app.set_ssearch_at(at.unwrap_or(-1));
        app.set_ssearch_note(ui.sheet.note().into());
    }

    /// The typed text changed: the running search ends, its rows go, and the next one starts.
    pub(super) fn session_search_edited(&mut self, text: &str) {
        let Some(ui) = self.ssearch.as_mut() else {
            return;
        };
        if ui.sheet.query() == text {
            return;
        }
        let ask = ui.sheet.edit(text);
        ui.rows.clear();
        self.push_ssearch();
        if let Some(ask) = ask {
            let post = Arc::clone(&self.deps.post);
            start(
                ask,
                self.past_sources(),
                Arc::new(move |m| post(UiMsg::SessionSearch(SearchMsgBox(m)))),
            );
        }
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
    fn drop_session_search(&mut self) -> bool {
        if self.ssearch.take().is_none() {
            return false;
        }
        if let Some(app) = self.app() {
            app.set_ssearch_open(false);
            app.set_ssearch_query("".into());
            app.set_ssearch_rows(ModelRc::default());
            app.set_ssearch_at(-1);
            app.set_ssearch_note("".into());
        }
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
            SearchMsg::Checked { seq, id, why } => self.session_search_checked(seq, &id, why),
        }
    }

    fn session_search_found(&mut self, seq: u64, mut hit: PastSession) {
        if self.ssearch.as_ref().is_none_or(|ui| ui.sheet.seq() != seq) {
            return;
        }
        self.past_now(&mut hit);
        let open = hit.held == Held::Tab;
        let row = row_of(&hit, open, SystemTime::now());
        let Some(ui) = self.ssearch.as_mut() else {
            return;
        };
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
        self.push_ssearch();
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

    /// Session `session` runs already: its tab comes to the front and the sheet closes, or the row says that another
    /// computer uses it. False when nothing holds it.
    fn go_to_holder(&mut self, session: &str) -> bool {
        match self.holder_of(session) {
            Some(Holder::Tab(tab)) => {
                self.drop_session_search();
                self.go_to_tab(&tab);
                true
            }
            Some(Holder::Hidden(_)) => {
                self.refuse_session(session, Why::HiddenHere);
                true
            }
            None => false,
        }
    }

    /// Enter: to the session's tab, else a worker looks whether a new tab can resume it.
    pub(super) fn session_search_open(&mut self) {
        // The saved tabs may hold the session: not before they are back.
        if !self.model.restore_done() {
            return;
        }
        let picked = self.ssearch.as_ref().and_then(|ui| ui.sheet.picked());
        let Some(id) = picked.map(|h| h.id.clone()) else {
            return;
        };
        if self.go_to_holder(&id) {
            return;
        }
        let post = Arc::clone(&self.deps.post);
        let Some(ui) = self.ssearch.as_mut() else {
            return;
        };
        let seq = ui.sheet.seq();
        let Some(hit) = ui.sheet.begin_open() else {
            return;
        };
        let of = id.clone();
        let spawned = self.check_past(hit, move |why| {
            let checked = SearchMsg::Checked { seq, id: of, why };
            post(UiMsg::SessionSearch(SearchMsgBox(checked)));
        });
        if let Err(e) = spawned {
            log::warn!("session search: no worker to open with: {:?}", e.kind());
            self.session_search_checked(seq, &id, Some(Why::NotThere));
        }
    }

    /// The worker looked: the session opens, or its row says why not and the sheet stays.
    fn session_search_checked(&mut self, seq: u64, id: &str, why: Option<Why>) {
        let Some(ui) = self.ssearch.as_mut() else {
            return;
        };
        match ui.sheet.checked(seq, id, why) {
            Some(Answer::Open(hit)) => self.resume_found(&hit),
            Some(Answer::Stays(at)) => self.show_refused(at),
            None => {}
        }
    }

    /// A new tab at the end resumes the session in its folder, unless a tab took it while the worker looked.
    fn resume_found(&mut self, hit: &PastSession) {
        if self.go_to_holder(&hit.id) {
            return;
        }
        let env = match self.past_env(hit.account.as_deref()) {
            Ok(env) => env,
            Err(why) => return self.refuse_session(&hit.id, why),
        };
        let Some(folder) = hit.folder.as_deref() else {
            return;
        };
        self.drop_session_search();
        self.open_resuming(folder, Some(&hit.id), usize::MAX, env);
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

    fn refuse_session(&mut self, id: &str, why: Why) {
        let at = self
            .ssearch
            .as_mut()
            .and_then(|ui| ui.sheet.refuse(id, why));
        if let Some(at) = at {
            self.show_refused(at);
        }
    }

    /// Row `at` shows its reason in place of its agent and folder.
    fn show_refused(&self, at: usize) {
        let Some(ui) = &self.ssearch else { return };
        if let (Some(hit), Some(mut row)) = (ui.sheet.rows().get(at), ui.rows.row_data(at)) {
            row.open = false;
            row.why = words_of(hit).into();
            ui.rows.set_row_data(at, row);
        }
    }
}
