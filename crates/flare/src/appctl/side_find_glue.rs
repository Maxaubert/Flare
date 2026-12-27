//! Find a tab beyond the tabs (issue #501): the last row of the sidebar's list looks for the typed words in the old
//! sessions, and they then stand under the tabs that match.
//!
//! It is the history search (`session_search_glue`) in another place: the same state, rows, computers and way to open.
//! Typing alone starts nothing, so no word goes to a linked computer before the row is pressed; another letter ends the
//! search and the row is back. Up and Down go through the tabs, then the row or the sessions, and around the ends.

use flare_convo::search::Query;
use flare_tabs::sidebar_rows::find_mark;

use super::AppCtl;

/// The mark's word when it is on the row itself; no tab has such an id.
pub(super) const OLD_ROW: &str = "\u{1}old";

/// Where the find box's mark is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Mark {
    Tab(String),
    /// The row that starts the search.
    Row,
    /// The old session at this place.
    Session(usize),
}

impl AppCtl {
    /// The old sessions stand in the sidebar.
    pub(super) fn side_search_on(&self) -> bool {
        self.ssearch.as_ref().is_some_and(|ui| ui.side.is_some())
    }

    /// All the mark goes through, as drawn.
    fn side_marks(&self) -> Vec<Mark> {
        let mut all: Vec<Mark> = self
            .kept_rows()
            .into_iter()
            .map(|id| Mark::Tab(id.to_string()))
            .collect();
        match &self.ssearch {
            Some(ui) if ui.side.is_some() => {
                all.extend((0..ui.session_count()).map(Mark::Session));
            }
            _ if self.find_old => all.push(Mark::Row),
            _ => {}
        }
        all
    }

    /// The row the find box marks: the one Enter opens.
    fn side_mark(&self) -> Option<Mark> {
        if let Some(ui) = &self.ssearch
            && ui.side == Some(true)
        {
            return ui.session_at().map(Mark::Session);
        }
        let mut ids = self.kept_rows();
        if self.find_old && !self.side_search_on() {
            ids.push(OLD_ROW);
        }
        let typed = !self.query.trim().is_empty();
        find_mark(&ids, self.find_at.as_deref(), typed).map(|id| match id {
            OLD_ROW => Mark::Row,
            id => Mark::Tab(id.to_string()),
        })
    }

    /// The mark and what stands under the tabs, on the window (every refresh, and each step).
    pub(super) fn push_find_mark(&self) {
        let Some(app) = self.app() else { return };
        let mark = self.side_mark();
        app.set_side_find_mark(match &mark {
            Some(Mark::Tab(id)) => id.as_str().into(),
            _ => "".into(),
        });
        let on = self.side_search_on();
        app.set_side_old_marked(mark == Some(Mark::Row));
        app.set_side_old_offered(self.find_old && !on);
        app.set_side_old_none(!self.query.trim().is_empty() && self.kept_rows().is_empty());
        app.set_side_old_open(on);
        if on {
            let at = match mark {
                Some(Mark::Session(i)) => i32::try_from(i).unwrap_or(-1),
                _ => -1,
            };
            app.set_ssearch_at(at);
        }
    }

    pub(super) fn find_edited(&mut self, q: &str) {
        if self.query != q && self.side_search_on() {
            self.drop_session_search();
        }
        self.query = q.to_string();
        self.find_at = None;
        self.find_old = Query::new(q).is_some();
        self.refresh();
    }

    /// Up or Down in the find box: the mark goes on through all rows.
    pub(super) fn find_step(&mut self, down: bool) {
        let all = self.side_marks();
        let Some(last) = all.len().checked_sub(1) else {
            return;
        };
        let now = self.side_mark();
        let to = match (all.iter().position(|m| Some(m) == now.as_ref()), down) {
            (Some(i), true) if i < last => i + 1,
            (_, true) => 0,
            (Some(i), false) if i > 0 => i - 1,
            (_, false) => last,
        };
        let mut in_old = false;
        match &all[to] {
            Mark::Tab(id) => self.find_at = Some(id.clone()),
            Mark::Row => self.find_at = Some(OLD_ROW.to_string()),
            Mark::Session(i) => {
                in_old = true;
                if let Some(ui) = self.ssearch.as_mut() {
                    ui.go_to(*i);
                }
            }
        }
        if let Some(ui) = self.ssearch.as_mut()
            && ui.side.is_some()
        {
            ui.side = Some(in_old);
        }
        self.push_find_mark();
    }

    /// Enter in the find box: to the marked tab (else the first), into the marked session, or the search starts.
    pub(super) fn find_accepted(&mut self) {
        let to = match self.side_mark() {
            Some(Mark::Row) => return self.side_search_start(),
            Some(Mark::Session(_)) => return self.session_search_open(),
            Some(Mark::Tab(id)) => Some(id),
            // The search still has no row: Enter waits for one.
            None if self.side_search_on() => None,
            None => self.kept_rows().first().map(|id| (*id).to_string()),
        };
        if let Some(id) = to {
            self.model.pick(&id);
            // PT TabSidebar.tsx clears the query on Enter, like Escape does.
            self.find_cleared();
            self.refresh_and_leave();
        }
    }

    /// Escape in the find box clears it and gives the keys back to the terminal.
    pub(super) fn find_escape(&mut self) {
        self.find_cleared();
        self.refresh_and_leave();
    }

    /// The box is empty again, and no old session is left on the window.
    pub(super) fn find_cleared(&mut self) {
        if self.side_search_on() {
            self.drop_session_search();
        }
        self.query.clear();
        self.find_at = None;
        self.find_old = false;
        if let Some(app) = self.app() {
            app.set_sidebar_find("".into());
        }
    }

    /// The row "Search old sessions for ..." was pressed: the words go to this computer's search and the linked ones.
    pub(crate) fn side_search_start(&mut self) {
        if self.ssearch.is_some() || !self.find_old {
            return;
        }
        let words = self.query.clone();
        self.begin_side_search(&words);
        self.refresh();
        self.find_keys();
    }

    /// A press in the list took the keys: the find box has them again.
    pub(super) fn find_keys(&self) {
        if let Some(app) = self.app() {
            app.invoke_focus_sidebar_find();
        }
    }
}
