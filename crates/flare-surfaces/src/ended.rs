//! When an agent that stopped is worth a desktop notification. Pure: the window says which tabs show the Finished or
//! Failed mark, which tab is in front and whether the window has the keyboard; this says which notifications to show
//! now, and when to ask again. Questions have their own notifier (`notify`).
//!
//! The rules:
//! - Three kinds (finished, failed, stopped at a usage limit), each with its own switch. A switch counts only if it was
//!   on from the moment the agent stopped until the notification is due: turned on in the middle, it tells nothing.
//! - An end is an EPISODE: it starts when the tab gets the mark and ends when the mark goes, or turns from Finished
//!   into a problem or back. One notification at most for each.
//! - None while the person is looking: the tab is in front AND the window has the keyboard. An end that was ever in
//!   view that way is seen, and never told later.
//! - It waits [`SETTLE_MS`] first. A new turn, a question or a look in that time cancels it, and the kind is read when
//!   the wait is over, since the reason of a failure can arrive just after the failure.
//! - Quick turns are one RUN: an end within [`RUN_GAP_MS`] of the last one of a tab that was told adds nothing. Only a
//!   run told as finished that then stops with a problem says so once more, [`RUN_GAP_MS`] after the first at the
//!   earliest. A look at the tab ends its run.
//! - The words are fixed: the tab's name and one sentence. Nothing of the turn is ever in it.

use std::collections::HashMap;

use crate::notify::{TITLE_MAX, Toast, one_line};

/// How long an end must stand before it is told.
pub const SETTLE_MS: u64 = 3_000;
/// Ends no further apart than this are one run, and a run's second notification comes this long after its first.
pub const RUN_GAP_MS: u64 = 60_000;

/// How an agent's work ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndKind {
    Finished,
    /// It stopped with an error.
    Failed,
    /// It stopped at its usage limit.
    Limit,
}

impl EndKind {
    fn is_problem(self) -> bool {
        self != Self::Finished
    }
}

/// A tab whose agent has stopped, by its mark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ended {
    pub tab: String,
    /// The tab's name as the strip shows it.
    pub name: String,
    /// "Claude", "Codex", "Antigravity".
    pub agent: String,
    pub kind: EndKind,
}

/// The three switches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EndsOn {
    pub finished: bool,
    pub failed: bool,
    pub limit: bool,
}

impl EndsOn {
    fn has(self, kind: EndKind) -> bool {
        match kind {
            EndKind::Finished => self.finished,
            EndKind::Failed => self.failed,
            EndKind::Limit => self.limit,
        }
    }

    /// A problem's kind can still change while it waits, so either of its two switches keeps it waiting.
    fn may_tell(self, problem: bool) -> bool {
        if problem {
            self.failed || self.limit
        } else {
            self.finished
        }
    }

    fn and(self, other: Self) -> Self {
        Self {
            finished: self.finished && other.finished,
            failed: self.failed && other.failed,
            limit: self.limit && other.limit,
        }
    }
}

/// What the window says on each look.
pub struct EndLook<'a> {
    pub now: u64,
    pub on: EndsOn,
    /// The tab in front (a shell tab), if any.
    pub front: Option<&'a str>,
    /// The window has the keyboard (not minimised, not behind another app).
    pub focused: bool,
}

#[derive(Debug)]
struct Episode {
    began: u64,
    /// Failed or Limit, not Finished.
    problem: bool,
    /// The switches that were on all the time since it began.
    on: EndsOn,
    /// When it is told, if it still stands then.
    due: u64,
    /// Told, or decided against: either way, not again in this episode.
    done: bool,
}

/// A tab's quick turns since a notification about it.
#[derive(Debug)]
struct Run {
    /// When its last end began.
    ended: u64,
    /// When its last notification was shown.
    told: u64,
    /// A problem was told: nothing more in this run.
    problem: bool,
}

/// The notifier's memory: the ends that stand now, and the runs that were told a short while ago.
#[derive(Debug, Default)]
pub struct EndNotifier {
    episodes: HashMap<String, Episode>,
    runs: HashMap<String, Run>,
}

impl EndNotifier {
    pub fn new() -> Self {
        Self::default()
    }

    /// The tabs whose agent has stopped now. Returns the notifications to show, in the order of `ended`.
    pub fn update(&mut self, look: &EndLook<'_>, ended: &[Ended]) -> Vec<Toast> {
        let now = look.now;
        let seen = look.front.filter(|_| look.focused);
        if let Some(tab) = seen {
            self.runs.remove(tab);
        }
        self.episodes.retain(|tab, ep| {
            ended
                .iter()
                .any(|e| &e.tab == tab && e.kind.is_problem() == ep.problem)
        });
        self.runs
            .retain(|_, run| now.saturating_sub(run.ended) <= RUN_GAP_MS);
        let mut out = Vec::new();
        for e in ended {
            let ep = self
                .episodes
                .entry(e.tab.clone())
                .or_insert_with(|| begin(look, e.kind.is_problem(), self.runs.get_mut(&e.tab)));
            ep.on = ep.on.and(look.on);
            if seen == Some(e.tab.as_str()) || !ep.on.may_tell(ep.problem) {
                ep.done = true;
            }
            if ep.done || now < ep.due {
                continue;
            }
            ep.done = true;
            if ep.on.has(e.kind) {
                let run = Run {
                    ended: ep.began,
                    told: now,
                    problem: ep.problem,
                };
                self.runs.insert(e.tab.clone(), run);
                out.push(toast_of(e));
            }
        }
        out
    }

    /// When to look again (an end is waiting to be told), or None.
    pub fn next_due(&self) -> Option<u64> {
        self.episodes
            .values()
            .filter(|ep| !ep.done)
            .map(|ep| ep.due)
            .min()
    }

    /// A tab went away: what was known of it goes too.
    pub fn forget(&mut self, tab: &str) {
        self.episodes.remove(tab);
        self.runs.remove(tab);
    }

    /// Nothing to look at. A run counts: a look at its tab must still reach [`EndNotifier::update`] to end it, though
    /// no tab shows a mark then.
    pub fn is_idle(&self) -> bool {
        self.episodes.is_empty() && self.runs.is_empty()
    }

    /// Ends that have not been decided (the e2e probe and the tests read it).
    pub fn waiting(&self) -> usize {
        self.episodes.values().filter(|ep| !ep.done).count()
    }
}

/// A new episode. One that joins the tab's run moves the run's end along, and is told only as its first problem.
fn begin(look: &EndLook<'_>, problem: bool, run: Option<&mut Run>) -> Episode {
    let mut due = look.now + SETTLE_MS;
    let mut done = false;
    if let Some(run) = run {
        run.ended = look.now;
        due = due.max(run.told + RUN_GAP_MS);
        done = run.problem || !problem;
    }
    Episode {
        began: look.now,
        problem,
        on: look.on,
        due,
        done,
    }
}

fn toast_of(e: &Ended) -> Toast {
    let title = one_line(&e.name, TITLE_MAX);
    let title = if title.is_empty() {
        e.agent.clone()
    } else {
        title
    };
    let what = match e.kind {
        EndKind::Finished => "finished",
        EndKind::Failed => "stopped with an error",
        EndKind::Limit => "stopped at its usage limit",
    };
    Toast {
        tab: e.tab.clone(),
        title,
        body: format!("{} {what}.", e.agent),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use EndKind::{Failed, Finished, Limit};

    const ALL: EndsOn = EndsOn {
        finished: true,
        failed: true,
        limit: true,
    };

    fn end(tab: &str, kind: EndKind) -> Ended {
        Ended {
            tab: tab.into(),
            name: format!("name of {tab}"),
            agent: "Claude".into(),
            kind,
        }
    }

    /// Every switch on, the person on tab "a" with the window active.
    fn away(now: u64) -> EndLook<'static> {
        EndLook {
            now,
            on: ALL,
            front: Some("a"),
            focused: true,
        }
    }

    /// The person looks at tab "b".
    fn at_b(now: u64) -> EndLook<'static> {
        EndLook {
            front: Some("b"),
            ..away(now)
        }
    }

    fn with(now: u64, on: EndsOn) -> EndLook<'static> {
        EndLook { on, ..away(now) }
    }

    /// The bodies of what one update shows while the person is elsewhere.
    fn told(n: &mut EndNotifier, now: u64, ended: &[Ended]) -> Vec<String> {
        let out = n.update(&away(now), ended);
        out.into_iter().map(|t| t.body).collect()
    }

    /// A notifier that told tab "b" as finished at 3 s; its end began at 0.
    fn told_finished() -> EndNotifier {
        let mut n = EndNotifier::new();
        let b = [end("b", Finished)];
        assert!(told(&mut n, 0, &b).is_empty());
        assert_eq!(told(&mut n, SETTLE_MS, &b), ["Claude finished."]);
        n
    }

    #[test]
    fn a_finished_agent_out_of_sight_is_told_once_after_the_settle() {
        let mut n = EndNotifier::new();
        let b = [end("b", Finished)];
        assert!(n.update(&away(1_000), &b).is_empty());
        assert_eq!(n.next_due(), Some(4_000));
        assert_eq!(n.waiting(), 1);
        assert!(n.update(&away(3_999), &b).is_empty());
        let out = n.update(&away(4_000), &b);
        assert_eq!(
            out,
            [Toast {
                tab: "b".into(),
                title: "name of b".into(),
                body: "Claude finished.".into(),
            }]
        );
        for now in [4_001, 60_000, 200_000, 9_000_000] {
            assert!(n.update(&away(now), &b).is_empty(), "again at {now}");
            assert_eq!(n.next_due(), None);
        }
    }

    #[test]
    fn a_new_turn_inside_the_settle_cancels_it() {
        let mut n = EndNotifier::new();
        let b = [end("b", Finished)];
        assert!(told(&mut n, 0, &b).is_empty());
        assert!(told(&mut n, 2_000, &[]).is_empty());
        assert_eq!(n.next_due(), None);
        assert!(n.is_idle());
        // The next end waits its own whole settle.
        assert!(told(&mut n, 2_500, &b).is_empty());
        assert!(told(&mut n, 5_499, &b).is_empty());
        assert_eq!(told(&mut n, 5_500, &b).len(), 1);
    }

    #[test]
    fn nothing_while_looking_and_a_look_before_it_is_due_cancels_it() {
        let b = [end("b", Finished)];
        // In view from its first moment, then left.
        let mut n = EndNotifier::new();
        assert!(n.update(&at_b(0), &b).is_empty());
        assert_eq!(n.next_due(), None);
        assert!(told(&mut n, 10_000, &b).is_empty());
        // Looked at in the settle, then left with the mark still up.
        let mut n = EndNotifier::new();
        assert!(told(&mut n, 0, &b).is_empty());
        assert!(n.update(&at_b(1_000), &b).is_empty());
        assert_eq!(n.next_due(), None);
        assert!(told(&mut n, 10_000, &b).is_empty());
        // Looked at in the very moment it is due.
        let mut n = EndNotifier::new();
        assert!(told(&mut n, 0, &b).is_empty());
        assert!(n.update(&at_b(SETTLE_MS), &b).is_empty());
        assert!(told(&mut n, 10_000, &b).is_empty());
    }

    #[test]
    fn an_unfocused_window_is_told_even_for_the_tab_in_front() {
        let mut n = EndNotifier::new();
        let b = [end("b", Finished)];
        let behind = |now| EndLook {
            focused: false,
            ..at_b(now)
        };
        assert!(n.update(&behind(0), &b).is_empty());
        assert_eq!(n.update(&behind(SETTLE_MS), &b).len(), 1);
    }

    #[test]
    fn each_kind_has_its_own_switch() {
        for bits in 0..8u8 {
            let on = EndsOn {
                finished: bits & 1 != 0,
                failed: bits & 2 != 0,
                limit: bits & 4 != 0,
            };
            for (kind, wanted) in [
                (Finished, on.finished),
                (Failed, on.failed),
                (Limit, on.limit),
            ] {
                let mut n = EndNotifier::new();
                let b = [end("b", kind)];
                assert!(n.update(&with(0, on), &b).is_empty());
                let out = n.update(&with(SETTLE_MS, on), &b);
                assert_eq!(out.len(), usize::from(wanted), "{kind:?} with {on:?}");
                assert_eq!(n.next_due(), None);
            }
        }
    }

    #[test]
    fn with_every_switch_off_nothing_waits() {
        let mut n = EndNotifier::new();
        let both = [end("b", Finished), end("c", Failed)];
        assert!(n.update(&with(0, EndsOn::default()), &both).is_empty());
        assert_eq!(n.next_due(), None);
        assert_eq!(n.waiting(), 0);
    }

    #[test]
    fn an_end_that_came_with_its_switch_off_is_never_told_later() {
        let mut n = EndNotifier::new();
        let b = [end("b", Finished)];
        let off = EndsOn {
            finished: false,
            ..ALL
        };
        assert!(n.update(&with(0, off), &b).is_empty());
        assert!(told(&mut n, 1_000, &b).is_empty());
        assert!(told(&mut n, 10_000, &b).is_empty());
        // The next end is told.
        assert!(told(&mut n, 11_000, &[]).is_empty());
        assert!(told(&mut n, 12_000, &b).is_empty());
        assert_eq!(told(&mut n, 15_000, &b).len(), 1);
    }

    #[test]
    fn a_switch_turned_off_in_the_settle_cancels_it() {
        let mut n = EndNotifier::new();
        let b = [end("b", Failed)];
        let off = EndsOn {
            failed: false,
            ..ALL
        };
        assert!(told(&mut n, 0, &b).is_empty());
        assert!(n.update(&with(1_000, off), &b).is_empty());
        // On again before it is due: still quiet.
        assert!(told(&mut n, 2_000, &b).is_empty());
        assert!(told(&mut n, SETTLE_MS, &b).is_empty());
        assert_eq!(n.next_due(), None);
    }

    #[test]
    fn the_kind_that_arrives_late_is_the_one_told() {
        let (failed, limit) = ([end("b", Failed)], [end("b", Limit)]);
        let mut n = EndNotifier::new();
        assert!(told(&mut n, 0, &failed).is_empty());
        assert!(told(&mut n, 200, &limit).is_empty());
        assert_eq!(n.next_due(), Some(SETTLE_MS), "one episode, one wait");
        assert_eq!(
            told(&mut n, SETTLE_MS, &limit),
            ["Claude stopped at its usage limit."]
        );
        assert!(told(&mut n, 100_000, &limit).is_empty());

        let only_failed = EndsOn {
            failed: true,
            ..EndsOn::default()
        };
        let only_limit = EndsOn {
            limit: true,
            ..EndsOn::default()
        };
        for (on, wanted) in [(only_failed, 0), (only_limit, 1)] {
            let mut n = EndNotifier::new();
            assert!(n.update(&with(0, on), &failed).is_empty());
            assert!(n.update(&with(200, on), &limit).is_empty());
            let out = n.update(&with(SETTLE_MS, on), &limit);
            assert_eq!(out.len(), wanted, "{on:?}");
            assert_eq!(n.next_due(), None);
        }
    }

    #[test]
    fn quick_turns_in_a_row_give_one_alert() {
        let mut n = EndNotifier::new();
        let b = [end("b", Finished)];
        let mut count = 0;
        // Ten minutes of turns: ten seconds of work, ten seconds stopped.
        for s in 0..600 {
            let ended: &[Ended] = if s % 20 < 10 { &b } else { &[] };
            count += told(&mut n, s * 1_000, ended).len();
        }
        assert_eq!(count, 1);
        // The last end began at 580 s. One more than a minute after it is told again.
        assert!(told(&mut n, 640_001, &b).is_empty());
        assert_eq!(told(&mut n, 643_001, &b).len(), 1);
    }

    #[test]
    fn a_failure_after_a_told_finish_waits_a_minute_and_is_the_last() {
        let mut n = told_finished();
        let failed = [end("b", Failed)];
        assert!(told(&mut n, 10_000, &[]).is_empty());
        assert!(told(&mut n, 20_000, &failed).is_empty());
        assert_eq!(n.next_due(), Some(63_000));
        assert!(told(&mut n, 62_999, &failed).is_empty());
        assert_eq!(
            told(&mut n, 63_000, &failed),
            ["Claude stopped with an error."]
        );
        // Everything after it in the run is quiet, a problem too.
        assert!(told(&mut n, 64_000, &[]).is_empty());
        for (now, kind) in [(70_000, Limit), (100_000, Finished), (130_000, Failed)] {
            let b = [end("b", kind)];
            assert!(told(&mut n, now, &b).is_empty());
            assert_eq!(n.next_due(), None, "{kind:?}");
            assert!(told(&mut n, now + 20_000, &b).is_empty(), "{kind:?}");
            assert!(told(&mut n, now + 21_000, &[]).is_empty());
        }
    }

    #[test]
    fn a_failure_in_a_run_that_goes_on_is_not_told() {
        let mut n = told_finished();
        assert!(told(&mut n, 20_000, &[end("b", Failed)]).is_empty());
        // The agent works again before the minute is over.
        assert!(told(&mut n, 40_000, &[]).is_empty());
        assert_eq!(n.next_due(), None);
        assert!(told(&mut n, 63_000, &[]).is_empty());
    }

    #[test]
    fn a_finish_that_turns_into_a_failure_is_a_new_end() {
        // Before it was told: only the failure is, after its own settle.
        let mut n = EndNotifier::new();
        let failed = [end("b", Failed)];
        assert!(told(&mut n, 0, &[end("b", Finished)]).is_empty());
        assert!(told(&mut n, 1_000, &failed).is_empty());
        assert!(told(&mut n, SETTLE_MS, &failed).is_empty());
        assert_eq!(
            told(&mut n, 4_000, &failed),
            ["Claude stopped with an error."]
        );
        // After it was told: once more, a minute later.
        let mut n = told_finished();
        assert!(told(&mut n, 5_000, &failed).is_empty());
        assert_eq!(n.next_due(), Some(63_000));
        assert_eq!(told(&mut n, 63_000, &failed).len(), 1);
    }

    #[test]
    fn a_later_turn_or_a_look_starts_a_new_run() {
        let b = [end("b", Finished)];
        // Exactly a minute after the last end is still the run; a moment more is not.
        for (began, wanted) in [(RUN_GAP_MS, 0), (RUN_GAP_MS + 1, 1)] {
            let mut n = told_finished();
            assert!(told(&mut n, 4_000, &[]).is_empty());
            assert!(told(&mut n, began, &b).is_empty());
            assert_eq!(told(&mut n, began + SETTLE_MS, &b).len(), wanted, "{began}");
        }
        // A look while the agent works again, so no tab shows a mark.
        let mut n = told_finished();
        assert!(told(&mut n, 4_000, &[]).is_empty());
        assert!(!n.is_idle(), "the window must still report the look");
        assert!(n.update(&at_b(5_000), &[]).is_empty());
        assert!(n.is_idle());
        assert!(told(&mut n, 10_000, &b).is_empty());
        assert_eq!(told(&mut n, 13_000, &b).len(), 1);
        // A run that is over is not kept.
        let mut n = told_finished();
        assert!(told(&mut n, RUN_GAP_MS + 1, &[]).is_empty());
        assert!(n.is_idle());
    }

    #[test]
    fn two_tabs_are_told_apart() {
        let mut n = EndNotifier::new();
        let (b, c) = (end("b", Finished), end("c", Limit));
        assert!(told(&mut n, 0, std::slice::from_ref(&c)).is_empty());
        let both = [c, b];
        assert!(told(&mut n, 1_000, &both).is_empty());
        let out = n.update(&away(3_000), &both);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].tab, "c");
        assert_eq!(n.next_due(), Some(4_000));
        let out = n.update(&away(4_000), &both);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].tab, "b");
        // Due together: in the order they were given.
        let mut n = EndNotifier::new();
        assert!(told(&mut n, 0, &both).is_empty());
        let tabs: Vec<String> = n
            .update(&away(SETTLE_MS), &both)
            .into_iter()
            .map(|t| t.tab)
            .collect();
        assert_eq!(tabs, ["c", "b"]);
    }

    #[test]
    fn a_closed_tab_is_forgotten() {
        let mut n = EndNotifier::new();
        assert!(told(&mut n, 0, &[end("b", Finished)]).is_empty());
        n.forget("b");
        assert_eq!(n.next_due(), None);
        assert_eq!(n.waiting(), 0);
        assert!(n.is_idle());
        // Its run too.
        let mut n = told_finished();
        n.forget("b");
        assert!(n.is_idle());
    }

    #[test]
    fn the_words_are_fixed_and_the_title_is_one_clean_line() {
        let show = |name: &str, agent: &str, kind| {
            let mut n = EndNotifier::new();
            let e = [Ended {
                name: name.into(),
                agent: agent.into(),
                ..end("b", kind)
            }];
            assert!(n.update(&away(0), &e).is_empty());
            let mut out = n.update(&away(SETTLE_MS), &e);
            assert_eq!(out.len(), 1);
            out.remove(0)
        };
        assert_eq!(show("x", "Codex", Finished).body, "Codex finished.");
        assert_eq!(
            show("x", "Antigravity", Failed).body,
            "Antigravity stopped with an error."
        );
        assert_eq!(
            show("x", "Claude", Limit).body,
            "Claude stopped at its usage limit."
        );
        let t = show("bad\u{202e}name\r\nmore\u{200b}", "Claude", Finished);
        assert_eq!(t.title, "bad name more");
        assert_eq!(t.body, "Claude finished.");
        assert_eq!(show(" \u{200b}\n", "Codex", Finished).title, "Codex");
        let long = show(&"x".repeat(1_000), "Claude", Finished).title;
        assert_eq!(long.chars().count(), TITLE_MAX);
    }

    #[test]
    fn nothing_is_due_once_all_is_decided() {
        let mut n = EndNotifier::new();
        assert_eq!(n.next_due(), None);
        let all = [end("b", Finished), end("c", Failed), end("d", Limit)];
        assert!(told(&mut n, 0, &all).is_empty());
        assert_eq!(n.waiting(), 3);
        let due = n.next_due().expect("three wait");
        assert_eq!(told(&mut n, due, &all).len(), 3);
        assert_eq!(n.next_due(), None);
        assert_eq!(n.waiting(), 0);
        assert!(!n.is_idle(), "the marks still stand");
        assert!(told(&mut n, RUN_GAP_MS + 1, &[]).is_empty());
        assert!(n.is_idle());
    }
}
