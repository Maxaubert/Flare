//! Remote Control comes back after an account switch (rule 2232). Claude Code turns it off within seconds when the
//! computer signs in to another claude.ai account. The sessions that had it on right before get it back, and no others.
//!
//! Pure: the window hands in what it reads of each tab and the time, and starts the job. The typing is
//! [`crate::remote_control::RcRunner`]'s alone, whose slash row has the last word: where Remote Control is on after all,
//! no Enter goes in, so nothing here can turn it off.

use std::collections::BTreeMap;

use crate::remote_control::Outcome;

/// Claude reads off for this long before it is turned on: Claude may do that again by itself.
pub const STAND_MS: u64 = 3_000;
/// Where nothing on the screen says it, Claude has this long to stop it. Then the slash row is asked.
pub const SETTLE_MS: u64 = 20_000;
/// A session at rest that could not be helped for this long is left alone.
pub const GIVE_UP_MS: u64 = 10 * 60_000;
/// The line after a usage limit waits at most this long for Remote Control, which goes first.
pub const LINE_WAIT_MS: u64 = 45_000;
/// A session that went off this long before another program's switch was noticed was on right before it.
pub const LATELY_MS: u64 = 60_000;

/// What the screen and the hooks say now, with what is from before the switch left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    On,
    Off,
    /// It connects, or says that it failed: Claude is at it.
    Busy,
    /// The person turned it off in Claude since the switch.
    TurnedOff,
    /// Nothing says it.
    Unread,
}

/// A noted tab as it is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tab {
    /// Claude is there.
    Here {
        session: Option<String>,
        seen: Seen,
        /// Claude works, or asks something.
        working: bool,
    },
    /// A job's command is still in its box: nothing is started there before that job is over.
    Typed,
    /// On its way to the new account the old way (rule 1544): its Claude ends and the same session starts again.
    Moving,
    /// The tab closed, or its Claude ended.
    Gone,
}

#[derive(Clone, Debug)]
struct Back {
    session: String,
    /// The switch, or the last time the tab was seen moving.
    at: u64,
    until: u64,
    off_since: Option<u64>,
    was_off: bool,
    /// Its job runs.
    running: bool,
    /// Its job could press no Enter and only takes its command back: the other tabs do not wait for it.
    held_up: bool,
}

/// The sessions that are to get Remote Control back.
#[derive(Debug, Default)]
pub struct RcBack {
    tabs: BTreeMap<String, Back>,
    /// For the log: a tab and one fixed word.
    notes: Vec<(String, &'static str)>,
}

impl RcBack {
    /// The account changed. `on`: the tabs that had it on right before, with their sessions. Those that still wait from
    /// the switch before this one wait on, as if they had been on.
    pub fn switched(&mut self, on: Vec<(String, String)>, now: u64) {
        for (tab, session) in on {
            self.notes.push((tab.clone(), "noted"));
            let b = Back {
                session,
                at: now,
                until: now,
                off_since: None,
                was_off: false,
                running: false,
                held_up: false,
            };
            self.tabs.insert(tab, b);
        }
        for b in self.tabs.values_mut() {
            b.at = now;
            b.until = now + GIVE_UP_MS;
            b.off_since = None;
            b.was_off = false;
            // What it typed was for the account before.
            b.running = false;
            b.held_up = false;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn tabs(&self) -> Vec<String> {
        self.tabs.keys().cloned().collect()
    }

    pub fn waits(&self, tab: &str) -> bool {
        self.tabs.contains_key(tab)
    }

    /// The account changed less than [`SETTLE_MS`] ago: a hook's word can be from before Claude stopped it.
    pub fn settling(&self, tab: &str, now: u64) -> bool {
        self.tabs.get(tab).is_some_and(|b| now < b.at + SETTLE_MS)
    }

    /// The line after a usage limit waits for this tab's Remote Control.
    pub fn goes_first(&self, tab: &str, now: u64) -> bool {
        self.tabs
            .get(tab)
            .is_some_and(|b| now < b.at + LINE_WAIT_MS)
    }

    /// The person decides for this tab from now on, or it is no longer meant.
    pub fn drop_tab(&mut self, tab: &str, why: &'static str) {
        if self.tabs.remove(tab).is_some() {
            self.notes.push((tab.to_string(), why));
        }
    }

    /// Takes the noted tabs as they are. The answer: those whose Remote Control may be turned on now. None while a job
    /// runs: a new account can ask something first, and then it asks once.
    pub fn step(&mut self, now: u64, look: &dyn Fn(&str) -> Tab) -> Vec<String> {
        let mut ready = Vec::new();
        let mut over = Vec::new();
        for (tab, b) in self.tabs.iter_mut().filter(|(_, b)| !b.running) {
            let (session, seen, working) = match look(tab) {
                Tab::Gone => {
                    over.push((tab.clone(), "gone"));
                    continue;
                }
                Tab::Typed => {
                    b.until = now + GIVE_UP_MS;
                    b.off_since = None;
                    continue;
                }
                Tab::Moving => {
                    b.at = now;
                    b.until = now + GIVE_UP_MS;
                    continue;
                }
                Tab::Here {
                    session,
                    seen,
                    working,
                } => (session, seen, working),
            };
            if session.as_ref().is_some_and(|s| *s != b.session) {
                over.push((tab.clone(), "other-session"));
                continue;
            }
            match seen {
                Seen::TurnedOff => {
                    over.push((tab.clone(), "turned-off"));
                    continue;
                }
                Seen::On if b.was_off => {
                    over.push((tab.clone(), "on-again"));
                    continue;
                }
                Seen::Off => {
                    b.off_since.get_or_insert(now);
                    b.was_off = true;
                }
                Seen::On | Seen::Busy | Seen::Unread => b.off_since = None,
            }
            // A session at work gets it when it rests, however long that takes.
            if working {
                b.until = now + GIVE_UP_MS;
                continue;
            }
            if now >= b.until {
                over.push((tab.clone(), "gave-up"));
                continue;
            }
            let due = match (seen, b.off_since) {
                (Seen::Off, Some(t)) => now >= t + STAND_MS,
                (Seen::Unread, _) => now >= b.at + SETTLE_MS,
                _ => false,
            };
            if due && session.is_some() {
                ready.push(tab.clone());
            }
        }
        for (tab, why) in over {
            self.drop_tab(&tab, why);
        }
        if self.tabs.values().any(|b| b.running) {
            ready.clear();
        }
        ready
    }

    /// The runner took the job for `tab`.
    pub fn started(&mut self, tab: &str) {
        if let Some(b) = self.tabs.get_mut(tab) {
            b.running = true;
        }
    }

    /// The job of `tab` only waits for Claude to rest, to take its command back.
    pub fn held_up(&mut self, tab: &str) {
        if let Some(b) = self.tabs.get_mut(tab).filter(|b| b.running) {
            b.running = false;
            b.held_up = true;
        }
    }

    /// The runner let a job go. One try for each tab, and a new one where the command was only taken back; Claude's first question about Remote Control is the person's to
    /// answer, so no other tab is made to ask it.
    pub fn job_done(&mut self, tab: &str, why: Outcome) {
        let Some(b) = self.tabs.get_mut(tab) else {
            return;
        };
        let held_up = std::mem::take(&mut b.held_up);
        if !(b.running || held_up) || (held_up && why == Outcome::TakenBack) {
            return;
        }
        self.tabs.remove(tab);
        if why == Outcome::Dialog {
            for tab in self.tabs() {
                self.drop_tab(&tab, "asks-first");
            }
        }
    }

    pub fn take_notes(&mut self) -> Vec<(String, &'static str)> {
        std::mem::take(&mut self.notes)
    }
}

/// Which sessions were on lately: the switch of another program is noticed only after it was made.
#[derive(Debug, Default)]
pub struct OnLately(BTreeMap<String, (String, Option<u64>)>);

impl OnLately {
    /// `on`: what a look read in `tab`; `turned_off`: by the person.
    pub fn saw(&mut self, tab: &str, session: Option<&str>, on: bool, turned_off: bool, now: u64) {
        match (session, on) {
            (Some(s), true) => {
                self.0.insert(tab.to_string(), (s.to_string(), None));
            }
            (Some(s), false) if !turned_off => {
                if let Some((was, off)) = self.0.get_mut(tab) {
                    if was == s {
                        off.get_or_insert(now);
                    } else {
                        self.0.remove(tab);
                    }
                }
            }
            _ => self.forget(tab),
        }
    }

    pub fn forget(&mut self, tab: &str) {
        self.0.remove(tab);
    }

    /// The tabs that are on, or went off in the last [`LATELY_MS`], with their sessions.
    pub fn list(&self, now: u64) -> Vec<(String, String)> {
        self.0
            .iter()
            .filter(|(_, (_, off))| off.is_none_or(|t| now <= t + LATELY_MS))
            .map(|(tab, (s, _))| (tab.clone(), s.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here(seen: Seen) -> Tab {
        Tab::Here {
            session: Some("s1".into()),
            seen,
            working: false,
        }
    }

    fn working(seen: Seen) -> Tab {
        Tab::Here {
            session: Some("s1".into()),
            seen,
            working: true,
        }
    }

    fn noted(tabs: &[&str]) -> RcBack {
        let mut b = RcBack::default();
        let on = tabs.iter().map(|t| (t.to_string(), "s1".to_string()));
        b.switched(on.collect(), 0);
        b
    }

    fn step(b: &mut RcBack, now: u64, t: &Tab) -> bool {
        !b.step(now, &|_| t.clone()).is_empty()
    }

    /// Rule 2232: off on the screen is the proof; what still says on, and a Claude at it, is waited for.
    #[test]
    fn it_is_turned_on_once_off_has_stood_for_a_moment() {
        let mut b = noted(&["a"]);
        assert!(!step(&mut b, 100, &here(Seen::On)), "not stopped yet");
        assert!(!step(&mut b, 60_000, &here(Seen::On)));
        assert!(!step(&mut b, 61_000, &here(Seen::Off)));
        assert!(!step(&mut b, 62_000, &here(Seen::Busy)), "Claude is at it");
        assert!(!step(&mut b, 63_000, &here(Seen::Off)));
        assert!(!step(&mut b, 62_999 + STAND_MS, &here(Seen::Off)));
        assert!(step(&mut b, 63_000 + STAND_MS, &here(Seen::Off)));
        // Claude turned it on again itself.
        let mut b = noted(&["a"]);
        step(&mut b, 100, &here(Seen::Off));
        assert!(!step(&mut b, 200, &here(Seen::On)));
        assert!(b.is_empty());
    }

    /// Rule 2232: with nothing that says it, the slash row is asked once Claude had its time.
    #[test]
    fn with_nothing_to_read_the_slash_row_is_asked_after_a_while() {
        let mut b = noted(&["a"]);
        assert!(!step(&mut b, SETTLE_MS - 1, &here(Seen::Unread)));
        assert!(step(&mut b, SETTLE_MS, &here(Seen::Unread)));
    }

    /// Rule 2232: a session at work waits until it rests, one at rest is given up after a while.
    #[test]
    fn a_session_at_work_waits_and_one_at_rest_is_given_up() {
        let mut b = noted(&["a"]);
        let hours = 3 * 3_600_000;
        assert!(!step(&mut b, 1_000, &working(Seen::Off)));
        assert!(!step(&mut b, hours, &working(Seen::Off)));
        assert!(step(&mut b, hours + 10, &here(Seen::Off)));
        assert!(!step(&mut b, hours + GIVE_UP_MS, &here(Seen::Off)));
        assert!(b.is_empty());
    }

    /// Rule 2232: the person's own word and the end of the session win.
    #[test]
    fn the_person_and_the_end_of_the_session_win() {
        let other = Tab::Here {
            session: Some("s2".into()),
            seen: Seen::Off,
            working: false,
        };
        for t in [here(Seen::TurnedOff), Tab::Gone, other] {
            let mut b = noted(&["a"]);
            assert!(!step(&mut b, 60_000, &t) && b.is_empty(), "{t:?}");
        }
        let mut b = noted(&["a"]);
        b.drop_tab("a", "person");
        assert!(b.is_empty());
    }

    /// Rule 2232: another switch meanwhile starts the wait again, for a tab whose job runs too.
    #[test]
    fn another_switch_starts_the_wait_again() {
        let mut b = noted(&["a"]);
        step(&mut b, 0, &here(Seen::Off));
        assert!(step(&mut b, STAND_MS, &here(Seen::Off)));
        b.started("a");
        b.switched(Vec::new(), 10_000);
        b.job_done("a", Outcome::Done);
        assert!(!step(&mut b, 10_000, &here(Seen::Off)));
        assert!(step(&mut b, 10_000 + STAND_MS, &here(Seen::Off)));
    }

    /// Rule 2232: one job at a time, one try each, and a first question is asked once.
    #[test]
    fn one_tab_after_the_other_and_a_first_question_ends_it() {
        let mut b = noted(&["a", "b", "c"]);
        b.step(0, &|_| here(Seen::Off));
        assert_eq!(b.step(STAND_MS, &|_| here(Seen::Off)).len(), 3);
        b.started("a");
        assert!(b.step(5_000, &|_| here(Seen::Off)).is_empty());
        b.job_done("a", Outcome::GaveUp);
        assert_eq!(b.step(6_000, &|_| here(Seen::Off)), ["b", "c"]);
        b.started("b");
        b.job_done("b", Outcome::Dialog);
        assert!(b.is_empty());
    }

    /// Rule 2232: a tab that moves the old way waits for its new Claude.
    #[test]
    fn a_moving_tab_waits_for_its_new_claude() {
        let mut b = noted(&["a"]);
        assert!(!step(&mut b, 2 * GIVE_UP_MS, &Tab::Moving));
        let unnamed = Tab::Here {
            session: None,
            seen: Seen::Unread,
            working: false,
        };
        assert!(!step(&mut b, 2 * GIVE_UP_MS + SETTLE_MS, &unnamed));
        assert!(step(
            &mut b,
            2 * GIVE_UP_MS + SETTLE_MS,
            &here(Seen::Unread)
        ));
    }

    /// Rule 2232: another program's switch is noticed late, so what went off shortly before counts as on.
    #[test]
    fn what_went_off_lately_was_on_before_the_switch() {
        let mut l = OnLately::default();
        l.saw("a", Some("s1"), true, false, 0);
        l.saw("b", Some("s1"), false, false, 0);
        l.saw("c", Some("s1"), true, false, 0);
        l.saw("c", Some("s1"), false, true, 10);
        l.saw("d", Some("s1"), true, false, 0);
        l.saw("d", Some("s2"), false, false, 10);
        let a = [("a".to_string(), "s1".to_string())];
        assert_eq!(l.list(900_000), a, "nothing was seen since");
        l.saw("a", Some("s1"), false, false, 1_000_000);
        l.saw("a", Some("s1"), false, false, 1_000_050);
        assert_eq!(l.list(1_000_000 + LATELY_MS), a);
        assert!(l.list(1_000_001 + LATELY_MS).is_empty());
    }
}
