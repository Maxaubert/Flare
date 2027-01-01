//! The automatic messages in the window: the facts for `crate::auto_msg` (which says when), the readings and the timer
//! it asks for, and what the tab shows of it. The typing goes through [`AppCtl::claude_say`] alone.

use std::num::NonZeroU32;
use std::rc::Rc;

use flare_agent::kinds::DetectedAgent;
use flare_settings::agent_prefs::{auto_switch_on, limit_continue_on, pr_tell_on};
use flare_settings::kv::PrefStore;
use flare_term::handle::FixedLine;

use super::AppCtl;
use crate::auto_msg::{LimitWaits, MAX_IN_A_ROW, Modes, PullNews, PullTab, Stop, Tally, View};
use crate::claude_sessions::{LineDone, Outcome};
use crate::quick_items::{local_fields, reset_text};
use crate::tabs_ui::RowData;
use crate::usage_feed::Report;

/// The window's own look at the waits. Never the 50 ms timer: a wait can last for hours (rule 153).
pub(super) const TIMER: &str = "auto.messages";
/// It looks at least this often while a tab waits (the computer may have slept past the time).
const TIMER_MAX_S: i64 = 60;

/// What a tab says of its automatic messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Wait(View),
    /// It had [`MAX_IN_A_ROW`] of them.
    Paused,
    /// It is to be told about this pull request.
    Pull(NonZeroU32),
}

pub(super) struct AutoMsg {
    pub(super) limits: LimitWaits,
    pub(super) pulls: PullNews,
    pub(super) tally: Tally,
    /// The usage call runs for a stopped tab, whatever the quick view shows.
    pub(super) asking: bool,
    /// The time the timer is set for (Unix seconds).
    timer_at: Option<i64>,
    /// What the tabs said when they were last drawn.
    shown: Vec<(String, Shown)>,
    /// The wall clock in Unix seconds (the tests hand in their own).
    clock: Rc<dyn Fn() -> i64>,
    /// The ends of the lines, for the tests.
    #[cfg(test)]
    pub(super) ended: Vec<Outcome>,
}

impl AutoMsg {
    pub(super) fn new(prefs: &PrefStore) -> AutoMsg {
        AutoMsg {
            // The accounts are not read yet: the switch joins once they are.
            limits: LimitWaits::new(Modes {
                reset: limit_continue_on(prefs),
                switch: false,
            }),
            pulls: PullNews::default(),
            tally: Tally::default(),
            asking: false,
            timer_at: None,
            shown: Vec::new(),
            clock: Rc::new(crate::usage_feed::unix_now),
            #[cfg(test)]
            ended: Vec::new(),
        }
    }

    pub(super) fn now(&self) -> i64 {
        (self.clock)()
    }

    #[cfg(test)]
    pub(super) fn set_clock(&mut self, clock: Rc<dyn Fn() -> i64>) {
        self.clock = clock;
    }
}

impl AppCtl {
    /// Moves the automatic messages on: after the account switch had its turn, before the runner's step.
    pub(super) fn auto_msg_step(&mut self) {
        let on = self.auto_modes();
        let tell = pr_tell_on(&self.prefs);
        if !(on.any() || tell || self.auto_msg.limits.on() || self.auto_msg.pulls.on()) {
            return;
        }
        let now = self.auto_msg.now();
        let stops = if on.any() {
            self.limit_stops()
        } else {
            Vec::new()
        };
        let due = self.auto_msg.limits.step(on, &stops, now);
        // After the limits: a tab that waits for one is not told.
        let mut pulls = std::mem::take(&mut self.auto_msg.pulls);
        let tabs = if tell {
            self.pull_tabs(now)
        } else {
            Vec::new()
        };
        let news = pulls.step(tell, &tabs, now);
        self.auto_msg.pulls = pulls;
        self.auto_drop_lines();
        // The account switch goes first: nothing is typed while one runs or is being decided.
        let switching = self
            .accounts
            .as_ref()
            .is_some_and(|h| h.borrow().switch_pending());
        // A chat took its line whole at once: no runner will say what became of it.
        let mut chats = Vec::new();
        // Remote Control that an account switch turned off comes back first (rules 1799 and 2232): one of the two types.
        let clock = self.now();
        for tab in due.into_iter().filter(|_| !switching) {
            if self.rc_back.goes_first(&tab, clock) {
                continue;
            }
            if self.claude_say(&tab, FixedLine::Continue) {
                self.auto_msg.limits.sending(&tab);
                chats.extend(self.chat_line(&tab, FixedLine::Continue));
            }
        }
        for (tab, line) in news.into_iter().filter(|_| !switching) {
            let started = self.claude_say(&tab, line);
            self.auto_msg.pulls.asked(&tab, started, now);
            if started {
                chats.extend(self.chat_line(&tab, line));
            }
        }
        self.auto_lines_done(chats);
        for (tab, why) in self.auto_msg.limits.take_notes() {
            auto_crumb(tab, "continue-wait", why);
        }
        self.auto_ask(now);
        self.auto_timer(now);
        self.auto_show();
    }

    /// The settings that continue a stopped tab: "Continue after a usage limit", and "Switch account at the limit" where
    /// a live switch between two accounts can happen.
    fn auto_modes(&self) -> Modes {
        Modes {
            reset: limit_continue_on(&self.prefs),
            switch: auto_switch_on(&self.prefs)
                && self
                    .accounts
                    .as_ref()
                    .is_some_and(|h| h.borrow().can_auto_switch()),
        }
    }

    /// The account was switched at the limit by Flare itself, or by the person (`by_hand`), and the new login is in place:
    /// the tabs that stopped on the old account's limit go on, `after` seconds from now. The answer: how many.
    pub(super) fn limit_tabs_go_on(&mut self, to: &str, after: i64, by_hand: bool) -> usize {
        let now = self.auto_msg.now();
        let (room, fable) = self.accounts.as_ref().map_or((true, true), |h| {
            let h = h.borrow();
            if by_hand {
                (h.room_in(to, false), h.room_in(to, true))
            } else {
                (true, h.fable_room(to))
            }
        });
        // As the tabs are now: one that the person used since the last look does not go on, and is not counted.
        let stops = self.limit_stops();
        let on = self.auto_modes();
        self.auto_msg.limits.step(on, &stops, now);
        let limits = &mut self.auto_msg.limits;
        if by_hand {
            limits.switched_by_hand(now, after, room, fable)
        } else {
            limits.account_switched(now, after, fable)
        }
    }

    /// The line a chat just took, as the runner tells of one that a terminal got; None for a terminal.
    fn chat_line(&mut self, tab: &str, line: FixedLine) -> Option<LineDone> {
        if !self.is_chat(tab) {
            return None;
        }
        let typed = self.hub.typed_count(tab);
        // Counted as the words and the Enter of a terminal are, which the tally expects: else the person's next message
        // would not end the pause after three in a row.
        self.hub.chat_line_sent(tab);
        Some(LineDone {
            tab: tab.to_string(),
            line,
            typed,
            why: Outcome::Sent,
        })
    }

    /// The tabs whose agent stopped on a usage limit, hidden ones too: a stop that may not be continued is known as well,
    /// so it is not a new one later. A tab that shows a session of another computer is that computer's to continue.
    fn limit_stops(&self) -> Vec<Stop> {
        let live = self
            .accounts
            .as_ref()
            .is_some_and(|h| h.borrow().live_mode());
        let hidden = self.model.hidden().iter().map(|h| h.tab.id.as_str());
        self.model
            .state
            .tabs
            .iter()
            .map(|t| t.id.as_str())
            .chain(hidden)
            .filter(|id| self.hub.failed_kind(id) == Some("rate_limit"))
            .map(|id| {
                let prompt_hooks = self.hub.prompt_hooks(id);
                if self.auto_msg.limits.settled(id, prompt_hooks) {
                    return Stop {
                        tab: id.to_string(),
                        prompt_hooks,
                        ..Stop::default()
                    };
                }
                let hidden = self.model.is_hidden(id);
                let f = if hidden {
                    self.claude_facts_of(id)
                } else {
                    self.claude_facts(id)
                };
                let typed = self.hub.without_own_keys(id, f.typed);
                let ok = (f.claude_here() || f.chat_takes)
                    && f.session_now.is_some()
                    && self.session_runs_here(id)
                    && self.report_is_for_active_account(id)
                    && (!live || self.tab_follows_live(id))
                    && !self.auto_msg.tally.full(id, typed);
                Stop {
                    tab: id.to_string(),
                    ok,
                    hidden,
                    old_turn: self.limit_turns.contains(&(id.to_string(), prompt_hooks)),
                    session: f.session_now,
                    prompt_hooks,
                    typed,
                    box_up: f.prompt_box.is_some() || f.chat_takes,
                    fable: self.tab_on_fable(id),
                }
            })
            .collect()
    }

    /// How often something was typed in the tab, without what gave Remote Control back.
    fn typed_by_others(&self, tab: &str) -> u64 {
        self.hub.without_own_keys(tab, self.hub.typed_count(tab))
    }

    /// The tab's status line says its model is Fable, which has a weekly limit of its own.
    pub(super) fn tab_on_fable(&self, id: &str) -> bool {
        self.usage
            .about_of(id)
            .and_then(|a| a.model.as_deref())
            .is_some_and(|m| m.to_ascii_lowercase().contains(crate::usage_feed::FABLE))
    }

    /// The usage call gave no reading: a refused turn counts as the limit without one.
    pub(super) fn auto_usage_failed(&mut self) {
        if let Some(hub) = &self.accounts {
            hub.borrow_mut().usage_failed();
        }
    }

    /// The tabs on this machine for the messages about pull requests. Read from the marks and the counts alone: the screen
    /// is the runner's to look at.
    fn pull_tabs(&self, now: i64) -> Vec<PullTab<'_>> {
        let strip = self.model.state.tabs.iter().filter(|t| t.remote.is_none());
        let hidden = self.model.hidden().iter().map(|h| (&h.tab, false));
        strip
            .map(|t| (t, true))
            .chain(hidden)
            .map(|(t, mine)| {
                let id = t.id.as_str();
                let here = self.hub.agent_here(id);
                PullTab {
                    tab: id,
                    answer: self.git_news(t),
                    agent: here || self.hub.armed_agent(id).is_some(),
                    ok: mine
                        && here
                        && self.hub.agent_kind(id) == Some(DetectedAgent::Claude)
                        && self.hub.claude_session(id).is_some()
                        && if self.is_chat(id) {
                            self.chat_port.is_some()
                        } else {
                            self.hub.looks(id).1
                        }
                        && self.hub.failed_kind(id).is_none()
                        && self.tab_runs_here(id)
                        && self.auto_msg.limits.view(id, now).is_none()
                        && !self.auto_msg.tally.full(id, self.typed_by_others(id)),
                    working: self.hub.working(id),
                    prompt_hooks: self.hub.prompt_hooks(id),
                }
            })
            .collect()
    }

    /// A line whose wait ended, or that no longer says what is new, is taken back while its words are not typed yet.
    fn auto_drop_lines(&mut self) {
        let mut dropped = false;
        for tab in self.claude_run.line_tabs() {
            let good = match self.claude_run.line_of(&tab) {
                Some(FixedLine::Continue) => self.auto_msg.limits.is_sending(&tab),
                Some(line) => self.auto_msg.pulls.still(&tab, line),
                None => true,
            };
            if !good {
                self.claude_run.cancel_line(&tab);
                dropped = true;
            }
        }
        if dropped {
            self.claude_note_done();
        }
    }

    /// The runner let lines of Flare's own go.
    pub(super) fn auto_lines_done(&mut self, done: Vec<LineDone>) {
        if done.is_empty() {
            return;
        }
        let now = self.auto_msg.now();
        for d in done {
            #[cfg(test)]
            self.auto_msg.ended.push(d.why.clone());
            if d.why == Outcome::Sent {
                let typed = self.hub.without_own_keys(&d.tab, d.typed);
                self.auto_msg.tally.sent(&d.tab, typed);
            }
            let again = d.why == Outcome::NotTyped;
            match d.line {
                FixedLine::Continue => self.auto_msg.limits.line_done(&d.tab, again, now),
                FixedLine::PullRequest { .. } => {
                    self.auto_msg.pulls.line_done(&d.tab, again, now);
                }
            }
            auto_crumb(d.tab, "auto-message", d.why.word());
        }
        self.auto_timer(now);
        self.auto_show();
    }

    /// A usage reading of the account in use came at `at`. `room`: it proves room in both limits.
    pub(super) fn auto_msg_reading(&mut self, r: &Report, room: bool, at: i64) {
        if self.auto_msg.limits.reading(r, room, at)
            && let Some(hub) = &self.accounts
        {
            // The stop is over: it never switches the account later.
            hub.borrow_mut().limit_over();
        }
    }

    /// The usage call runs while a stopped tab needs a reading, as it does for the account switch (rule 1733).
    fn auto_ask(&mut self, now: i64) {
        let want = self.auto_msg.limits.wants_reading(now);
        if want == self.auto_msg.asking {
            return;
        }
        self.auto_msg.asking = want;
        self.quick_redraw();
        if want {
            self.quick.api.set_running(true);
            // It may have been running for the card: the pace's floor and back-off still hold.
            self.quick.api.poke();
        }
    }

    fn auto_timer(&mut self, now: i64) {
        let waits = self.auto_msg.limits.next_at(now);
        let news = self.auto_msg.pulls.next_at(now);
        // The account switch waits for a time too (a reading, the pause after a switch): with every tab stopped nothing
        // else wakes the window.
        let switch = self
            .accounts
            .as_ref()
            .filter(|_| self.auto_poll)
            .and_then(|h| h.borrow().auto_wake_in())
            .map(|s| now + s);
        let next = waits.into_iter().chain(news).chain(switch).min();
        // First, whatever `timer_at` says: a round of the timer itself takes it away, and the timer repeats.
        let Some(at) = next else {
            self.auto_msg.timer_at = None;
            crate::timer_registry::clear(TIMER);
            return;
        };
        if next == self.auto_msg.timer_at {
            return;
        }
        self.auto_msg.timer_at = next;
        let ms = (at - now).clamp(1, TIMER_MAX_S).unsigned_abs() * 1_000;
        let weak = self.me.clone();
        // Repeating, so a round that finds the window busy is not the last one. Each round sets it anew.
        crate::timer_registry::set(TIMER, ms, true, move || {
            if let Some(rc) = weak.upgrade()
                && let Ok(mut c) = rc.try_borrow_mut()
            {
                c.auto_timer_fired();
            }
        });
    }

    /// One round of the timer.
    pub(super) fn auto_timer_fired(&mut self) {
        self.auto_msg.timer_at = None;
        self.claude_step();
    }

    fn auto_shown(&self, tab: &str) -> Option<Shown> {
        if !(self.auto_msg.limits.on() || self.auto_msg.pulls.on()) {
            return None;
        }
        if let Some(v) = self.auto_msg.limits.view(tab, self.auto_msg.now()) {
            return Some(Shown::Wait(v));
        }
        if self.auto_msg.tally.full(tab, self.typed_by_others(tab)) {
            return Some(Shown::Paused);
        }
        self.auto_msg.pulls.view(tab).map(Shown::Pull)
    }

    /// The tabs are drawn again when what they say changed.
    fn auto_show(&mut self) {
        let shown: Vec<(String, Shown)> = self
            .model
            .state
            .tabs
            .iter()
            .filter_map(|t| Some((t.id.clone(), self.auto_shown(&t.id)?)))
            .collect();
        if shown != self.auto_msg.shown {
            self.auto_msg.shown = shown;
            self.refresh();
        }
    }

    /// Adds one line to the tooltip of a tab with an automatic message ahead, or one that had too many.
    pub(super) fn auto_tips(&self, rows: &mut [RowData]) {
        for r in rows.iter_mut().filter(|r| !r.settings) {
            let Some(shown) = self.auto_shown(&r.id) else {
                continue;
            };
            let line = match shown {
                Shown::Wait(View::NoReset) => "Waits for the reset time".to_string(),
                Shown::Wait(View::At(at)) => format!("Continues at {}", self.auto_time(at)),
                Shown::Wait(View::Soon) => "Continues soon".to_string(),
                Shown::Paused => {
                    format!("Automatic messages paused after {MAX_IN_A_ROW} in a row")
                }
                Shown::Pull(number) => format!("Tells the agent about pull request {number}"),
            };
            if r.tip.is_empty() {
                r.tip.clone_from(&r.label);
            }
            r.tip.push('\n');
            r.tip.push_str(&line);
        }
    }

    /// The hint of the tab menu's "Cancel continue" row: the time, when it is known. None: nothing to cancel.
    pub(super) fn auto_continue_hint(&self, tab: &str) -> Option<String> {
        Some(match self.auto_msg.limits.view(tab, self.auto_msg.now())? {
            View::At(at) => self.auto_time(at),
            View::NoReset | View::Soon => String::new(),
        })
    }

    pub(super) fn auto_time(&self, at: i64) -> String {
        reset_text(at, self.auto_msg.now(), &local_fields)
    }
}

/// One line in the log: the tab and one fixed word, never what was typed.
fn auto_crumb(tab: String, name: &str, word: &'static str) {
    crate::diag_ctl::crumb(
        name,
        &[
            ("tab", serde_json::Value::from(tab)),
            ("outcome", serde_json::Value::from(word)),
        ],
    );
}
