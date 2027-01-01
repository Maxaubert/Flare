//! The "Remote Control" rows in the window (rules 1520 to 1527 and 1799): the Flare mark's flyout and the tick in a tab's
//! "Manage session". The facts read for each listed Claude tab, the picks, the runner stepped beside the session runner,
//! the keys typed, and the rows of an open menu updated in place. The decisions are `crate::remote_control`'s.

use flare_agent::kinds::DetectedAgent;
use slint::Model;

use flare_agent::remote_control::RcState;
use flare_term::handle::FixedLine;

use super::{AppCtl, menu_model};
use crate::claude_sessions::{RcPick, RcSession, TabFacts, rc_listed, rc_refresh};
use crate::menus_ui::MenuKind;
use crate::rc_back::{OnLately, RcBack, Tab};
use crate::remote_control::{Outcome, RcAct, RcFacts, Want, all_target};

/// The open menu's Remote Control rows follow plain terminal output at most this often (each write reads every listed
/// Claude tab's screen on the UI thread). A pick, a key typed or a job let go writes them at once.
pub(super) const RC_MENU_MS: u64 = 100;

/// The noted tabs are looked at this often at most, and what is on is read this often for a switch made elsewhere.
const BACK_LOOK_MS: u64 = 250;
const LATELY_LOOK_MS: u64 = 3_000;
/// The window's own look at the noted tabs. Never the 50 ms timer: a session can work for hours (rule 153).
const BACK_TIMER: &str = "rc.back";
const BACK_TIMER_MS: u64 = 2_000;

/// The window's side of `crate::rc_back`.
#[derive(Default)]
pub(super) struct Returning {
    back: RcBack,
    lately: OnLately,
    back_at: Option<u64>,
    lately_at: Option<u64>,
    timer: bool,
}

impl Returning {
    pub(super) fn goes_first(&self, tab: &str, now: u64) -> bool {
        self.back.goes_first(tab, now)
    }

    /// The person decides for this tab.
    fn person(&mut self, tab: &str) {
        self.back.drop_tab(tab, "person");
        self.lately.forget(tab);
    }

    fn forget(&mut self, tab: &str) {
        self.back.drop_tab(tab, "gone");
        self.lately.forget(tab);
    }
}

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
                self.rc_back.person(&id);
            }
            RcPick::All => {
                // The rows listed, as they are now.
                let sessions = self.rc_sessions_of(&listed);
                let views: Vec<_> = sessions.iter().map(|s| s.view).collect();
                if let Some(want) = all_target(&views) {
                    // All off means these too: one that Claude just stopped, or that cannot act now.
                    for s in sessions.iter().filter(|_| want == Want::Off) {
                        self.rc_back.person(&s.id);
                    }
                    for s in sessions.iter().filter(|s| s.view.acts) {
                        let f = self.rc_facts(&s.id);
                        if (want == Want::On) == s.view.on {
                            continue;
                        }
                        acts.extend(self.rc_run.start(&s.id, want, &f, now));
                        self.rc_back.person(&s.id);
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
        self.rc_back_step();
        let mut moved = false;
        if self.rc_run.active() {
            let now = self.now();
            let mut run = std::mem::take(&mut self.rc_run);
            let acts = run.step(now, &|id| Some(self.rc_facts(id)));
            self.rc_run = run;
            for id in self.rc_back.back.tabs() {
                if self.rc_run.takes_back(&id) {
                    self.rc_back.back.held_up(&id);
                }
            }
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
            self.rc_back.back.job_done(&tab, why);
            if why != Outcome::TakenBack && self.rc_back.back.waits(&tab) {
                // The account changed again while it ran: what it read was the one before.
                let f = self.rc_facts(&tab);
                self.rc_run.account_switched(&tab, &f);
            }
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
            let sent = self.send_to_agent(&tab, None, typed);
            // No use of the session: a tab that stopped at the limit still goes on (rule 1862). Asked of the job itself:
            // another switch meanwhile does not make its keys the person's.
            if sent == Ok(true) && self.rc_run.by_itself(&tab) {
                self.hub.note_own_key(&tab);
            }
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
        self.rc_new_shell(id, None);
        self.rc_back.forget(id);
    }

    /// The tab gets a new shell: what was read was the old one's. One that had Remote Control on before its account move
    /// still gets it back (rule 2232).
    pub(super) fn rc_new_shell(&mut self, id: &str, session: Option<&str>) {
        self.rc_run.forget(id);
        self.rc_note_done();
        if let Some(s) = session.filter(|_| self.rc_back.back.waits(id)) {
            self.rc_run.resumed(id, s);
        }
    }

    /// The Claude tabs of this window that read on now, with their sessions.
    pub(super) fn rc_on_now(&self) -> Vec<(String, String)> {
        rc_listed(&self.claude_all_facts())
            .into_iter()
            .filter_map(|id| {
                let f = self.rc_facts(&id);
                let on = self.rc_run.reading(&id, &f) == RcState::Active;
                (on && !self.rc_run.has_job(&id)).then_some((id, f.session?))
            })
            .collect()
    }

    /// The same for a switch that another program made a moment ago.
    pub(super) fn rc_on_lately(&self) -> Vec<(String, String)> {
        self.rc_back.lately.list(self.now())
    }

    /// Reads what is on for [`AppCtl::rc_on_lately`], now and then.
    pub(super) fn rc_look_lately(&mut self) {
        let now = self.now();
        if (self.rc_back.lately_at).is_some_and(|t| now >= t && now < t + LATELY_LOOK_MS) {
            return;
        }
        self.rc_back.lately_at = Some(now);
        for id in rc_listed(&self.claude_all_facts()) {
            let f = self.rc_facts(&id);
            let on = self.rc_run.reading(&id, &f) == RcState::Active;
            let by_hand = self.rc_run.seen(&id, &f) == crate::rc_back::Seen::TurnedOff;
            let session = f.session.as_deref();
            self.rc_back.lately.saw(&id, session, on, by_hand, now);
        }
    }

    /// The computer is signed in to another claude.ai account now (rule 2232). `on`: what was on right before. Only a
    /// Claude that is on that login loses it, or one that now moves the old way: WSL's is on a login of its own.
    pub(super) fn rc_account_changed(&mut self, on: Vec<(String, String)>) {
        let meant = |id: &str| self.account_moves.has(id) || self.tab_on_live_login(id);
        let on = on.into_iter().filter(|(id, _)| meant(id)).collect();
        self.rc_back.back.switched(on, self.now());
        for id in self.rc_back.back.tabs() {
            let f = self.rc_facts(&id);
            self.rc_run.account_switched(&id, &f);
        }
        self.rc_back.back_at = None;
        self.rc_back_step();
    }

    /// Moves the sessions on that are to get Remote Control back: each job is the runner's own, started where a line of
    /// Flare's own could be typed too.
    fn rc_back_step(&mut self) {
        let now = self.now();
        let waited = (self.rc_back.back_at).is_none_or(|t| now < t || now >= t + BACK_LOOK_MS);
        if !self.rc_back.back.is_empty() && waited {
            self.rc_back.back_at = Some(now);
            for id in self.rc_back.back.tabs() {
                if self.rc_back.back.settling(&id, now) {
                    let f = self.rc_facts(&id);
                    self.rc_run.too_early(&id, &f);
                }
            }
            let mut back = std::mem::take(&mut self.rc_back.back);
            let ready = back.step(now, &|id| self.rc_back_tab(id));
            self.rc_back.back = back;
            // One at a time: the first that may be typed in.
            for id in ready {
                if !self.line_facts(&id, FixedLine::Continue).takes_line() {
                    continue;
                }
                let f = self.rc_facts(&id);
                let acts = self.rc_run.start_by_itself(&id, &f, now);
                // Not in a tab under the measured width: it waits, and is given up in the end.
                if !self.rc_run.has_job(&id) {
                    continue;
                }
                self.rc_back.back.started(&id);
                self.rc_acts(acts);
                self.kick();
                break;
            }
        }
        for (tab, why) in self.rc_back.back.take_notes() {
            crate::diag_ctl::crumb(
                "remote-control-back",
                &[
                    ("tab", serde_json::Value::from(tab)),
                    ("outcome", serde_json::Value::from(why)),
                ],
            );
        }
        self.rc_back_timer();
    }

    /// A window where nothing happens is woken for the noted tabs.
    fn rc_back_timer(&mut self) {
        let want = !self.rc_back.back.is_empty();
        if want == self.rc_back.timer {
            return;
        }
        self.rc_back.timer = want;
        if !want {
            crate::timer_registry::clear(BACK_TIMER);
            return;
        }
        let weak = self.me.clone();
        crate::timer_registry::set(BACK_TIMER, BACK_TIMER_MS, true, move || {
            if let Some(rc) = weak.upgrade()
                && let Ok(mut c) = rc.try_borrow_mut()
            {
                c.rc_step();
            }
        });
    }

    fn rc_back_tab(&self, id: &str) -> Tab {
        if self.account_moves.has(id) {
            return Tab::Moving;
        }
        let f = self.rc_facts(id);
        if !f.tab.claude_here() && self.restoring.contains_key(id) {
            return Tab::Moving;
        }
        if !f.tab.claude_here() || f.tab.at_prompt {
            return Tab::Gone;
        }
        if self.rc_run.has_job(id) {
            return Tab::Typed;
        }
        Tab::Here {
            seen: self.rc_run.seen(id, &f),
            working: f.tab.busy,
            session: f.session,
        }
    }

    /// The tabs that are to get Remote Control back (the tests read it).
    #[cfg(test)]
    pub(crate) fn rc_coming_back(&self) -> Vec<String> {
        self.rc_back.back.tabs()
    }

    /// The tabs with a Remote Control job (the tests read it).
    #[cfg(test)]
    pub(crate) fn rc_running(&self, id: &str) -> bool {
        self.rc_run.has_job(id)
    }
}
