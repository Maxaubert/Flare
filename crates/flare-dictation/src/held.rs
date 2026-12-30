//! "Wait, then send" (2026-12-15 spec, section 6): words for a tab whose agent asks a question wait in the copy that
//! owns the tab, and go in once the question is answered. Nothing is ever typed into a question.
//!
//! Pure: the clock and what the tab looks like come in, the decisions go out. `dictation_ctl.rs` runs the effects (the
//! poll timer, the delivery on the send worker, the copy, the toasts).
//!
//! One entry per tab. A second dictation for the same tab is joined to the held words with a blank line, so one
//! delivery and one Enter carry both. Every way a hold can end without a delivery (the tab closed, the agent ended or
//! changed, ten minutes, a cancel, a switch-off, a quit, a refused delivery) hands the words back exactly once, to be
//! copied (rule 224).

use crate::route::SEND_MAX;

/// Held words wait this long after the first hold, then they are copied with a warning (Max, Q5).
pub const HOLD_MS: f64 = 600_000.0;
/// How often a held tab is looked at.
pub const POLL_MS: u64 = 250;
/// "Answered": this many looks in a row with no question and an empty prompt (a chained question opens right after the
/// first, so one clear look is not enough).
pub const CLEAR_LOOKS: u8 = 2;
/// What separates two dictations joined into one hold: a blank line.
pub const WAITING_JOIN: &str = "\n\n";

/// How held words go in once the question is answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldMode {
    /// Picked from another app (or a lead): the checked send, words and one Enter.
    Send,
    /// Dictated inside Flare's window: one paste at the prompt, never Enter (rules 2 and 86).
    Place,
}

/// Words waiting for one tab.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    /// The tab's send id in this copy.
    pub tab: String,
    /// The tab's name as the strip shows it, for the toasts.
    pub label: String,
    /// The tab's agent: `claude`, `codex` or `agy`.
    pub agent: String,
    /// Who must still be there at the delivery: Claude's session id, or the agent's process (`codex:<pid>`).
    pub identity: Option<String>,
    pub text: String,
    pub mode: HoldMode,
    /// When the first words for this tab were held (the ten minutes count from here).
    pub since_ms: f64,
    /// Clear looks in a row.
    clear: u8,
    /// A delivery is out for these words: the poll leaves the entry alone until it answers.
    delivering: bool,
    /// Words held for this tab while its delivery was out: they wait again once it answers.
    more: Option<String>,
    /// Which delivery is out for these words: a late answer of an earlier one (cancelled, then held again) is not this.
    round: u64,
}

impl Held {
    pub fn new(
        tab: impl Into<String>,
        label: impl Into<String>,
        agent: impl Into<String>,
        identity: Option<String>,
        text: impl Into<String>,
        mode: HoldMode,
        since_ms: f64,
    ) -> Self {
        Held {
            tab: tab.into(),
            label: label.into(),
            agent: agent.into(),
            identity,
            text: text.into(),
            mode,
            since_ms,
            clear: 0,
            delivering: false,
            more: None,
            round: 0,
        }
    }

    /// Whether a delivery is out for it.
    pub fn delivering(&self) -> bool {
        self.delivering
    }

    /// The delivery out for these words (its answer names it).
    pub fn round(&self) -> u64 {
        self.round
    }
}

/// What a held tab looks like now (the host reads the tab's mark, its agent and its prompt box).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The tab has closed.
    Gone,
    /// Its agent exited, or another one runs there now (Claude's `/clear` or a resume, a new process).
    Ended,
    /// A question or a permission box is open, or (Codex, agy) a turn still runs.
    Asking,
    /// The prompt holds text the person typed: their words go first.
    Draft,
    /// No question and an empty prompt.
    Clear,
}

/// Why held words were handed back to be copied. Each has its own toast (spec 4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Closed,
    Ended,
    Timeout,
    Cancelled,
    Off,
    Quit,
    Refused,
}

/// What the host does next.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Deliver these words now (the entry stays, marked as out, until `answered`).
    Deliver(Held),
    /// These words will not be delivered: copy them and say why.
    Copy(Held, Why),
}

/// What a new hold did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holding {
    /// The words wait on their own.
    New,
    /// They were joined to the words already waiting for the tab.
    Joined,
    /// Joined, they would pass `SEND_MAX`: these new words are handed back to be copied, the held ones still wait.
    TooLong(String),
}

/// How a delivery ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivered {
    /// The words went in.
    Sent,
    /// A question opened again before the words went in (a chained question): they wait again.
    Again,
    /// The tab closed.
    Closed,
    /// The agent ended or changed.
    Ended,
    /// Refused (a draft appeared, the system says no agent, the words did not show, a menu or a vim mode).
    Refused,
}

/// Every hold of this copy, at most one per tab, in the order they were first held.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeldSends {
    list: Vec<Held>,
    /// The last delivery sent out (each gets the next number).
    rounds: u64,
}

impl HeldSends {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// How many tabs hold words.
    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn get(&self, tab: &str) -> Option<&Held> {
        self.list.iter().find(|h| h.tab == tab)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Held> {
        self.list.iter()
    }

    /// Holds `h`'s words for its tab, joined to any already held there.
    pub fn hold(&mut self, h: Held) -> Holding {
        let Some(old) = self.list.iter_mut().find(|o| o.tab == h.tab) else {
            self.list.push(h);
            return Holding::New;
        };
        let waiting = if old.delivering {
            old.more.as_deref().unwrap_or("")
        } else {
            old.text.as_str()
        };
        let joined = if waiting.is_empty() {
            h.text.clone()
        } else {
            format!("{waiting}{WAITING_JOIN}{}", h.text)
        };
        if joined.chars().count() > SEND_MAX {
            return Holding::TooLong(h.text);
        }
        // Words placed in the window never take an Enter: one of the two was dictated there, so none is pressed.
        if h.mode == HoldMode::Place {
            old.mode = HoldMode::Place;
        }
        if old.delivering {
            old.more = Some(joined);
        } else {
            old.text = joined;
            old.label = h.label;
        }
        Holding::Joined
    }

    /// One look at every hold that is not out for delivery. `look` is asked only for those.
    pub fn poll(&mut self, now_ms: f64, look: &mut dyn FnMut(&Held) -> Look) -> Vec<Step> {
        let mut steps = Vec::new();
        let mut keep = Vec::with_capacity(self.list.len());
        for mut h in std::mem::take(&mut self.list) {
            if h.delivering {
                keep.push(h);
                continue;
            }
            if now_ms - h.since_ms >= HOLD_MS {
                steps.push(Step::Copy(h, Why::Timeout));
                continue;
            }
            match look(&h) {
                Look::Gone => steps.push(Step::Copy(h, Why::Closed)),
                Look::Ended => steps.push(Step::Copy(h, Why::Ended)),
                Look::Asking | Look::Draft => {
                    h.clear = 0;
                    keep.push(h);
                }
                Look::Clear => {
                    h.clear += 1;
                    if h.clear >= CLEAR_LOOKS {
                        h.clear = 0;
                        h.delivering = true;
                        self.rounds += 1;
                        h.round = self.rounds;
                        steps.push(Step::Deliver(h.clone()));
                    }
                    keep.push(h);
                }
            }
        }
        self.list = keep;
        steps
    }

    /// The delivery `round` for `tab` answered. Returns the words to copy, if any; words held while it was out wait again
    /// (from `now_ms`). An answer for a tab no longer held (cancelled, switched off), or of an earlier delivery whose
    /// words were already handed back, does nothing.
    pub fn answered(&mut self, tab: &str, round: u64, how: Delivered, now_ms: f64) -> Vec<Step> {
        let Some(i) = self
            .list
            .iter()
            .position(|h| h.tab == tab && h.delivering && h.round == round)
        else {
            return Vec::new();
        };
        if how == Delivered::Again {
            let h = &mut self.list[i];
            h.delivering = false;
            h.clear = 0;
            if let Some(more) = h.more.take() {
                // The later words join the ones that went back to waiting; if that is too long they are kept apart.
                let joined = format!("{}{WAITING_JOIN}{more}", h.text);
                if joined.chars().count() > SEND_MAX {
                    let mut extra = h.clone();
                    extra.text = more;
                    return vec![Step::Copy(extra, Why::Refused)];
                }
                h.text = joined;
            }
            return Vec::new();
        }
        let mut h = self.list.remove(i);
        let more = h.more.take();
        let mut steps = Vec::new();
        let why = match how {
            Delivered::Sent | Delivered::Again => None,
            Delivered::Closed => Some(Why::Closed),
            Delivered::Ended => Some(Why::Ended),
            Delivered::Refused => Some(Why::Refused),
        };
        let gone = matches!(how, Delivered::Closed | Delivered::Ended);
        if let Some(why) = why {
            steps.push(Step::Copy(h.clone(), why));
        }
        if let Some(more) = more {
            if gone {
                // The tab or its agent is gone: the later words cannot wait for it either.
                let mut extra = h.clone();
                extra.text = more;
                steps.push(Step::Copy(extra, why.unwrap_or(Why::Closed)));
            } else {
                h.text = more;
                h.since_ms = now_ms;
                h.clear = 0;
                h.delivering = false;
                self.list.push(h);
            }
        }
        steps
    }

    /// Every hold ends now (a cancel, a switch-off, a quit): all of them are handed back to be copied, including one
    /// whose delivery is out (its answer then finds nothing and does nothing). The words a delivery carries and those
    /// held while it was out come back as one text.
    pub fn end_all(&mut self, why: Why) -> Vec<Step> {
        std::mem::take(&mut self.list)
            .into_iter()
            .map(|mut h| {
                if let Some(more) = h.more.take() {
                    h.text = format!("{}{WAITING_JOIN}{more}", h.text);
                }
                Step::Copy(h, why)
            })
            .collect()
    }

    /// All held words as one text, for the copy on quit (joined with a blank line).
    pub fn joined(steps: &[Step]) -> String {
        steps
            .iter()
            .filter_map(|s| match s {
                Step::Copy(h, _) => Some(h.text.as_str()),
                Step::Deliver(_) => None,
            })
            .collect::<Vec<_>>()
            .join(WAITING_JOIN)
    }
}

/// The toasts of "Wait, then send" (spec 4.1). Each is 3 to 8 words, the tab's name counted as one.
pub mod toast {
    use super::Why;

    /// Words are held for one tab.
    pub const HELD: &str = "Question open. Sends after you answer.";
    /// The close button's tooltip and accessible name.
    pub const CANCEL: &str = "Cancel and copy";
    pub const CANCELLED: &str = "Cancelled. Words copied.";
    pub const TIMEOUT: &str = "Question still open. Words copied.";
    pub const TOO_LONG: &str = "Too long to join. Copied.";
    /// agy's vim NORMAL mode cannot be seen (spec 5.4): a pick of an agy tab is copied.
    pub const AGY_GATE: &str = "Can't type into agy yet. Copied.";
    /// Words for a tab on another machine whose link is not up: copied at once.
    pub const NO_LINK: &str = "Not connected. Words copied.";
    /// A tab name longer than this is cut with an ellipsis in a toast, so the toast stays short.
    pub const NAME_MAX: usize = 24;
    /// "Sent to X" stays this long; another quiet toast `QUIET_MS`, a warning `WARN_MS` (the in-tab toast's times).
    pub const SENT_MS: u64 = 2200;
    pub const QUIET_MS: u64 = 2600;
    pub const WARN_MS: u64 = 12_000;

    /// Several tabs hold words.
    pub fn held(n: usize) -> String {
        if n <= 1 {
            HELD.to_string()
        } else {
            format!("{n} questions open. Sends after answers.")
        }
    }

    /// The tab's name, cut with an ellipsis past `NAME_MAX` characters.
    pub fn name(label: &str) -> String {
        if label.chars().count() <= NAME_MAX {
            return label.to_string();
        }
        let cut: String = label.chars().take(NAME_MAX - 1).collect();
        format!("{}\u{2026}", cut.trim_end())
    }

    pub fn sent(label: &str) -> String {
        format!("Sent to {}", name(label))
    }

    /// Why words were copied, as the toast says it, and whether it is a warning.
    pub fn copied(why: Why, label: &str) -> (String, bool) {
        let x = name(label);
        match why {
            Why::Closed => (format!("{x} closed. Words copied."), true),
            Why::Ended => (format!("{x} ended. Words copied."), true),
            Why::Timeout => (TIMEOUT.to_string(), true),
            Why::Cancelled => (CANCELLED.to_string(), false),
            Why::Refused => (format!("Not sent to {x}. Words copied."), true),
            // A switch-off and a quit say nothing of their own (rule 224: the words are on the clipboard).
            Why::Off | Why::Quit => (String::new(), false),
        }
    }

    /// The words of a toast, the tab's name counted as one (the spec's 3 to 8).
    pub fn words(toast: &str, label: &str) -> usize {
        let x = name(label);
        let rest = if x.is_empty() {
            toast.to_string()
        } else {
            toast.replacen(&x, "X", 1)
        };
        rest.split_whitespace().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(tab: &str, text: &str, at: f64) -> Held {
        Held::new(
            tab,
            "Wind",
            "claude",
            Some("s1".into()),
            text,
            HoldMode::Send,
            at,
        )
    }

    fn texts(steps: &[Step]) -> Vec<(String, Option<Why>)> {
        steps
            .iter()
            .map(|s| match s {
                Step::Deliver(h) => (h.text.clone(), None),
                Step::Copy(h, w) => (h.text.clone(), Some(*w)),
            })
            .collect()
    }

    #[test]
    fn a_hold_waits_while_the_question_is_open_and_is_delivered_after_two_clear_looks() {
        let mut s = HeldSends::new();
        assert_eq!(s.hold(h("t1", "fix it", 0.0)), Holding::New);
        assert!(s.poll(250.0, &mut |_| Look::Asking).is_empty());
        assert!(
            s.poll(500.0, &mut |_| Look::Clear).is_empty(),
            "one clear look is not enough"
        );
        let steps = s.poll(750.0, &mut |_| Look::Clear);
        assert_eq!(texts(&steps), vec![("fix it".to_string(), None)]);
        assert!(
            s.get("t1").is_some_and(Held::delivering),
            "kept until the delivery answers"
        );
        assert!(s
            .poll(1000.0, &mut |_| panic!(
                "a hold out for delivery is not looked at"
            ))
            .is_empty());
        assert!(s
            .answered(
                "t1",
                s.get("t1").map_or(0, Held::round),
                Delivered::Sent,
                1200.0
            )
            .is_empty());
        assert!(s.is_empty());
    }

    #[test]
    fn a_chained_question_keeps_the_words_waiting() {
        let mut s = HeldSends::new();
        s.hold(h("t1", "fix it", 0.0));
        // Clear, then a second box opens right after the first: the count starts again.
        assert!(s.poll(250.0, &mut |_| Look::Clear).is_empty());
        assert!(s.poll(500.0, &mut |_| Look::Asking).is_empty());
        assert!(s.poll(750.0, &mut |_| Look::Clear).is_empty());
        assert_eq!(s.poll(1000.0, &mut |_| Look::Clear).len(), 1);
    }

    #[test]
    fn a_draft_in_the_prompt_keeps_the_words_waiting_until_it_is_sent_or_cleared() {
        let mut s = HeldSends::new();
        s.hold(h("t1", "fix it", 0.0));
        for t in 1..10 {
            assert!(s.poll(t as f64 * 250.0, &mut |_| Look::Draft).is_empty());
        }
        assert!(s.poll(3000.0, &mut |_| Look::Clear).is_empty());
        assert_eq!(s.poll(3250.0, &mut |_| Look::Clear).len(), 1);
    }

    #[test]
    fn a_second_dictation_for_the_same_tab_is_joined_with_a_blank_line() {
        let mut s = HeldSends::new();
        s.hold(h("t1", "one", 0.0));
        assert_eq!(s.hold(h("t1", "two", 100.0)), Holding::Joined);
        assert_eq!(s.len(), 1);
        assert_eq!(s.get("t1").map(|x| x.text.as_str()), Some("one\n\ntwo"));
        assert_eq!(
            s.get("t1").map(|x| x.since_ms),
            Some(0.0),
            "the ten minutes count from the first"
        );
    }

    #[test]
    fn a_join_past_the_send_cap_copies_the_new_words_and_keeps_the_held_ones() {
        let mut s = HeldSends::new();
        s.hold(h("t1", &"a".repeat(SEND_MAX - 10), 0.0));
        assert_eq!(
            s.hold(h("t1", "far too many words", 1.0)),
            Holding::TooLong("far too many words".into())
        );
        assert_eq!(s.get("t1").map(|x| x.text.len()), Some(SEND_MAX - 10));
    }

    #[test]
    fn a_dictation_for_another_tab_is_its_own_hold() {
        let mut s = HeldSends::new();
        s.hold(h("t1", "one", 0.0));
        assert_eq!(s.hold(h("t2", "two", 0.0)), Holding::New);
        let steps = s.poll(250.0, &mut |x| {
            if x.tab == "t1" {
                Look::Gone
            } else {
                Look::Asking
            }
        });
        assert_eq!(texts(&steps), vec![("one".to_string(), Some(Why::Closed))]);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn a_closed_tab_or_an_ended_agent_copies_the_words_once() {
        for (look, why) in [(Look::Gone, Why::Closed), (Look::Ended, Why::Ended)] {
            let mut s = HeldSends::new();
            s.hold(h("t1", "fix it", 0.0));
            assert_eq!(
                texts(&s.poll(250.0, &mut |_| look)),
                vec![("fix it".to_string(), Some(why))]
            );
            assert!(s.is_empty());
            assert!(s.poll(500.0, &mut |_| look).is_empty(), "never twice");
        }
    }

    #[test]
    fn ten_minutes_after_the_first_hold_the_words_are_copied() {
        let mut s = HeldSends::new();
        s.hold(h("t1", "fix it", 1000.0));
        assert!(s
            .poll(1000.0 + HOLD_MS - 1.0, &mut |_| Look::Asking)
            .is_empty());
        assert_eq!(
            texts(&s.poll(1000.0 + HOLD_MS, &mut |_| Look::Asking)),
            vec![("fix it".to_string(), Some(Why::Timeout))]
        );
        assert!(s.is_empty());
    }

    #[test]
    fn cancel_switch_off_and_quit_copy_every_hold_once_even_one_out_for_delivery() {
        for why in [Why::Cancelled, Why::Off, Why::Quit] {
            let mut s = HeldSends::new();
            s.hold(h("t1", "one", 0.0));
            s.hold(h("t2", "two", 0.0));
            s.poll(250.0, &mut |x| {
                if x.tab == "t1" {
                    Look::Clear
                } else {
                    Look::Asking
                }
            });
            s.poll(500.0, &mut |x| {
                if x.tab == "t1" {
                    Look::Clear
                } else {
                    Look::Asking
                }
            });
            assert!(s.get("t1").is_some_and(Held::delivering));
            let steps = s.end_all(why);
            assert_eq!(
                texts(&steps),
                vec![
                    ("one".to_string(), Some(why)),
                    ("two".to_string(), Some(why))
                ]
            );
            assert_eq!(HeldSends::joined(&steps), "one\n\ntwo");
            assert!(s.is_empty());
            assert!(
                s.answered(
                    "t1",
                    s.get("t1").map_or(0, Held::round),
                    Delivered::Refused,
                    900.0
                )
                .is_empty(),
                "the late answer copies nothing more"
            );
            assert!(s.end_all(why).is_empty());
        }
    }

    #[test]
    fn a_refused_delivery_copies_the_words_and_a_new_question_puts_them_back_to_wait() {
        let mut s = HeldSends::new();
        s.hold(h("t1", "fix it", 0.0));
        s.poll(250.0, &mut |_| Look::Clear);
        s.poll(500.0, &mut |_| Look::Clear);
        assert!(s
            .answered(
                "t1",
                s.get("t1").map_or(0, Held::round),
                Delivered::Again,
                600.0
            )
            .is_empty());
        assert!(
            s.get("t1").is_some_and(|x| !x.delivering()),
            "waiting again"
        );
        s.poll(750.0, &mut |_| Look::Clear);
        s.poll(1000.0, &mut |_| Look::Clear);
        assert_eq!(
            texts(&s.answered(
                "t1",
                s.get("t1").map_or(0, Held::round),
                Delivered::Refused,
                1100.0
            )),
            vec![("fix it".to_string(), Some(Why::Refused))]
        );
        assert!(s.is_empty());
    }

    #[test]
    fn words_held_while_a_delivery_is_out_wait_again_after_it() {
        let mut s = HeldSends::new();
        s.hold(h("t1", "one", 0.0));
        s.poll(250.0, &mut |_| Look::Clear);
        s.poll(500.0, &mut |_| Look::Clear);
        assert_eq!(s.hold(h("t1", "two", 600.0)), Holding::Joined);
        assert!(s
            .answered(
                "t1",
                s.get("t1").map_or(0, Held::round),
                Delivered::Sent,
                700.0
            )
            .is_empty());
        let w = s.get("t1").expect("the later words wait");
        assert_eq!(
            (w.text.as_str(), w.since_ms, w.delivering()),
            ("two", 700.0, false)
        );
        // A closed tab copies both the carried words and the later ones.
        let mut s = HeldSends::new();
        s.hold(h("t1", "one", 0.0));
        s.poll(250.0, &mut |_| Look::Clear);
        s.poll(500.0, &mut |_| Look::Clear);
        s.hold(h("t1", "two", 600.0));
        assert_eq!(
            texts(&s.answered(
                "t1",
                s.get("t1").map_or(0, Held::round),
                Delivered::Closed,
                700.0
            )),
            vec![
                ("one".to_string(), Some(Why::Closed)),
                ("two".to_string(), Some(Why::Closed))
            ]
        );
        assert!(s.is_empty());
    }

    /// A cancel copies words whose delivery is out; new words for the same tab are held and go out in turn. The late
    /// answer of the first delivery is not the second's: it neither drops the new words nor copies them.
    #[test]
    fn a_late_answer_of_an_ended_delivery_never_touches_the_next_one() {
        let mut s = HeldSends::new();
        s.hold(h("t1", "one", 0.0));
        s.poll(250.0, &mut |_| Look::Clear);
        let first = match s.poll(500.0, &mut |_| Look::Clear).as_slice() {
            [Step::Deliver(d)] => d.round(),
            other => panic!("{other:?}"),
        };
        assert_eq!(s.end_all(Why::Cancelled).len(), 1);
        s.hold(h("t1", "two", 600.0));
        s.poll(850.0, &mut |_| Look::Clear);
        let second = match s.poll(1100.0, &mut |_| Look::Clear).as_slice() {
            [Step::Deliver(d)] => d.round(),
            other => panic!("{other:?}"),
        };
        assert_ne!(first, second);
        for how in [Delivered::Sent, Delivered::Refused, Delivered::Again] {
            assert!(s.answered("t1", first, how.clone(), 1200.0).is_empty());
            assert!(
                s.get("t1").is_some_and(Held::delivering),
                "{how:?}: the second delivery is still out"
            );
        }
        assert_eq!(
            texts(&s.answered("t1", second, Delivered::Refused, 1300.0)),
            vec![("two".to_string(), Some(Why::Refused))]
        );
    }

    #[test]
    fn a_place_hold_joined_with_a_send_hold_never_takes_an_enter() {
        let mut s = HeldSends::new();
        s.hold(h("t1", "one", 0.0));
        let mut p = h("t1", "two", 1.0);
        p.mode = HoldMode::Place;
        s.hold(p);
        assert_eq!(s.get("t1").map(|x| x.mode), Some(HoldMode::Place));
    }

    #[test]
    fn every_toast_is_three_to_eight_words() {
        let long = "a-very-long-tab-name-that-goes-on-and-on";
        let mut all: Vec<(String, &str)> = vec![
            (toast::held(1), ""),
            (toast::held(2), ""),
            (toast::sent("api"), "api"),
            (toast::sent(long), long),
            (toast::CANCELLED.into(), ""),
            (toast::TIMEOUT.into(), ""),
            (toast::TOO_LONG.into(), ""),
            (toast::AGY_GATE.into(), ""),
            (toast::NO_LINK.into(), ""),
        ];
        for why in [Why::Closed, Why::Ended, Why::Refused] {
            all.push((toast::copied(why, "api - backend").0, "api - backend"));
        }
        for (t, label) in &all {
            let n = toast::words(t, label);
            assert!((3..=8).contains(&n), "{t:?} has {n} words");
            assert!(!t.contains('\u{2014}'), "no long dash");
        }
        assert_eq!(toast::HELD, "Question open. Sends after you answer.");
        assert_eq!(toast::held(2), "2 questions open. Sends after answers.");
        assert!(toast::sent(long).ends_with('\u{2026}'));
        assert_eq!(
            toast::copied(Why::Refused, "api").0,
            "Not sent to api. Words copied."
        );
        assert!(toast::copied(Why::Closed, "api").1, "a warning");
        assert!(!toast::copied(Why::Cancelled, "api").1, "quiet");
    }
}
