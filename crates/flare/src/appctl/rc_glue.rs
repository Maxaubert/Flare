//! The "Remote Control" rows in the window (rules 1520 to 1527 and 1799): the Flare mark's flyout and the tick in a tab's
//! "Manage session". The facts read for each listed Claude tab, the picks, the runner stepped beside the session runner,
//! the keys typed, and the rows of an open menu updated in place. The decisions are `crate::remote_control`'s.

use flare_agent::kinds::DetectedAgent;
use slint::Model;

use super::{AppCtl, menu_model};
use crate::claude_sessions::{RcPick, RcSession, TabFacts, rc_listed, rc_refresh};
use crate::menus_ui::MenuKind;
use crate::remote_control::{RcAct, RcFacts, Want, all_target};

/// The open menu's Remote Control rows follow plain terminal output at most this often (each write reads every listed
/// Claude tab's screen on the UI thread). A pick, a key typed or a job let go writes them at once.
pub(super) const RC_MENU_MS: u64 = 100;

impl AppCtl {
    /// What the Remote Control runner knows of one tab, read now. The screen is read for a local Claude tab only.
    pub(crate) fn rc_facts(&self, id: &str) -> RcFacts {
        let tab = self.claude_facts(id);
        self.rc_facts_of(tab)
    }

    fn rc_facts_of(&self, mut tab: TabFacts) -> RcFacts {
        // An End or a Compact, queued or typed, has the tab: no tick starts there (rule 1799).
        tab.held = self.claude_run.holds(&tab.id);
        if !(tab.local && tab.claude) {
            return RcFacts {
                tab,
                ..RcFacts::default()
            };
        }
        let h = self.handle_of(&tab.id);
        let rows = h.as_ref().map(|h| h.screen_rows()).unwrap_or_default();
        let cols = h.as_ref().map_or(0, |h| h.size().0);
        let alt_screen = h.as_ref().is_some_and(|h| h.mode().alt_screen);
        let hook = self.hub.rc_hook(&tab.id);
        let session = self.hub.claude_session(&tab.id).map(str::to_string);
        RcFacts {
            tab,
            rows,
            cols,
            hook,
            session,
            alt_screen,
        }
    }

    /// The sessions of `ids` with their rows as they are now (a tab that closed or left Claude has none).
    fn rc_sessions_of(&self, ids: &[String]) -> Vec<RcSession> {
        let labels = self.model.labels();
        ids.iter()
            .filter_map(|id| {
                let i = self.model.state.tabs.iter().position(|t| &t.id == id)?;
                let f = self.rc_facts(id);
                let live = f.tab.local && f.tab.claude;
                live.then(|| RcSession {
                    id: id.clone(),
                    title: labels.get(i).cloned().unwrap_or_default(),
                    view: self.rc_run.row_view(id, Some(&f)),
                })
            })
            .collect()
    }

    /// The sessions the flyout lists now (rule 1520): every local Claude tab, in strip order.
    pub(super) fn rc_sessions(&self, all: &[TabFacts]) -> Vec<RcSession> {
        self.rc_sessions_of(&rc_listed(all))
    }

    /// A pick of a Remote Control row: handled (true). The menu stays open; its rows are updated in place.
    pub(super) fn rc_menu_picked(&mut self, path: &str) -> bool {
        if RcPick::of_path(path).is_none() {
            return false;
        }
        // The rows the menu lists (frozen when it opened).
        let ids = self.rc_menu_ids();
        self.rc_picked(path, ids)
    }

    /// A pick of a Remote Control row, "All sessions" reaching the sessions of `listed`: handled (true).
    pub(super) fn rc_picked(&mut self, path: &str, listed: Vec<String>) -> bool {
        let Some(pick) = RcPick::of_path(path) else {
            return false;
        };
        let now = self.now();
        let mut acts = Vec::new();
        match pick {
            RcPick::Tab(id) | RcPick::This(id) => {
                // An End or a Compact under way in the tab: nothing starts there (`held`; rules 1524 and 1799).
                let f = self.rc_facts(&id);
                acts = self.rc_run.click(&id, &f, now);
            }
            RcPick::All => {
                // The rows listed, as they are now.
                let sessions = self.rc_sessions_of(&listed);
                let views: Vec<_> = sessions.iter().map(|s| s.view).collect();
                if let Some(want) = all_target(&views) {
                    for s in sessions.iter().filter(|s| s.view.acts) {
                        let f = self.rc_facts(&s.id);
                        if (want == Want::On) == s.view.on {
                            continue;
                        }
                        acts.extend(self.rc_run.start(&s.id, want, &f, now));
                    }
                }
            }
        }
        self.rc_acts(acts);
        self.rc_note_done();
        self.rc_update_menu_rows();
        self.kick();
        true
    }

    /// The tab ids of the open menu's session rows: the Flare mark's flyout, or a tab's own tick (none when another menu
    /// or no menu is open).
    fn rc_menu_ids(&self) -> Vec<String> {
        let Some(m) = &self.menu else {
            return Vec::new();
        };
        if !matches!(m.kind, MenuKind::Tab { .. } | MenuKind::Sessions) {
            return Vec::new();
        }
        m.rows
            .iter()
            .filter_map(|(_, p)| RcPick::of_path(p)?.session())
            .collect()
    }

    /// Writes the open menu's Remote Control rows as they are now, on the existing model, row by row (rule 1527): no row
    /// is added, dropped or moved, so the flyout stays up under the pointer. The keys' links (rule 1724) are made again
    /// with them: a row that greys is skipped, and the light goes on from it.
    pub(super) fn rc_update_menu_rows(&mut self) {
        self.rc_menu_at = Some(self.now());
        self.rc_menu_dirty = false;
        let ids = self.rc_menu_ids();
        if ids.is_empty() {
            return;
        }
        let sessions = self.rc_sessions_of(&ids);
        let listed = ids.len();
        let Some(m) = self.menu.as_mut() else {
            return;
        };
        let mut changed = false;
        for (row, path) in &mut m.rows {
            if let Some(fresh) = rc_refresh(row, path, &sessions, listed)
                && fresh != *row
            {
                *row = fresh;
                changed = true;
            }
        }
        if !changed {
            return;
        }
        let rows = menu_model(&m.rows);
        let Some(app) = self.app() else { return };
        let model = app.get_menu_rows();
        for (i, r) in rows.into_iter().enumerate() {
            if model.row_data(i).is_some_and(|old| old != r) {
                model.set_row_data(i, r);
            }
        }
    }

    /// Moves the Remote Control jobs on with the tabs as they are now, and the open menu's rows with them.
    pub(super) fn rc_step(&mut self) {
        // What was learnt in a session a tab has left goes (a new Claude in the same tab starts with nothing). A Claude
        // that named no session (Flare's hooks off) keeps it until its shell's prompt is back or another agent is there.
        let hub = &self.hub;
        self.rc_run.sweep(&|id| match hub.claude_session(id) {
            Some(s) => Some(Some(s.to_string())),
            None => (hub.agent_here(id)
                && hub.agent_kind(id) == Some(DetectedAgent::Claude)
                && !hub.at_prompt(id))
            .then_some(None),
        });
        let mut moved = false;
        if self.rc_run.active() {
            let now = self.now();
            let mut run = std::mem::take(&mut self.rc_run);
            let acts = run.step(now, &|id| Some(self.rc_facts(id)));
            self.rc_run = run;
            moved = !acts.is_empty();
            self.rc_acts(acts);
            moved |= self.rc_note_done();
            self.kick();
        }
        let now = self.now();
        let stale = self.rc_menu_at.is_none_or(|at| now >= at + RC_MENU_MS);
        if moved || stale {
            self.rc_update_menu_rows();
        } else if !self.rc_menu_ids().is_empty() {
            // Written at the next due time (`rc_next_due`), so the last output before a quiet spell still shows.
            self.rc_menu_dirty = true;
            self.kick();
        }
    }

    /// When the Remote Control runner, or a write of the open menu's rows, is due on its own.
    pub(super) fn rc_next_due(&self) -> Option<u64> {
        let menu = self
            .rc_menu_dirty
            .then(|| self.rc_menu_at.map_or(0, |at| at + RC_MENU_MS));
        [self.rc_run.next_due(self.now()), menu]
            .into_iter()
            .flatten()
            .min()
    }

    /// Every finished job writes one crumb: tab, on or off, outcome (rule 1524). The bridge id is never logged. True
    /// when a job was let go.
    fn rc_note_done(&mut self) -> bool {
        let done = self.rc_run.take_done();
        let any = !done.is_empty();
        for (tab, want, why) in done {
            crate::diag_ctl::crumb(
                "claude-remote-control",
                &[
                    ("tab", serde_json::Value::from(tab)),
                    (
                        "want",
                        serde_json::Value::from(if want == Want::On { "on" } else { "off" }),
                    ),
                    ("outcome", serde_json::Value::from(why.word())),
                ],
            );
        }
        any
    }

    /// Types the runner's keys, each through the session intent, never as free text (rule 2's exception).
    fn rc_acts(&mut self, acts: Vec<RcAct>) {
        for RcAct { tab, key } in acts {
            let typed = crate::agent_send::Typed::Session(key.session_key());
            let _ = self.send_to_agent(&tab, None, typed);
        }
    }

    /// An "End all" takes these tabs (rule 1524): a Remote Control job that only waits goes first, with no key. A tab
    /// whose job is typing is left out of the End (its box holds the command) and written to the log; the tabs End may
    /// take are returned.
    pub(super) fn rc_cancel(&mut self, ids: &[String]) -> Vec<String> {
        let mut take = Vec::new();
        for id in ids {
            if self.rc_run.cancel_queued(id) {
                crate::diag_ctl::crumb(
                    "claude-session-end",
                    &[
                        ("tab", serde_json::Value::from(id.as_str())),
                        ("outcome", serde_json::Value::from("skipped-remote-control")),
                    ],
                );
            } else {
                take.push(id.clone());
            }
        }
        self.rc_note_done();
        take
    }

    /// A tab closed: the runner forgets it.
    pub(super) fn rc_tab_gone(&mut self, id: &str) {
        self.rc_run.forget(id);
        self.rc_note_done();
    }

    /// The tabs with a Remote Control job (the tests read it).
    #[cfg(test)]
    pub(crate) fn rc_running(&self, id: &str) -> bool {
        self.rc_run.has_job(id)
    }
}
