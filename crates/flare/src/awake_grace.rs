//! "Keep the PC awake while agents work" (rule 296 as amended 2026-12-25): whether this machine's own agents ask for the
//! system's sleep to be held off. Pure: the switch, the work and the clock come in, a yes or no goes out
//! (`AppCtl::sync_keep_awake` holds or lets go).
//!
//! Work holds; after the last of it the hold stays for [`AWAKE_GRACE_MS`], so the pause between two turns does not let
//! the PC sleep. An agent that is idle or waits for an answer is no work. With the switch off nothing is asked for and
//! no grace runs.

/// How long the hold outlives the last work.
pub(crate) const AWAKE_GRACE_MS: u64 = 60_000;

/// The switch's hold: work seen at the last step, and the end of the grace after it.
#[derive(Debug, Default)]
pub(crate) struct AwakeGrace {
    worked: bool,
    until: Option<u64>,
}

impl AwakeGrace {
    /// Whether to hold now. `on`: the switch; `busy`: an agent this machine runs is at work. The same step twice
    /// answers the same.
    pub(crate) fn step(&mut self, on: bool, busy: bool, now: u64) -> bool {
        if !on {
            *self = Self::default();
            return false;
        }
        if busy {
            self.worked = true;
            self.until = None;
            return true;
        }
        if std::mem::take(&mut self.worked) {
            self.until = Some(now.saturating_add(AWAKE_GRACE_MS));
        }
        if self.until.is_some_and(|t| now >= t) {
            self.until = None;
        }
        self.until.is_some()
    }

    /// When the grace ends, None while none runs.
    pub(crate) fn next_due(&self) -> Option<u64> {
        self.until
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_holds_and_its_end_holds_for_a_minute_and_no_longer() {
        let mut g = AwakeGrace::default();
        assert!(!g.step(true, false, 0), "nothing worked yet");
        assert!(g.step(true, true, 1_000));
        assert_eq!(g.next_due(), None, "work needs no clock");
        assert!(g.step(true, true, 500_000), "however long it takes");
        assert!(g.step(true, false, 500_000));
        assert_eq!(g.next_due(), Some(560_000));
        assert!(g.step(true, false, 530_000));
        assert_eq!(g.next_due(), Some(560_000), "a later look moves nothing");
        assert!(g.step(true, false, 559_999));
        assert!(!g.step(true, false, 560_000));
        assert_eq!(g.next_due(), None);
        assert!(!g.step(true, false, 560_001));
    }

    #[test]
    fn work_inside_the_grace_cancels_it_and_the_next_end_starts_a_whole_one() {
        let mut g = AwakeGrace::default();
        assert!(g.step(true, true, 0));
        assert!(g.step(true, false, 10_000));
        assert!(g.step(true, true, 40_000));
        assert_eq!(g.next_due(), None);
        assert!(
            g.step(true, true, 75_000),
            "past the first grace, still at work"
        );
        assert!(g.step(true, false, 80_000));
        assert_eq!(g.next_due(), Some(140_000));
    }

    #[test]
    fn the_switch_off_holds_nothing_and_ends_a_grace_at_once() {
        let mut g = AwakeGrace::default();
        assert!(!g.step(false, true, 0), "off: work asks for nothing");
        assert!(
            !g.step(false, false, 1),
            "and its end starts no grace either"
        );
        assert_eq!(g.next_due(), None);
        assert!(!g.step(true, false, 2), "turned on after the work ended");
        assert!(g.step(true, true, 3));
        assert!(g.step(true, false, 4));
        assert!(!g.step(false, false, 5));
        assert_eq!(g.next_due(), None);
        assert!(!g.step(true, false, 6), "on again: the old grace is gone");
    }

    #[test]
    fn the_same_step_twice_answers_the_same() {
        let mut g = AwakeGrace::default();
        for (busy, now, hold) in [(true, 0, true), (false, 100, true), (false, 60_100, false)] {
            assert_eq!(g.step(true, busy, now), hold, "at {now}");
            assert_eq!(g.step(true, busy, now), hold, "again at {now}");
        }
    }
}
