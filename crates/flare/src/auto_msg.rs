//! The automatic messages (owner, 2026-12-25): WHEN Flare types one of its own fixed lines into an idle Claude by itself.
//! The typing is [`crate::claude_sessions::Runner::say`]'s alone, with all its checks; nothing here loosens them.
//!
//! [`LimitWaits`] is "Continue after a usage limit". A stop is Claude's own `rate_limit` StopFailure in a tab. That word
//! alone can also mean a short limit of the server, so a stop is continued only when a usage reading made after it shows
//! a limit at 100% with a reset ahead, the reset has passed, and a reading made after the reset shows room again. One
//! stop gets one line at most, and any use of the tab in between cancels it.
//!
//! The same waits serve an account switch: once Flare itself switched the account at the limit, or the person picked
//! another one, the tabs that stopped on the old account's limit go on with no reset. One stop has one wait, so it gets
//! one line, whichever of the two comes first.
//!
//! [`PullNews`] is "Tell the agent about its pull request": which tab may hear what [`crate::pr_news::Ledger`] has not told
//! yet. Only the one agent on a branch is told, only at rest, and the news is worked out again from GitHub's newest
//! answer at every step, so what was solved meanwhile is never told.
//!
//! [`Tally`] is the cap that every automatic message shares: [`MAX_IN_A_ROW`] in a tab, then none until something other
//! than Flare's own line is typed there.
//!
//! Pure: the window hands in the facts, the readings and the time (Unix seconds), and does the typing.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::num::NonZeroU32;

use flare_term::handle::FixedLine;

use crate::git_marks::PrKey;
use crate::pr_news::{Answer, Ledger, News, PrFacts};
use crate::usage_feed::{FABLE, Limit, Report};

/// The most automatic messages in a tab with nothing else typed there in between.
pub const MAX_IN_A_ROW: u8 = 3;
/// The line waits this long after an account switch: Undo stands on its toast for 8 s.
pub const AFTER_SWITCH_S: i64 = 10;
/// A turn that began before the switch and stops on the limit this soon after it stopped on the old account's.
const LATE_STOP_S: i64 = crate::accounts_page::READINGS_WAIT_S;
/// A stop that only a switch could continue is let go once a reading shows room this long after it: the limit is over, or
/// it was a short one of the server. Not sooner, since a reading can lag behind the refused call.
const ROOM_AGAIN_S: i64 = 5 * 60;
/// The line waits this long after the reset.
pub const AFTER_RESET_S: i64 = 60;
/// A stop whose reset time is not known after this long is left alone (a short limit of the server, most likely).
pub const RESET_UNKNOWN_S: i64 = 30 * 60;
/// Once a reading shows room again, the tab has this long to be safe to type in.
pub const SEND_WINDOW_S: i64 = 60 * 60;
/// A reset longer ago than this is not continued any more (the computer slept, or no reading came).
pub const OVERDUE_S: i64 = 24 * 60 * 60;
/// A line that was not typed is tried again after this long.
pub const RETRY_S: i64 = 60;
/// News of a pull request waits until the agent has rested this long: a commit or a push made at the very end of its turn
/// is read by then, and drops the news of the commit before it.
pub const REST_S: i64 = 15;
/// How soon the window looks again at a tab that could have the line but is not safe to type in yet.
const LOOK_AGAIN_S: i64 = 10;

#[derive(Clone, Copy, Debug, Default)]
struct Run {
    count: u8,
    /// How often something was typed in the tab once Flare's last line and its Enter count.
    expect: u64,
}

/// How many automatic messages each tab got in a row.
#[derive(Debug, Default)]
pub struct Tally {
    runs: HashMap<String, Run>,
}

impl Tally {
    /// `tab` had its [`MAX_IN_A_ROW`], and nothing else was typed there since. `typed`: how often something was typed in
    /// it, Flare's own typing included.
    pub fn full(&self, tab: &str, typed: u64) -> bool {
        self.runs
            .get(tab)
            .is_some_and(|r| r.count >= MAX_IN_A_ROW && typed <= r.expect)
    }

    /// A line and its Enter went into `tab`; `start` is its typed count before them.
    pub fn sent(&mut self, tab: &str, start: u64) {
        let r = self.runs.entry(tab.to_string()).or_default();
        if start > r.expect {
            r.count = 0;
        }
        r.count = r.count.saturating_add(1);
        r.expect = start + 2;
    }

    pub fn forget(&mut self, tab: &str) {
        self.runs.remove(tab);
    }
}

/// A tab whose agent's last turn stopped on a usage limit, as it is now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stop {
    pub tab: String,
    /// A local Claude in a known session, on the account in use, with messages left in its [`Tally`].
    pub ok: bool,
    /// A session another computer opened here: only an account switch continues it.
    pub hidden: bool,
    /// Its turn began before the last account switch.
    pub old_turn: bool,
    pub session: Option<String>,
    /// How many prompts its hooks reported: another number is another turn.
    pub prompt_hooks: u64,
    /// How often something was typed in the tab.
    pub typed: u64,
    /// Claude's prompt box is on the screen.
    pub box_up: bool,
    /// The tab's model is known to be Fable: its own weekly limit counts too.
    pub fable: bool,
}

/// What the tab shows of its wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The reset time is not known yet.
    NoReset,
    /// It goes on at this time.
    At(i64),
    Soon,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Only an account switch continues it.
    Held,
    /// Waits for a reading that says which limit is spent and when it resets.
    NeedReset,
    /// Waits for the reset, then for a reading that shows room.
    Waiting { reset: i64 },
    /// The reading at `proof` showed room, or the account was switched then: the line may go from `from` on.
    Ready { proof: i64, from: i64 },
    /// The runner has the line.
    Sending { proof: i64 },
    /// Continued, cancelled or given up. Kept while the tab shows this stop, so it never starts again.
    Handled,
}

#[derive(Debug)]
struct Wait {
    session: Option<String>,
    prompt_hooks: u64,
    typed: u64,
    box_up: bool,
    fable: bool,
    hidden: bool,
    stopped_at: i64,
    /// The account was switched for it: it does not go on for a reset.
    switched: bool,
    /// Of `switched`: the person switched. Either setting carries such a wait.
    by_hand: bool,
    state: State,
}

impl Wait {
    fn live(&self) -> bool {
        self.state != State::Handled
    }

    /// The account changed and the tab does not go on for it: it waits for the reset there, or for the next switch.
    fn wait_again(&mut self, on: Modes, now: i64) {
        self.state = if on.reset && !self.hidden {
            State::NeedReset
        } else if on.switch {
            State::Held
        } else {
            State::Handled
        };
        self.switched = false;
        // A reading of the account before says nothing of this one.
        self.stopped_at = now;
    }

    /// Why this wait ends now, if it does. `s` is the tab of the same turn.
    fn over(&self, s: &Stop, now: i64) -> Option<&'static str> {
        if !s.ok || s.session != self.session {
            return Some("other-session");
        }
        // A key is known before what Claude drew for it, or together with it, so the box counts as it was before the
        // key: one pressed while no box was there only answered Claude's own limit menu.
        let used = s.typed != self.typed && self.box_up;
        match self.state {
            // The runner watches the tab itself, and its own words count as typed.
            State::Sending { .. } | State::Handled => None,
            _ if used => Some("used"),
            State::Held => None,
            State::NeedReset => {
                (now >= self.stopped_at + RESET_UNKNOWN_S).then_some("no-reset-time")
            }
            State::Waiting { reset } => (now >= reset + OVERDUE_S).then_some("too-late"),
            State::Ready { proof, .. } => (now >= proof + SEND_WINDOW_S).then_some("too-late"),
        }
    }
}

/// The settings that continue a stopped tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    /// "Continue after a usage limit".
    pub reset: bool,
    /// "Switch account at the limit", where it can switch.
    pub switch: bool,
}

impl Modes {
    pub fn any(self) -> bool {
        self.reset || self.switch
    }
}

/// The last account switch that continues tabs.
#[derive(Clone, Copy, Debug)]
struct Switched {
    at: i64,
    /// The line may go this long after it.
    after: i64,
    /// The new account has room for a tab on Fable, as far as is known.
    fable: bool,
    by_hand: bool,
}

/// The stops that wait for a reset or an account switch, one a tab.
#[derive(Debug, Default)]
pub struct LimitWaits {
    on: Modes,
    waits: BTreeMap<String, Wait>,
    switched: Option<Switched>,
    /// For the log: a tab and one fixed word.
    notes: Vec<(String, &'static str)>,
}

impl LimitWaits {
    /// `on`: the settings as they are at start.
    pub fn new(on: Modes) -> LimitWaits {
        LimitWaits {
            on,
            ..LimitWaits::default()
        }
    }

    /// A setting is on, as the last step had it.
    pub fn on(&self) -> bool {
        self.on.any()
    }

    /// Takes the tabs that are stopped now. A stop not seen before starts to wait; when the first setting just went on,
    /// the stops that are there already are left alone. The answer: the tabs whose line may be typed now.
    pub fn step(&mut self, on: Modes, stops: &[Stop], now: i64) -> Vec<String> {
        if !on.any() {
            self.cancel_all("switched-off");
            self.waits.clear();
            self.on = on;
            return Vec::new();
        }
        let was = std::mem::replace(&mut self.on, on);
        let old = !was.any();
        self.settings_moved(was, on);
        if let Some(m) = &mut self.switched {
            m.at = m.at.min(now);
        }
        let switched = self.switched.filter(|m| now - m.at < LATE_STOP_S);
        let notes = &mut self.notes;
        self.waits.retain(|tab, w| {
            let there = stops.iter().any(|s| s.tab == *tab);
            if !there && w.live() {
                notes.push((tab.clone(), "new-turn"));
            }
            there
        });
        let mut due = Vec::new();
        for s in stops {
            let known = self
                .waits
                .get_mut(&s.tab)
                .filter(|w| w.prompt_hooks == s.prompt_hooks);
            let Some(w) = known else {
                let late = switched.filter(|m| s.old_turn && (m.fable || !s.fable));
                let state = if !s.ok || old {
                    State::Handled
                } else if let Some(m) = late {
                    notes.push((s.tab.clone(), "stopped-late"));
                    State::Ready {
                        proof: now,
                        from: now.max(m.at + m.after),
                    }
                } else {
                    notes.push((s.tab.clone(), "stopped"));
                    if on.reset && !s.hidden {
                        State::NeedReset
                    } else {
                        State::Held
                    }
                };
                self.waits.insert(
                    s.tab.clone(),
                    Wait {
                        session: s.session.clone(),
                        prompt_hooks: s.prompt_hooks,
                        typed: s.typed,
                        box_up: s.box_up,
                        fable: s.fable,
                        hidden: s.hidden,
                        stopped_at: now,
                        switched: late.is_some(),
                        by_hand: late.is_some_and(|m| m.by_hand),
                        state,
                    },
                );
                continue;
            };
            if !w.live() {
                continue;
            }
            // The clock can step back: a time ahead of it counts as now (rule 1666).
            w.stopped_at = w.stopped_at.min(now);
            if let State::Ready { proof, from } = &mut w.state {
                *proof = (*proof).min(now);
                *from = (*from).min(now + RETRY_S);
            }
            if let Some(why) = w.over(s, now) {
                // With no reset time a switch may still come.
                w.state = if on.switch && w.state == State::NeedReset && why == "no-reset-time" {
                    State::Held
                } else {
                    State::Handled
                };
                notes.push((s.tab.clone(), why));
                continue;
            }
            w.fable = s.fable;
            if !matches!(w.state, State::Sending { .. }) {
                w.typed = s.typed;
                w.box_up = s.box_up;
            }
            if matches!(w.state, State::Ready { from, .. } if now >= from) {
                due.push(s.tab.clone());
            }
        }
        due
    }

    /// A setting went off: what waited for it alone is over, or waits for the other one.
    fn settings_moved(&mut self, was: Modes, on: Modes) {
        let waits = self.waits.iter_mut();
        for (tab, w) in waits.filter(|(_, w)| w.live() && !(w.switched && w.by_hand)) {
            let own = if w.switched || w.state == State::Held {
                was.switch && !on.switch
            } else {
                was.reset && !on.reset
            };
            if own {
                w.state = if on.switch {
                    State::Held
                } else {
                    State::Handled
                };
                self.notes.push((tab.clone(), "switched-off"));
            }
        }
    }

    /// Flare switched the account at the limit by itself, and the new login is in place: the tabs that stopped on the old
    /// one's limit go on `after` seconds from now. `fable`: the new account has room for a tab on Fable, as far as is
    /// known; without it such a tab would only stop again. The answer: how many tabs go on.
    pub fn account_switched(&mut self, now: i64, after: i64, fable: bool) -> usize {
        if !self.on.switch {
            self.cancel_all("account");
            return 0;
        }
        self.go_on(now, after, fable, false)
    }

    /// The person picked another account and its login is in place: the same as after Flare's own switch, with either
    /// setting on (owner, 2027-01-01). `room`: the new account has room, as far as is known: Flare picks one that has,
    /// the person can pick any. Without it each stop waits for the new account's reset, or for the next switch.
    pub fn switched_by_hand(&mut self, now: i64, after: i64, room: bool, fable: bool) -> usize {
        if room {
            return self.go_on(now, after, fable, true);
        }
        self.switched = None;
        let on = self.on;
        for (tab, w) in &mut self.waits {
            if matches!(w.state, State::Sending { .. } | State::Handled) {
                continue;
            }
            w.wait_again(on, now);
            self.notes.push((tab.clone(), "no-room"));
        }
        0
    }

    /// The person took the last switch back: no tab goes on for that, and a line under way is taken back. Each stop that
    /// was not used waits as before the switch, for the reset or for the next switch.
    pub fn undone(&mut self, now: i64) {
        self.switched = None;
        let on = self.on;
        for (tab, w) in self.waits.iter_mut().filter(|(_, w)| w.live()) {
            if matches!(w.state, State::Sending { .. }) {
                w.state = State::Handled;
            } else {
                w.wait_again(on, now);
            }
            self.notes.push((tab.clone(), "undone"));
        }
    }

    fn go_on(&mut self, now: i64, after: i64, fable: bool, by_hand: bool) -> usize {
        self.switched = Some(Switched {
            at: now,
            after,
            fable,
            by_hand,
        });
        let mut go = 0;
        for (tab, w) in &mut self.waits {
            if matches!(w.state, State::Sending { .. } | State::Handled) {
                continue;
            }
            if w.fable && !fable {
                if by_hand {
                    w.wait_again(self.on, now);
                } else {
                    w.state = State::Handled;
                }
                self.notes.push((tab.clone(), "no-room-fable"));
                continue;
            }
            w.state = State::Ready {
                proof: now,
                from: now + after,
            };
            w.switched = true;
            w.by_hand = by_hand;
            go += 1;
            self.notes.push((tab.clone(), "account-switched"));
        }
        go
    }

    /// A usage reading of the account in use that came at `at`. `room`: it proves room in both limits
    /// ([`crate::usage_api::shows_room`]); a limit missing from `r` can also be one that could not be read. True when it
    /// shows that a limit a tab waited for is over.
    pub fn reading(&mut self, r: &Report, room: bool, at: i64) -> bool {
        let mut over = false;
        let on = self.on;
        let fable = (r.models.iter().flatten())
            .find(|m| m.id() == FABLE)
            .and_then(|m| m.limit);
        for (tab, w) in &mut self.waits {
            let spent: Vec<Limit> = [r.five_hour, r.weekly, fable.filter(|_| w.fable)]
                .into_iter()
                .flatten()
                .filter(|l| l.used.round() >= f32::from(crate::auto_switch::LIMIT_PCT))
                .collect();
            // The last of the spent limits to reset is the one that holds the tab.
            let reset = spent.iter().map(|l| l.resets_at).filter(|&t| t > at).max();
            match (w.state, reset) {
                (State::NeedReset, Some(reset)) if at > w.stopped_at => {
                    w.state = State::Waiting { reset };
                    self.notes.push((tab.clone(), "reset-known"));
                }
                (State::Waiting { reset: old }, Some(reset)) if reset > old => {
                    w.state = State::Waiting { reset };
                }
                (State::Ready { .. }, Some(reset)) => {
                    w.state = if on.reset && !w.hidden {
                        State::Waiting { reset }
                    } else {
                        State::Held
                    };
                    w.switched = false;
                    self.notes.push((tab.clone(), "spent-again"));
                }
                (State::Held, None)
                    if room && spent.is_empty() && at >= w.stopped_at + ROOM_AGAIN_S =>
                {
                    w.state = State::Handled;
                    self.notes.push((tab.clone(), "limit-over"));
                }
                // A limit still at 100% whose reset is behind is an old number: no proof.
                (State::Waiting { reset }, None) if room && at >= reset && spent.is_empty() => {
                    w.state = State::Ready {
                        proof: at,
                        from: reset + AFTER_RESET_S,
                    };
                    self.notes.push((tab.clone(), "room-again"));
                    over = true;
                }
                _ => {}
            }
        }
        over
    }

    /// The usage call is needed: a stop has no reset time yet, or a reset passed and no reading has proved it. Between
    /// the two nothing is asked.
    pub fn wants_reading(&self, now: i64) -> bool {
        self.waits.values().any(|w| match w.state {
            State::NeedReset => true,
            State::Waiting { reset } => now >= reset,
            _ => false,
        })
    }

    /// When the window looks again by itself; None when nothing waits for a time.
    pub fn next_at(&self, now: i64) -> Option<i64> {
        self.waits
            .values()
            .filter_map(|w| match w.state {
                State::NeedReset => Some(w.stopped_at + RESET_UNKNOWN_S),
                State::Waiting { reset } => {
                    let times = [reset, reset + AFTER_RESET_S, reset + OVERDUE_S];
                    times.into_iter().find(|&t| t > now)
                }
                State::Ready { from, .. } if now < from => Some(from),
                State::Ready { .. } => Some(now + LOOK_AGAIN_S),
                State::Held | State::Sending { .. } | State::Handled => None,
            })
            .min()
    }

    /// A tab waits, or its line is under way.
    pub fn active(&self) -> bool {
        self.waits.values().any(Wait::live)
    }

    /// This turn of `tab` needs nothing more: its screen is not read for it again.
    pub fn settled(&self, tab: &str, prompt_hooks: u64) -> bool {
        self.waits
            .get(tab)
            .is_some_and(|w| w.prompt_hooks == prompt_hooks && !w.live())
    }

    /// The runner took the line for `tab`.
    pub fn sending(&mut self, tab: &str) {
        if let Some(w) = self.waits.get_mut(tab)
            && let State::Ready { proof, .. } = w.state
        {
            w.state = State::Sending { proof };
        }
    }

    /// The line of `tab` may still go in.
    pub fn is_sending(&self, tab: &str) -> bool {
        self.waits
            .get(tab)
            .is_some_and(|w| matches!(w.state, State::Sending { .. }))
    }

    /// The runner let the line of `tab` go. `again`: nothing was typed, so it is tried again in a while.
    pub fn line_done(&mut self, tab: &str, again: bool, now: i64) {
        if let Some(w) = self.waits.get_mut(tab)
            && let State::Sending { proof } = w.state
        {
            w.state = if again {
                State::Ready {
                    proof,
                    from: now + RETRY_S,
                }
            } else {
                State::Handled
            };
        }
    }

    /// The person took the wait of `tab` back.
    pub fn cancel(&mut self, tab: &str) {
        if let Some(w) = self.waits.get_mut(tab).filter(|w| w.live()) {
            w.state = State::Handled;
            self.notes.push((tab.to_string(), "cancelled"));
        }
    }

    /// No stop that waits now is continued.
    pub fn cancel_all(&mut self, why: &'static str) {
        self.switched = None;
        for (tab, w) in self.waits.iter_mut().filter(|(_, w)| w.live()) {
            w.state = State::Handled;
            self.notes.push((tab.clone(), why));
        }
    }

    /// What `tab` shows of its wait.
    pub fn view(&self, tab: &str, now: i64) -> Option<View> {
        match self.waits.get(tab)?.state {
            State::NeedReset => Some(View::NoReset),
            State::Waiting { reset } if now < reset + AFTER_RESET_S => {
                Some(View::At(reset + AFTER_RESET_S))
            }
            State::Waiting { .. } | State::Ready { .. } | State::Sending { .. } => Some(View::Soon),
            State::Held | State::Handled => None,
        }
    }

    pub fn take_notes(&mut self) -> Vec<(String, &'static str)> {
        std::mem::take(&mut self.notes)
    }
}

/// A tab on this machine as the messages about pull requests see it. The sessions other machines opened here are among
/// them: they are never told, but their agents count.
#[derive(Clone, Copy, Debug)]
pub struct PullTab<'a> {
    pub tab: &'a str,
    /// What GitHub last said of the branch in its folder. None: not known.
    pub answer: Option<&'a (PrKey, Answer)>,
    /// An agent of any kind is there.
    pub agent: bool,
    /// It can be told: a local Claude of this window in a known session, not stopped on a failure, with messages left in
    /// its [`Tally`].
    pub ok: bool,
    pub working: bool,
    /// How many prompts its hooks reported: a turn can start and end between two looks.
    pub prompt_hooks: u64,
}

/// When a tab's agent last worked.
#[derive(Clone, Copy, Debug)]
struct Rest {
    /// The last time it was seen working (Unix seconds), or the first time the tab was seen.
    at: i64,
    working: bool,
    prompt_hooks: u64,
}

/// What a tab would be told now.
#[derive(Clone, Debug)]
struct Pull {
    key: PrKey,
    facts: PrFacts,
    news: News,
}

/// The news of pull requests on its way to the tabs.
#[derive(Debug, Default)]
pub struct PullNews {
    on: bool,
    ledger: Ledger,
    /// Every branch each tab was on, so a branch left for a moment keeps what was told of it.
    keys: HashMap<String, HashSet<PrKey>>,
    rests: HashMap<String, Rest>,
    /// The tabs whose tick the person took away. Kept until Flare closes.
    muted: HashSet<String>,
    /// Not tried again in a tab before this time.
    again: HashMap<String, i64>,
    ready: BTreeMap<String, Pull>,
    /// The runner has the line: what it tells.
    sending: HashMap<String, Pull>,
}

fn pull_line(n: News) -> FixedLine {
    FixedLine::PullRequest {
        number: n.number,
        checks: n.checks,
        conflict: n.conflict,
        review: n.review,
    }
}

impl PullNews {
    /// The switch, as the last step had it.
    pub fn on(&self) -> bool {
        self.on
    }

    /// Takes the tabs as they are now, and with them GitHub's newest answers. The answer: the tabs that may be told now,
    /// and the line for each. Off, everything but the ticks is forgotten: on again starts from the next answer.
    pub fn step(&mut self, on: bool, tabs: &[PullTab], now: i64) -> Vec<(String, FixedLine)> {
        if !on {
            *self = PullNews {
                muted: std::mem::take(&mut self.muted),
                ..PullNews::default()
            };
            return Vec::new();
        }
        self.on = true;
        let mut agents: HashMap<&PrKey, usize> = HashMap::new();
        for t in tabs {
            let r = self.rests.entry(t.tab.to_string()).or_insert(Rest {
                at: now,
                working: t.working,
                prompt_hooks: t.prompt_hooks,
            });
            if t.working || r.working || r.prompt_hooks != t.prompt_hooks {
                r.at = now;
            }
            // The clock can step back: a time ahead of it counts as now.
            r.at = r.at.min(now);
            r.working = t.working;
            r.prompt_hooks = t.prompt_hooks;
            if let Some((key, answer)) = t.answer {
                self.ledger.see(key, answer);
                let known = self.keys.entry(t.tab.to_string()).or_default();
                if !known.contains(key) {
                    known.insert(key.clone());
                }
                if t.agent {
                    *agents.entry(key).or_default() += 1;
                }
            }
        }
        for at in self.again.values_mut() {
            *at = (*at).min(now + RETRY_S);
        }
        self.ready.clear();
        for t in tabs.iter().filter(|t| t.ok && !self.muted.contains(t.tab)) {
            // Two agents on one branch: which of them it is for cannot be known.
            if let Some((key, Answer { pr: Some(pr) })) = t.answer
                && agents.get(key) == Some(&1)
                && let Some(rest) = self.rests.get(t.tab)
                && let Some(news) = self.ledger.news(key, pr, rest.at)
            {
                self.ready.insert(
                    t.tab.to_string(),
                    Pull {
                        key: key.clone(),
                        facts: pr.clone(),
                        news,
                    },
                );
            }
        }
        self.ready
            .iter()
            .filter(|(tab, _)| !self.sending.contains_key(*tab) && self.due_at(tab, now) <= now)
            .map(|(tab, p)| (tab.clone(), pull_line(p.news)))
            .collect()
    }

    /// The first moment this tab could be told.
    fn due_at(&self, tab: &str, now: i64) -> i64 {
        let rest = match self.rests.get(tab) {
            // Looked at again meanwhile: the end of the turn sets the real time.
            Some(r) if r.working => now + RETRY_S,
            Some(r) => r.at + REST_S,
            None => now,
        };
        rest.max(self.again.get(tab).copied().unwrap_or(rest))
    }

    /// When the window looks again by itself; None when no tab has news.
    pub fn next_at(&self, now: i64) -> Option<i64> {
        self.ready
            .keys()
            .filter(|tab| !self.sending.contains_key(*tab))
            .map(|tab| {
                let at = self.due_at(tab, now);
                if at > now { at } else { now + RETRY_S }
            })
            .min()
    }

    /// The runner was asked to tell `tab`. `started`: it took the line; else the tab is not safe to type in yet.
    pub fn asked(&mut self, tab: &str, started: bool, now: i64) {
        if !started {
            self.again.insert(tab.to_string(), now + RETRY_S);
        } else if let Some(p) = self.ready.get(tab) {
            self.sending.insert(tab.to_string(), p.clone());
        }
    }

    /// The line under way in `tab` still says what is new there.
    pub fn still(&self, tab: &str, line: FixedLine) -> bool {
        self.sending.contains_key(tab)
            && self
                .ready
                .get(tab)
                .is_some_and(|p| pull_line(p.news) == line)
    }

    /// The runner let the line of `tab` go. `again`: nothing was typed, so it is tried again in a while. Otherwise it is
    /// told, also when the words stay in the box without their Enter.
    pub fn line_done(&mut self, tab: &str, again: bool, now: i64) {
        let Some(p) = self.sending.remove(tab) else {
            return;
        };
        if again {
            self.again.insert(tab.to_string(), now + RETRY_S);
        } else {
            self.ledger.told(&p.key, &p.facts);
            self.ready.remove(tab);
        }
    }

    pub fn muted(&self, tab: &str) -> bool {
        self.muted.contains(tab)
    }

    /// The person ticked or unticked the messages of `tab`.
    pub fn flip_mute(&mut self, tab: &str) {
        if !self.muted.remove(tab) {
            self.muted.insert(tab.to_string());
        }
    }

    /// The pull request `tab` is to be told of.
    pub fn view(&self, tab: &str) -> Option<NonZeroU32> {
        self.ready.get(tab).map(|p| p.news.number)
    }

    /// The tab closed.
    pub fn forget(&mut self, tab: &str) {
        self.rests.remove(tab);
        self.muted.remove(tab);
        self.again.remove(tab);
        self.ready.remove(tab);
        self.sending.remove(tab);
        if self.keys.remove(tab).is_some() {
            let keys = &self.keys;
            self.ledger.keep(|k| keys.values().any(|s| s.contains(k)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_796_000_000;
    const RESET: i64 = T0 + 3_600;
    const OFF: Modes = Modes {
        reset: false,
        switch: false,
    };
    const RESETS: Modes = Modes {
        reset: true,
        switch: false,
    };
    const SWITCHES: Modes = Modes {
        reset: false,
        switch: true,
    };
    const BOTH: Modes = Modes {
        reset: true,
        switch: true,
    };

    fn stop() -> Stop {
        Stop {
            tab: "a".into(),
            ok: true,
            hidden: false,
            old_turn: false,
            session: Some("s1".into()),
            prompt_hooks: 1,
            typed: 4,
            box_up: true,
            fable: false,
        }
    }

    fn lim(used: f32, resets_at: i64) -> Option<Limit> {
        Some(Limit { used, resets_at })
    }

    fn five(used: f32, resets_at: i64) -> Report {
        Report {
            five_hour: lim(used, resets_at),
            weekly: lim(20.0, T0 + 400_000),
            models: None,
        }
    }

    /// A stop at [`T0`] with the switch on.
    fn stopped(s: &Stop) -> LimitWaits {
        let mut w = LimitWaits::new(RESETS);
        assert!(w.step(RESETS, std::slice::from_ref(s), T0).is_empty());
        w
    }

    /// The same, its reset time known.
    fn waiting(s: &Stop) -> LimitWaits {
        let mut w = stopped(s);
        assert!(!w.reading(&five(100.0, RESET), false, T0 + 5));
        assert_eq!(w.view("a", T0 + 5), Some(View::At(RESET + AFTER_RESET_S)));
        w
    }

    /// The same, its reset passed and proved: due from [`RESET`] + [`AFTER_RESET_S`].
    fn ready(s: &Stop) -> LimitWaits {
        let mut w = waiting(s);
        assert!(w.reading(&five(2.0, RESET + 18_000), true, RESET + 5));
        w
    }

    fn step(w: &mut LimitWaits, s: &Stop, now: i64) -> bool {
        !w.step(RESETS, std::slice::from_ref(s), now).is_empty()
    }

    #[test]
    fn a_stop_with_no_window_at_100_is_never_continued() {
        let s = stop();
        let mut w = stopped(&s);
        assert_eq!(w.view("a", T0), Some(View::NoReset));
        assert!(!w.reading(&five(99.0, RESET), true, T0 + 5));
        assert!(!w.reading(&Report::default(), true, T0 + 125));
        assert!(!step(&mut w, &s, T0 + RESET_UNKNOWN_S - 1));
        assert!(w.active());
        assert!(!step(&mut w, &s, T0 + RESET_UNKNOWN_S));
        assert!(!w.active(), "given up");
        // A limit that is spent later is not this stop's.
        w.reading(&five(100.0, RESET), false, T0 + RESET_UNKNOWN_S + 5);
        assert!(!step(&mut w, &s, T0 + RESET_UNKNOWN_S + 10));
        assert!(!w.active());
    }

    #[test]
    fn the_later_of_two_spent_windows_counts() {
        let mut w = stopped(&stop());
        let r = Report {
            five_hour: lim(100.0, RESET),
            weekly: lim(100.0, RESET + 9_000),
            models: None,
        };
        w.reading(&r, false, T0 + 5);
        assert_eq!(
            w.view("a", T0 + 5),
            Some(View::At(RESET + 9_000 + AFTER_RESET_S))
        );
    }

    #[test]
    fn a_reading_from_before_the_stop_is_not_used() {
        let mut w = stopped(&stop());
        w.reading(&five(100.0, RESET), false, T0);
        w.reading(&five(100.0, RESET), false, T0 - 30);
        assert_eq!(w.view("a", T0 + 5), Some(View::NoReset));
    }

    #[test]
    fn nothing_is_sent_before_a_reading_after_the_reset_shows_room() {
        let s = stop();
        let mut w = waiting(&s);
        assert!(!step(&mut w, &s, RESET + 600), "the time alone is no proof");
        assert!(
            !w.reading(&five(2.0, RESET), true, RESET - 1),
            "before the reset"
        );
        assert!(
            !w.reading(&five(100.0, RESET), false, RESET + 1),
            "an old number"
        );
        assert!(!step(&mut w, &s, RESET + 600));
        assert!(w.reading(&five(2.0, RESET + 18_000), true, RESET + 5));
        assert!(
            !step(&mut w, &s, RESET + AFTER_RESET_S - 1),
            "a minute after"
        );
        assert!(step(&mut w, &s, RESET + AFTER_RESET_S));
    }

    /// The account answers null for a window that has not started again: that is room.
    #[test]
    fn a_window_that_has_not_started_again_is_room() {
        let s = stop();
        let mut w = waiting(&s);
        assert!(w.reading(&Report::default(), true, RESET + 5));
        assert!(step(&mut w, &s, RESET + AFTER_RESET_S));
    }

    /// A limit that is there but could not be read is missing from the report too: no proof.
    #[test]
    fn a_reading_that_proves_no_room_keeps_the_tab_waiting() {
        let s = stop();
        let mut w = waiting(&s);
        assert!(!w.reading(&Report::default(), false, RESET + 5));
        assert!(!step(&mut w, &s, RESET + 600));
        assert!(w.active() && w.wants_reading(RESET + 600));
    }

    #[test]
    fn a_later_reset_moves_the_wait() {
        let s = stop();
        let mut w = waiting(&s);
        assert!(!w.reading(&five(100.0, RESET + 7_200), false, RESET + 5));
        assert_eq!(
            w.view("a", RESET + 5),
            Some(View::At(RESET + 7_200 + AFTER_RESET_S))
        );
        assert!(!step(&mut w, &s, RESET + 600));
        // Also when the room is gone again before the line went in.
        let mut w = ready(&s);
        w.reading(&five(100.0, RESET + 18_000), false, RESET + 30);
        assert!(!step(&mut w, &s, RESET + 600));
        assert!(w.active());
    }

    #[test]
    fn a_new_prompt_a_typed_key_or_another_session_cancels() {
        let s = stop();
        // A new prompt: the tab is not stopped any more.
        let mut w = ready(&s);
        assert!(w.step(RESETS, &[], RESET + 600).is_empty());
        assert!(!w.active());
        for (what, now_is) in [
            (
                "a key",
                Stop {
                    typed: 5,
                    ..s.clone()
                },
            ),
            (
                "another session",
                Stop {
                    session: Some("s2".into()),
                    ..s.clone()
                },
            ),
            (
                "not the same Claude",
                Stop {
                    ok: false,
                    ..s.clone()
                },
            ),
        ] {
            let mut w = ready(&s);
            assert!(!step(&mut w, &now_is, RESET + 600), "{what}");
            assert!(!w.active(), "{what}");
            assert!(!step(&mut w, &s, RESET + 700), "{what}: for good");
        }
        let mut w = ready(&s);
        w.cancel("a");
        assert!(!step(&mut w, &s, RESET + 600));
        let mut w = ready(&s);
        w.cancel_all("account");
        assert!(!step(&mut w, &s, RESET + 600));
        assert_eq!(w.view("a", RESET + 600), None);
    }

    #[test]
    fn a_key_on_claudes_limit_menu_does_not_cancel() {
        let menu = Stop {
            box_up: false,
            ..stop()
        };
        let mut w = waiting(&menu);
        // The key and the box it brought back come in one step.
        let answered = Stop {
            typed: 5,
            box_up: true,
            ..stop()
        };
        step(&mut w, &answered, T0 + 60);
        assert!(w.active());
        assert!(w.reading(&five(2.0, RESET + 18_000), true, RESET + 5));
        assert!(step(&mut w, &answered, RESET + 60));
        // The next one is typed at the box.
        let typed = Stop {
            typed: 6,
            ..answered
        };
        assert!(!step(&mut w, &typed, RESET + 70));
        assert!(!w.active());
    }

    #[test]
    fn one_stop_gets_one_message() {
        let s = stop();
        let mut w = ready(&s);
        assert!(step(&mut w, &s, RESET + 60));
        w.sending("a");
        // Flare's own words count as typed: they do not cancel their own line.
        let own = Stop {
            typed: s.typed + 1,
            ..s.clone()
        };
        assert!(!step(&mut w, &own, RESET + 61), "it is under way");
        assert!(w.is_sending("a"));
        w.line_done("a", false, RESET + 62);
        assert!(!step(&mut w, &own, RESET + 600));
        assert!(!w.active());
        // The next turn that stops is a new stop, also when its prompt and its stop came in one batch.
        let next = Stop {
            prompt_hooks: 2,
            ..s
        };
        step(&mut w, &next, RESET + 700);
        assert_eq!(w.view("a", RESET + 700), Some(View::NoReset));
    }

    #[test]
    fn a_line_that_was_not_typed_is_tried_again_after_a_minute() {
        let s = stop();
        let mut w = ready(&s);
        assert!(step(&mut w, &s, RESET + 60));
        w.sending("a");
        w.line_done("a", true, RESET + 65);
        assert!(!step(&mut w, &s, RESET + 65 + RETRY_S - 1));
        assert!(step(&mut w, &s, RESET + 65 + RETRY_S));
    }

    #[test]
    fn three_in_a_row_then_none_until_someone_types() {
        let mut t = Tally::default();
        for i in 0..3 {
            assert!(!t.full("a", 10 + 2 * i), "{i}");
            t.sent("a", 10 + 2 * i);
        }
        assert!(t.full("a", 15), "the last Enter is not counted yet");
        assert!(t.full("a", 16));
        assert!(!t.full("b", 16), "each tab has its own");
        assert!(!t.full("a", 17), "someone typed");
        t.sent("a", 17);
        assert!(!t.full("a", 19), "it starts over");
        t.forget("a");
        assert!(!t.full("a", 0));
    }

    #[test]
    fn a_stop_from_before_the_switch_is_left_alone() {
        let s = stop();
        let mut w = LimitWaits::new(OFF);
        assert!(w.step(OFF, std::slice::from_ref(&s), T0).is_empty());
        step(&mut w, &s, T0 + 10);
        assert!(w.on() && !w.active());
        w.reading(&five(100.0, RESET), false, T0 + 15);
        w.reading(&five(2.0, RESET + 18_000), true, RESET + 5);
        assert!(!step(&mut w, &s, RESET + 600));
        // Off drops a wait, and on again does not bring it back.
        let mut w = ready(&s);
        w.step(OFF, &[], RESET + 30);
        assert!(!w.active() && !w.on());
        assert!(!step(&mut w, &s, RESET + 600));
        assert!(!w.active());
    }

    #[test]
    fn a_wait_past_its_window_is_dropped() {
        let s = stop();
        let mut w = ready(&s);
        assert!(step(&mut w, &s, RESET + 5 + SEND_WINDOW_S - 1));
        assert!(!step(&mut w, &s, RESET + 5 + SEND_WINDOW_S));
        assert!(!w.active());
        let mut w = waiting(&s);
        step(&mut w, &s, RESET + OVERDUE_S - 1);
        assert!(w.active());
        step(&mut w, &s, RESET + OVERDUE_S);
        assert!(!w.active(), "a day late");
    }

    #[test]
    fn no_reading_is_asked_for_between_the_stop_and_the_reset() {
        let s = stop();
        let w = stopped(&s);
        assert!(w.wants_reading(T0));
        assert_eq!(w.next_at(T0), Some(T0 + RESET_UNKNOWN_S));
        let w = waiting(&s);
        assert!(!w.wants_reading(T0 + 10) && !w.wants_reading(RESET - 1));
        assert_eq!(w.next_at(T0 + 10), Some(RESET));
        assert!(w.wants_reading(RESET));
        let w = ready(&s);
        assert!(!w.wants_reading(RESET + 10));
        assert_eq!(w.next_at(RESET + 10), Some(RESET + AFTER_RESET_S));
        let mut w = LimitWaits::new(RESETS);
        assert!(!w.wants_reading(T0));
        assert_eq!(w.next_at(T0), None);
        step(&mut w, &Stop { ok: false, ..s }, T0);
        assert_eq!(w.next_at(T0), None, "nothing waits");
    }

    #[test]
    fn a_fable_limit_counts_only_for_a_fable_tab() {
        let r = Report {
            models: Some(vec![crate::usage_feed::ModelLimit {
                name: "Fable".into(),
                limit: lim(100.0, RESET),
            }]),
            ..five(40.0, T0 + 9_000)
        };
        let mut w = stopped(&stop());
        w.reading(&r, true, T0 + 5);
        assert_eq!(w.view("a", T0 + 5), Some(View::NoReset));
        let mut w = stopped(&Stop {
            fable: true,
            ..stop()
        });
        w.reading(&r, true, T0 + 5);
        assert_eq!(w.view("a", T0 + 5), Some(View::At(RESET + AFTER_RESET_S)));
        assert!(!w.reading(&r, true, RESET + 5), "still at 100%");
    }

    /// Rule 1666's clock: one that steps back never holds a wait for longer than its own time.
    #[test]
    fn a_clock_that_steps_back_holds_no_wait_for_longer() {
        let s = stop();
        let mut w = stopped(&s);
        step(&mut w, &s, T0 - 5_000);
        step(&mut w, &s, T0 - 5_000 + RESET_UNKNOWN_S);
        assert!(!w.active());
        let mut w = ready(&s);
        step(&mut w, &s, RESET - 5_000);
        step(&mut w, &s, RESET - 5_000 + SEND_WINDOW_S);
        assert!(!w.active());
    }

    /// `s` stopped at [`T0`] with the settings `on`.
    fn stopped_in(on: Modes, s: &Stop) -> LimitWaits {
        let mut w = LimitWaits::new(on);
        assert!(w.step(on, std::slice::from_ref(s), T0).is_empty());
        w
    }

    fn goes(w: &mut LimitWaits, on: Modes, s: &Stop, now: i64) -> bool {
        !w.step(on, std::slice::from_ref(s), now).is_empty()
    }

    #[test]
    fn an_account_switch_continues_the_stopped_tab_once() {
        for on in [SWITCHES, BOTH] {
            let s = stop();
            let mut w = stopped_in(on, &s);
            assert_eq!(w.wants_reading(T0), on.reset, "only the reset asks");
            assert_eq!(w.account_switched(T0 + 20, AFTER_SWITCH_S, true), 1);
            assert_eq!(w.view("a", T0 + 20), Some(View::Soon));
            assert_eq!(w.next_at(T0 + 20), Some(T0 + 20 + AFTER_SWITCH_S));
            assert!(!goes(&mut w, on, &s, T0 + 19 + AFTER_SWITCH_S), "Undo");
            assert!(goes(&mut w, on, &s, T0 + 20 + AFTER_SWITCH_S));
            w.sending("a");
            w.line_done("a", false, T0 + 40);
            // Neither a reset nor another switch brings this stop back.
            w.reading(&five(100.0, RESET), false, T0 + 50);
            w.reading(&five(2.0, RESET + 18_000), true, RESET + 5);
            assert!(!goes(&mut w, on, &s, RESET + 600));
            assert_eq!(w.account_switched(RESET + 700, AFTER_SWITCH_S, true), 0);
            assert!(!goes(&mut w, on, &s, RESET + 800));
            // The next turn that stops on the new account is a new stop: it waits.
            let next = Stop {
                prompt_hooks: 2,
                ..s
            };
            assert!(!goes(&mut w, on, &next, RESET + 900));
            assert!(w.active());
        }
    }

    #[test]
    fn an_account_switch_continues_no_tab_that_was_used_or_whose_switch_was_undone() {
        let s = stop();
        for now_is in [
            Stop {
                typed: 5,
                ..s.clone()
            },
            Stop {
                session: Some("s2".into()),
                ..s.clone()
            },
            Stop {
                ok: false,
                ..s.clone()
            },
        ] {
            let mut w = stopped_in(SWITCHES, &s);
            goes(&mut w, SWITCHES, &now_is, T0 + 5);
            assert_eq!(w.account_switched(T0 + 20, AFTER_SWITCH_S, true), 0);
            assert!(!goes(&mut w, SWITCHES, &now_is, T0 + 60));
        }
        // A new turn: the tab is not stopped any more.
        let mut w = stopped_in(SWITCHES, &s);
        w.step(SWITCHES, &[], T0 + 5);
        assert_eq!(w.account_switched(T0 + 20, AFTER_SWITCH_S, true), 0);
        // The account changed another way: a removal, or the old move.
        let mut w = stopped_in(SWITCHES, &s);
        w.account_switched(T0 + 20, AFTER_SWITCH_S, true);
        w.cancel_all("account");
        assert!(!goes(&mut w, SWITCHES, &s, T0 + 60));
        assert_eq!(w.account_switched(T0 + 400, AFTER_SWITCH_S, true), 0);
        // One from before the setting went on.
        let mut w = LimitWaits::new(OFF);
        w.step(OFF, std::slice::from_ref(&s), T0);
        w.step(SWITCHES, std::slice::from_ref(&s), T0 + 10);
        assert_eq!(w.account_switched(T0 + 20, AFTER_SWITCH_S, true), 0);
        // The setting is off.
        let mut w = stopped_in(RESETS, &s);
        assert_eq!(w.account_switched(T0 + 20, AFTER_SWITCH_S, true), 0);
        assert!(!w.active());
    }

    /// The owner, 2027-01-01: a switch by hand continues a stopped tab with either setting on, and the wait ends only
    /// when both are off.
    #[test]
    fn a_switch_by_hand_continues_the_stopped_tab_with_either_setting() {
        let s = stop();
        for on in [RESETS, SWITCHES, BOTH] {
            let mut w = stopped_in(on, &s);
            assert_eq!(w.switched_by_hand(T0 + 20, AFTER_SWITCH_S, true, true), 1);
            assert!(!goes(&mut w, on, &s, T0 + 19 + AFTER_SWITCH_S));
            assert!(goes(&mut w, on, &s, T0 + 20 + AFTER_SWITCH_S));
            w.sending("a");
            w.line_done("a", false, T0 + 40);
            assert_eq!(w.switched_by_hand(T0 + 90, AFTER_SWITCH_S, true, true), 0);
        }
        for left in [RESETS, SWITCHES] {
            let mut w = stopped_in(BOTH, &s);
            w.switched_by_hand(T0 + 20, AFTER_SWITCH_S, true, true);
            assert!(goes(&mut w, left, &s, T0 + 60));
            goes(&mut w, OFF, &s, T0 + 61);
            assert!(!w.active());
        }
        let fable = Stop { fable: true, ..s };
        let mut w = stopped_in(BOTH, &fable);
        assert_eq!(w.switched_by_hand(T0 + 20, AFTER_SWITCH_S, true, false), 0);
        assert!(!goes(&mut w, BOTH, &fable, T0 + 60));
        // The next pick has room for it.
        assert_eq!(w.switched_by_hand(T0 + 90, AFTER_SWITCH_S, true, true), 1);
    }

    /// Rule 1862: an Undo types nothing and ends no wait: the next switch continues the tab, or the reset does. A tab used
    /// meanwhile, and a line under way, are over.
    #[test]
    fn after_an_undo_the_tab_waits_as_before() {
        let s = stop();
        for on in [RESETS, SWITCHES, BOTH] {
            let undone = || {
                let mut w = stopped_in(on, &s);
                w.switched_by_hand(T0 + 20, AFTER_SWITCH_S, true, true);
                w.undone(T0 + 25);
                w
            };
            let mut w = undone();
            assert!(!goes(&mut w, on, &s, T0 + 60));
            assert_eq!(w.switched_by_hand(T0 + 90, AFTER_SWITCH_S, true, true), 1);
            assert!(goes(&mut w, on, &s, T0 + 90 + AFTER_SWITCH_S));
            w.sending("a");
            w.undone(T0 + 101);
            assert!(!w.is_sending("a") && !w.active());

            let mut w = undone();
            w.reading(&five(100.0, RESET), false, T0 + 80);
            let waits = on.reset.then_some(View::At(RESET + AFTER_RESET_S));
            assert_eq!(w.view("a", T0 + 90), waits);

            let mut w = undone();
            let used = Stop {
                typed: s.typed + 1,
                ..s.clone()
            };
            goes(&mut w, on, &used, T0 + 60);
            assert_eq!(w.switched_by_hand(T0 + 90, AFTER_SWITCH_S, true, true), 0);
        }
    }

    /// The person can pick an account that is at its limit too: nothing goes in before that one has room.
    #[test]
    fn a_switch_by_hand_to_a_spent_account_gets_no_line() {
        let s = stop();
        for on in [RESETS, SWITCHES, BOTH] {
            let mut w = stopped_in(on, &s);
            // The old account's reset is known: it is not the new one's.
            w.reading(&five(100.0, T0 + 100), false, T0 + 5);
            assert_eq!(w.switched_by_hand(T0 + 20, AFTER_SWITCH_S, false, true), 0);
            assert!(!goes(&mut w, on, &s, T0 + 60));
            w.reading(&five(100.0, RESET), false, T0 + 65);
            let waits = on.reset.then_some(View::At(RESET + AFTER_RESET_S));
            assert_eq!(w.view("a", T0 + 70), waits);
            assert!(!goes(&mut w, on, &s, T0 + 400));
            // The next switch, to one with room.
            assert_eq!(w.switched_by_hand(T0 + 500, AFTER_SWITCH_S, true, true), 1);
        }
    }

    /// A call of the old login can end a moment after the switch: its turn is older than the switch.
    #[test]
    fn a_stop_just_after_the_switch_goes_on_only_when_its_turn_is_older() {
        let late = Stop {
            old_turn: true,
            ..stop()
        };
        let mut w = LimitWaits::new(SWITCHES);
        w.account_switched(T0, AFTER_SWITCH_S, true);
        assert!(!goes(&mut w, SWITCHES, &late, T0 + 3));
        assert!(goes(&mut w, SWITCHES, &late, T0 + AFTER_SWITCH_S));
        for (what, s, at) in [
            ("a new turn", stop(), T0 + 3),
            ("too late", late.clone(), T0 + LATE_STOP_S),
        ] {
            let mut w = LimitWaits::new(SWITCHES);
            w.account_switched(T0, AFTER_SWITCH_S, true);
            assert!(!goes(&mut w, SWITCHES, &s, at), "{what}");
            assert!(!goes(&mut w, SWITCHES, &s, at + 60), "{what}");
            assert!(w.active(), "{what}: it waits for the next switch");
        }
    }

    /// The new account is spent before the line went in: the tab waits for the next switch, or for the reset.
    #[test]
    fn a_new_account_that_is_spent_too_gets_no_line() {
        let s = stop();
        for (on, hidden) in [(SWITCHES, false), (BOTH, true), (BOTH, false)] {
            let s = Stop {
                hidden,
                ..s.clone()
            };
            let mut w = stopped_in(on, &s);
            w.account_switched(T0 + 20, AFTER_SWITCH_S, true);
            w.reading(&five(100.0, RESET), false, T0 + 25);
            assert!(!goes(&mut w, on, &s, T0 + 60));
            assert!(w.active());
            let waits = (on.reset && !hidden).then_some(View::At(RESET + AFTER_RESET_S));
            assert_eq!(w.view("a", T0 + 60), waits);
            assert_eq!(w.account_switched(T0 + 330, AFTER_SWITCH_S, true), 1);
            assert!(goes(&mut w, on, &s, T0 + 340));
        }
    }

    #[test]
    fn a_fable_tab_goes_on_only_where_fable_has_room() {
        let s = Stop {
            fable: true,
            ..stop()
        };
        let mut w = stopped_in(SWITCHES, &s);
        assert_eq!(w.account_switched(T0 + 20, AFTER_SWITCH_S, false), 0);
        assert!(!goes(&mut w, SWITCHES, &s, T0 + 60) && !w.active());
        let mut w = stopped_in(SWITCHES, &stop());
        assert_eq!(w.account_switched(T0 + 20, AFTER_SWITCH_S, false), 1);
    }

    /// A stop of the server's own short limit, or one whose limit is over, is no part of a later switch.
    #[test]
    fn a_stop_whose_limit_is_over_is_let_go() {
        let s = stop();
        let mut w = stopped_in(SWITCHES, &s);
        w.reading(&five(98.0, RESET), true, T0 + 30);
        assert!(w.active(), "the reading may lag");
        w.reading(&five(98.0, RESET), false, T0 + ROOM_AGAIN_S);
        assert!(w.active(), "no proof");
        w.reading(&five(98.0, RESET), true, T0 + ROOM_AGAIN_S);
        assert_eq!(w.account_switched(T0 + 600, AFTER_SWITCH_S, true), 0);
    }

    #[test]
    fn a_setting_that_goes_off_ends_only_its_own_waits() {
        let s = stop();
        // The reset's time is never known: the switch may still come.
        let mut w = stopped_in(BOTH, &s);
        goes(&mut w, BOTH, &s, T0 + RESET_UNKNOWN_S);
        assert!(w.active() && w.view("a", T0 + RESET_UNKNOWN_S).is_none());
        let mut w = stopped_in(BOTH, &s);
        w.reading(&five(100.0, RESET), false, T0 + 5);
        goes(&mut w, SWITCHES, &s, T0 + 10);
        assert!(w.active() && !w.wants_reading(RESET + 5));
        assert_eq!(w.account_switched(T0 + 20, AFTER_SWITCH_S, true), 1);
        goes(&mut w, RESETS, &s, T0 + 25);
        assert!(!w.active());
        let mut w = stopped_in(BOTH, &s);
        goes(&mut w, RESETS, &s, T0 + 10);
        assert!(w.wants_reading(T0 + 10), "the reset still comes");
    }

    fn branch(name: &str) -> PrKey {
        PrKey {
            owner: "owner".into(),
            repo: "repo".into(),
            branch: name.into(),
        }
    }

    fn checks(branch_name: &str, failed: bool) -> (PrKey, Answer) {
        let pr = PrFacts {
            number: NonZeroU32::new(12).unwrap(),
            head: "0123456789abcdef0123456789abcdef01234567".into(),
            draft: false,
            checks_failed: failed,
            conflict: Some(false),
            heard: Vec::new(),
        };
        (branch(branch_name), Answer { pr: Some(pr) })
    }

    fn on<'a>(tab: &'a str, answer: &'a (PrKey, Answer)) -> PullTab<'a> {
        PullTab {
            tab,
            answer: Some(answer),
            agent: true,
            ok: true,
            working: false,
            prompt_hooks: 1,
        }
    }

    #[test]
    fn a_branch_left_for_a_moment_keeps_what_was_told_until_the_tab_closes() {
        let (good, bad, main) = (
            checks("feat/x", false),
            checks("feat/x", true),
            checks("main", false),
        );
        let mut p = PullNews::default();
        assert!(p.step(true, &[on("a", &good)], T0).is_empty());
        assert!(p.step(true, &[on("a", &main)], T0 + 20).is_empty());
        assert_eq!(p.step(true, &[on("a", &bad)], T0 + 40).len(), 1);
        // The tab closed: another one there starts from its first answer.
        p.forget("a");
        assert!(p.step(true, &[on("b", &bad)], T0 + 60).is_empty());
        assert!(p.step(true, &[on("b", &bad)], T0 + 90).is_empty());
    }

    #[test]
    fn news_waits_until_the_agent_has_rested() {
        let (good, bad) = (checks("feat/x", false), checks("feat/x", true));
        let mut p = PullNews::default();
        p.step(true, &[on("a", &good)], T0);
        let busy = PullTab {
            working: true,
            ..on("a", &bad)
        };
        assert!(p.step(true, &[busy], T0 + 100).is_empty());
        assert_eq!(p.view("a"), NonZeroU32::new(12));
        assert_eq!(p.next_at(T0 + 100), Some(T0 + 100 + RETRY_S));
        assert!(p.step(true, &[on("a", &bad)], T0 + 110).is_empty());
        assert_eq!(p.next_at(T0 + 110), Some(T0 + 110 + REST_S));
        assert!(p.step(true, &[on("a", &bad)], T0 + 109 + REST_S).is_empty());
        // A whole turn between two looks starts the rest anew.
        let turned = PullTab {
            prompt_hooks: 2,
            ..on("a", &bad)
        };
        assert!(p.step(true, &[turned], T0 + 110 + REST_S).is_empty());
        assert_eq!(p.step(true, &[turned], T0 + 110 + 2 * REST_S).len(), 1);
        // A clock that steps back holds it for no longer than a rest.
        assert!(p.step(true, &[turned], T0).is_empty());
        assert_eq!(p.step(true, &[turned], T0 + REST_S).len(), 1);
    }
}
