//! The "Remote Control" rows of the tab menu in the window (rules 1520 to 1527): the facts read for each listed Claude
//! tab, the picks, the runner stepped beside the "Claude sessions" runner, the keys typed, and the rows of an open menu
//! updated in place. The decisions are `crate::remote_control`'s.

use flare_term::handle::SessionKey;
use slint::Model;

use super::{AppCtl, menu_row};
use crate::claude_sessions::{RcPick, RcSession, TabFacts, rc_listed, rc_refresh};
use crate::menus_ui::MenuKind;
use crate::remote_control::{RcAct, RcFacts, RcKey, Want, all_target};

impl AppCtl {
    /// What the Remote Control runner knows of one tab, read now. The screen is read for a local Claude tab only.
    pub(crate) fn rc_facts(&self, id: &str) -> RcFacts {
        let tab = self.claude_facts(id);
        self.rc_facts_of(tab)
    }

    fn rc_facts_of(&self, tab: TabFacts) -> RcFacts {
        if !(tab.local && tab.claude) {
            return RcFacts {
                tab,
                ..RcFacts::default()
            };
        }
        let h = self.handle_of(&tab.id);
        let rows = h.as_ref().map(|h| h.screen_rows()).unwrap_or_default();
        let cols = h.as_ref().map_or(0, |h| h.size().0);
        let hook = self.hub.rc_hook(&tab.id);
        RcFacts {
            tab,
            rows,
            cols,
            hook,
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
                Some(RcSession {
                    id: id.clone(),
                    title: labels.get(i).cloned().unwrap_or_default(),
                    view: self.rc_run.row_view(id, live.then_some(&f)),
                })
                .filter(|_| live)
            })
            .collect()
    }

    /// The sessions the flyout lists now (rule 1520): every local Claude tab, in strip order.
    pub(super) fn rc_sessions(&self, all: &[TabFacts]) -> Vec<RcSession> {
        self.rc_sessions_of(&rc_listed(all))
    }

    /// A pick of a Remote Control row: handled (true). The menu stays open; its rows are updated in place.
    pub(super) fn rc_menu_picked(&mut self, path: &str) -> bool {
        let Some(pick) = RcPick::of_path(path) else {
            return false;
        };
        let now = self.now();
        let mut acts = Vec::new();
        match pick {
            RcPick::Tab(id) => {
                // An "End all" under way in the tab: nothing starts there (one job a tab, rule 1524).
                if !self.claude_run.has(&id) {
                    let f = self.rc_facts(&id);
                    acts = self.rc_run.click(&id, &f, now);
                }
            }
            RcPick::All => {
                // The rows the menu lists (frozen when it opened), as they are now.
                let ids = self.rc_menu_ids();
                let sessions = self.rc_sessions_of(&ids);
                let views: Vec<_> = sessions.iter().map(|s| s.view).collect();
                if let Some(want) = all_target(&views) {
                    for s in sessions.iter().filter(|s| s.view.acts) {
                        if self.claude_run.has(&s.id) {
                            continue;
                        }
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

    /// The tab ids of the open tab menu's session rows (none when no tab menu is open).
    fn rc_menu_ids(&self) -> Vec<String> {
        let Some(m) = &self.menu else {
            return Vec::new();
        };
        if !matches!(m.kind, MenuKind::Tab { .. }) {
            return Vec::new();
        }
        m.rows
            .iter()
            .filter_map(|(_, p)| match RcPick::of_path(p) {
                Some(RcPick::Tab(id)) => Some(id),
                _ => None,
            })
            .collect()
    }

    /// Writes the open tab menu's Remote Control rows as they are now, on the existing model, row by row (rule 1527):
    /// no row is added, dropped or moved, so both flyouts stay up under the pointer.
    pub(super) fn rc_update_menu_rows(&mut self) {
        let ids = self.rc_menu_ids();
        if ids.is_empty() {
            return;
        }
        let sessions = self.rc_sessions_of(&ids);
        let Some(m) = self.menu.as_mut() else {
            return;
        };
        let mut changed = Vec::new();
        for (i, (row, path)) in m.rows.iter_mut().enumerate() {
            if let Some(fresh) = rc_refresh(row, path, &sessions)
                && fresh != *row
            {
                *row = fresh;
                changed.push(i);
            }
        }
        if changed.is_empty() {
            return;
        }
        let rows: Vec<_> = changed
            .iter()
            .map(|&i| (i, menu_row(&m.rows[i].0)))
            .collect();
        let Some(app) = self.app() else { return };
        let model = app.get_menu_rows();
        for (i, r) in rows {
            if i < model.row_count() {
                model.set_row_data(i, r);
            }
        }
    }

    /// Moves the Remote Control jobs on with the tabs as they are now, and the open menu's rows with them.
    pub(super) fn rc_step(&mut self) {
        if self.rc_run.active() {
            let now = self.now();
            let mut run = std::mem::take(&mut self.rc_run);
            let acts = run.step(now, &|id| Some(self.rc_facts(id)));
            self.rc_run = run;
            self.rc_acts(acts);
            self.rc_note_done();
            self.kick();
        }
        self.rc_update_menu_rows();
    }

    /// When the Remote Control runner is due on its own.
    pub(super) fn rc_next_due(&self) -> Option<u64> {
        self.rc_run.next_due(self.now())
    }

    /// Every finished job writes one crumb: tab, on or off, outcome (rule 1524). The bridge id is never logged.
    fn rc_note_done(&mut self) {
        for (tab, want, why) in self.rc_run.take_done() {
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
    }

    /// Types the runner's keys, each through the session intent, never as free text (rule 2's exception).
    fn rc_acts(&mut self, acts: Vec<RcAct>) {
        for RcAct { tab, key } in acts {
            if let Some(h) = self.handle_of(&tab) {
                h.session_key(match key {
                    RcKey::Command => SessionKey::RemoteControl,
                    RcKey::Enter => SessionKey::Enter,
                    RcKey::Up => SessionKey::PanelUp,
                });
            }
        }
    }

    /// An "End all" takes these tabs: their Remote Control jobs go first, with no key (rule 1524).
    pub(super) fn rc_cancel(&mut self, ids: &[String]) {
        for id in ids {
            self.rc_run.cancel(id);
        }
        self.rc_note_done();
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
