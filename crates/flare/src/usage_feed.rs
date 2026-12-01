//! The numbers a Claude Code status line passes on (`usage.report`, sidebar quick view, issue #354, rules 1400 to
//! 1402): the account's 5-hour and weekly limits (and, from the account only, the Fable limit, rule 1419). Vetted on the call thread ([`Report::from_params`]); kept by the
//! window ([`UsageState`]) in memory only.
//!
//! The limits are the account's, so the newest reading from any tab, or from the account itself (`usage_api`, rules
//! 1408 to 1411), wins. A limit whose reset time has passed is no longer shown: it reads as unknown until a new
//! reading. No per-session number is kept (rule 1418): a `context` from an older flare-mcp is ignored like any
//! unknown key.

use serde_json::Value;

/// A reset time further ahead than this is not a 5-hour or weekly window: the reading is dropped (rule 1400).
pub const RESET_AHEAD_MAX_S: i64 = 8 * 24 * 3600;
/// A reset time further back than this is a stale reading: dropped.
pub const RESET_BEHIND_MAX_S: i64 = 3600;

/// One limit: how much of it is used (0 to 100) and when it resets (Unix seconds).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limit {
    pub used: f32,
    pub resets_at: i64,
}

/// One `usage.report`, vetted. A field the status line did not give (or gave as null or nonsense) is `None` and
/// leaves the kept value as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Report {
    pub five_hour: Option<Limit>,
    pub weekly: Option<Limit>,
    /// The weekly limit on Fable alone (rule 1419). Only the account gives it; a status line never does.
    pub fable: Option<Limit>,
}

impl Report {
    /// The report in `params` (`{five_hour?: {used, resets_at}, weekly?: {..}}`), with every number checked:
    /// percentages clamped to 0 to 100, non-numbers dropped, reset times outside the window around `now_unix`
    /// dropped. Unknown keys (an older flare-mcp's `context` among them) are ignored.
    pub fn from_params(params: &Value, now_unix: i64) -> Report {
        Report {
            five_hour: params.get("five_hour").and_then(|v| limit(v, now_unix)),
            weekly: params.get("weekly").and_then(|v| limit(v, now_unix)),
            fable: None,
        }
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.five_hour.is_none() && self.weekly.is_none() && self.fable.is_none()
    }
}

/// A percentage: a finite number, clamped to 0 to 100.
pub fn pct(v: &Value) -> Option<f32> {
    let f = v.as_f64()?;
    f.is_finite().then(|| f.clamp(0.0, 100.0) as f32)
}

fn limit(v: &Value, now_unix: i64) -> Option<Limit> {
    let used = pct(v.get("used")?)?;
    let resets_at = v.get("resets_at")?.as_i64()?;
    in_window(resets_at, now_unix).then_some(Limit { used, resets_at })
}

/// A reset time a 5-hour or weekly limit can have as of `now_unix`: at most 8 days ahead and an hour back.
pub fn in_window(resets_at: i64, now_unix: i64) -> bool {
    resets_at >= now_unix - RESET_BEHIND_MAX_S && resets_at <= now_unix + RESET_AHEAD_MAX_S
}

/// Where the newest limits reading came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LimitsFrom {
    /// A Claude Code status line in a Flare tab (`usage.report`).
    #[default]
    StatusLine,
    /// The Claude account itself (`usage_api`).
    Account,
}

/// What the window keeps: the newest limits, with the Unix time they came and where from.
#[derive(Debug, Default)]
pub struct UsageState {
    five_hour: Option<Limit>,
    weekly: Option<Limit>,
    fable: Option<Limit>,
    limits_at: Option<i64>,
    limits_from: LimitsFrom,
}

impl UsageState {
    /// Takes one status line report at `now_unix`. True when something the quick view shows changed.
    pub fn report(&mut self, r: Report, now_unix: i64) -> bool {
        let mut changed = false;
        if r.five_hour.is_some() || r.weekly.is_some() {
            changed |= self.limits_from != LimitsFrom::StatusLine;
            self.limits_at = Some(now_unix);
            self.limits_from = LimitsFrom::StatusLine;
        }
        changed | self.take_limits(r)
    }

    /// Takes one reading from the Claude account at `now_unix` (rule 1411): its limits replace the kept ones like a
    /// status line's, a null one keeps the last. An answer with both limits null is still a reading: the popover says the account was asked then. Always true (the age in
    /// the popover moves).
    pub fn account(&mut self, r: Report, now_unix: i64) -> bool {
        self.take_limits(r);
        self.limits_at = Some(now_unix);
        self.limits_from = LimitsFrom::Account;
        true
    }

    fn take_limits(&mut self, r: Report) -> bool {
        let mut changed = false;
        if let Some(l) = r.five_hour {
            changed |= self.five_hour.replace(l) != Some(l);
        }
        if let Some(l) = r.weekly {
            changed |= self.weekly.replace(l) != Some(l);
        }
        if let Some(l) = r.fable {
            changed |= self.fable.replace(l) != Some(l);
        }
        changed
    }

    /// The 5-hour limit as of `now_unix`: `None` before any reading and once its reset time has passed.
    pub fn five_hour(&self, now_unix: i64) -> Option<Limit> {
        live(self.five_hour, now_unix)
    }

    /// The weekly limit as of `now_unix`, like [`UsageState::five_hour`].
    pub fn weekly(&self, now_unix: i64) -> Option<Limit> {
        live(self.weekly, now_unix)
    }

    /// The Fable weekly limit as of `now_unix`, like [`UsageState::five_hour`]; only the account sets it, and a status
    /// line reading leaves it as it is.
    pub fn fable(&self, now_unix: i64) -> Option<Limit> {
        live(self.fable, now_unix)
    }

    /// When the newest limits reading came (Unix seconds), for the popover's "3 m ago".
    pub fn limits_at(&self) -> Option<i64> {
        self.limits_at
    }

    /// Where the newest limits reading came from (meaningful once [`UsageState::limits_at`] is some).
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the popover no longer names the source (rule 1416); the tests still pin it"
        )
    )]
    pub fn limits_from(&self) -> LimitsFrom {
        self.limits_from
    }
}

fn live(l: Option<Limit>, now_unix: i64) -> Option<Limit> {
    l.filter(|l| l.resets_at > now_unix)
}

/// The wall clock in Unix seconds (0 if the clock is before 1970).
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_796_000_000;

    #[test]
    fn a_full_report_is_read_and_clamped() {
        let r = Report::from_params(
            &json!({
                "five_hour": {"used": 62.4, "resets_at": NOW + 7800},
                "weekly": {"used": 130, "resets_at": NOW + 3 * 86400},
                "context": 41,
                "other": "ignored"
            }),
            NOW,
        );
        assert_eq!(
            r.five_hour,
            Some(Limit {
                used: 62.4,
                resets_at: NOW + 7800
            })
        );
        assert_eq!(r.weekly.map(|l| l.used), Some(100.0));
    }

    /// Rule 1418: an older flare-mcp's `context` is ignored, never an error; a report with only it is empty.
    #[test]
    fn an_old_context_is_ignored() {
        let r = Report::from_params(&json!({"context": 41}), NOW);
        assert!(r.is_empty());
        let mut s = UsageState::default();
        assert!(!s.report(r, NOW));
        assert_eq!(
            s.limits_at(),
            None,
            "a context alone is not a limits reading"
        );
    }

    #[test]
    fn nonsense_and_far_reset_times_are_dropped() {
        for bad in [
            json!({"five_hour": {"used": "62", "resets_at": NOW + 60}}),
            json!({"five_hour": {"used": 62}}),
            json!({"five_hour": {"used": 62, "resets_at": NOW + RESET_AHEAD_MAX_S + 1}}),
            json!({"five_hour": {"used": 62, "resets_at": NOW - RESET_BEHIND_MAX_S - 1}}),
            json!({"five_hour": null, "weekly": []}),
            json!("not an object"),
        ] {
            assert!(Report::from_params(&bad, NOW).is_empty(), "{bad}");
        }
    }

    #[test]
    fn limits_are_app_wide_and_the_newest_wins() {
        let mut s = UsageState::default();
        let a = Report::from_params(&json!({"weekly": {"used": 40, "resets_at": NOW + 99}}), NOW);
        let b = Report::from_params(&json!({"weekly": {"used": 41, "resets_at": NOW + 99}}), NOW);
        assert!(s.report(a, NOW));
        assert!(s.report(b, NOW + 5));
        assert_eq!(s.weekly(NOW + 6).map(|l| l.used), Some(41.0));
        assert_eq!(s.limits_at(), Some(NOW + 5));
        // The same reading again changes nothing the card shows.
        assert!(!s.report(b, NOW + 7));
    }

    #[test]
    fn a_null_field_keeps_the_last_reading_until_its_reset_passes() {
        let mut s = UsageState::default();
        let r = Report::from_params(
            &json!({"five_hour": {"used": 62, "resets_at": NOW + 100}}),
            NOW,
        );
        s.report(r, NOW);
        s.report(
            Report::from_params(&json!({"five_hour": null}), NOW + 10),
            NOW + 10,
        );
        assert_eq!(s.five_hour(NOW + 99).map(|l| l.used), Some(62.0));
        assert_eq!(
            s.five_hour(NOW + 100),
            None,
            "a passed reset reads as unknown"
        );
    }

    /// Rule 1411: the newest reading wins whichever source it came from, and a null field from the account keeps the
    /// last reading.
    #[test]
    fn the_newest_reading_wins_whichever_source_it_came_from() {
        let mut s = UsageState::default();
        let line = Report::from_params(
            &json!({"five_hour": {"used": 62, "resets_at": NOW + 99}, "weekly": {"used": 40, "resets_at": NOW + 999}}),
            NOW,
        );
        s.report(line, NOW);
        assert_eq!(s.limits_from(), LimitsFrom::StatusLine);
        let account = Report {
            five_hour: None,
            weekly: Some(Limit {
                used: 41.0,
                resets_at: NOW + 999,
            }),
            fable: Some(Limit {
                used: 16.0,
                resets_at: NOW + 999,
            }),
        };
        assert!(s.account(account, NOW + 10));
        assert_eq!(s.limits_from(), LimitsFrom::Account);
        assert_eq!(s.limits_at(), Some(NOW + 10));
        assert_eq!(s.weekly(NOW + 11).map(|l| l.used), Some(41.0));
        assert_eq!(
            s.five_hour(NOW + 11).map(|l| l.used),
            Some(62.0),
            "a null field keeps the last reading"
        );
        // A newer status line reading wins again.
        let line = Report::from_params(
            &json!({"weekly": {"used": 42, "resets_at": NOW + 999}}),
            NOW,
        );
        assert!(s.report(line, NOW + 20));
        assert_eq!(s.limits_from(), LimitsFrom::StatusLine);
        assert_eq!(s.weekly(NOW + 21).map(|l| l.used), Some(42.0));
        assert_eq!(
            s.fable(NOW + 21).map(|l| l.used),
            Some(16.0),
            "a status line never blanks the Fable limit (rule 1419)"
        );
        // An account answer with both limits null still counts as a reading of the account.
        s.account(Report::default(), NOW + 30);
        assert_eq!(s.limits_from(), LimitsFrom::Account);
        assert_eq!(s.weekly(NOW + 31).map(|l| l.used), Some(42.0));
    }
}
