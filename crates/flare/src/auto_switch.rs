//! Ported from Hats by Filip Sushko (https://github.com/zyuzka/hats, MIT licence; NOTICE): AutoSwitchPolicy.
//!
//! Switching by itself at the limit (rule 1666; Max, 2026-12-16: "a toggle to auto switch at the limit"). Off by
//! default. When the Claude account in use reaches its limit (5-hour or weekly at 100%, or a call refused for the limit:
//! a tab's `rate_limit` stop, rule 1733, or the relay fallback's 429), the first account in the Accounts table's order
//! that is under 100% on both is made live. An account whose usage cannot be read is tried last. None with room: no switch (one toast says so). After a switch it waits
//! [`COOL_DOWN_S`] before the next. The others' use is read every [`PARKED_EVERY_S`], and what the quick view's open
//! popover reads of them counts too: both keep to one pace per account (rule 1410), and an account that pace holds back
//! keeps its last reading. Hats' adjustable thresholds and reorder list are left out: Max asked for one toggle.
//!
//! Pure: the window hands in what it knows and carries out the decision.

use std::collections::HashMap;

/// The use, in percent, at which an account counts as at its limit.
pub const LIMIT_PCT: u8 = 100;
/// The least time between two switches by itself (no ping-pong).
pub const COOL_DOWN_S: i64 = 300;
/// How often the usage of the accounts not in use is read while switching by itself is on.
pub const PARKED_EVERY_S: i64 = 600;

/// One account's use, in percent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    pub five_hour: Option<u8>,
    pub weekly: Option<u8>,
}

impl Reading {
    /// At or past the limit on either window.
    pub fn spent(&self) -> bool {
        self.five_hour.is_some_and(|p| p >= LIMIT_PCT)
            || self.weekly.is_some_and(|p| p >= LIMIT_PCT)
    }

    /// Nothing was read.
    pub fn empty(&self) -> bool {
        self.five_hour.is_none() && self.weekly.is_none()
    }
}

/// Whether an account has room (Hats' `HatRoom`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Room {
    Free,
    Unknown,
    Spent,
}

pub fn room(r: Option<&Reading>) -> Room {
    match r {
        None => Room::Unknown,
        Some(r) if r.empty() => Room::Unknown,
        Some(r) if r.spent() => Room::Spent,
        Some(_) => Room::Free,
    }
}

/// What to do now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Hold,
    /// At the limit, and no other account has room.
    NowhereToGo,
    /// Make this account live.
    Switch(String),
}

/// The facts a decision is made from.
pub struct Facts<'a> {
    pub on: bool,
    /// The account in use.
    pub live: &'a str,
    /// Its last reading, from the usage API (or the relay fallback's headers).
    pub live_reading: Option<&'a Reading>,
    /// A call was refused for the limit since the last switch (a tab's `rate_limit` stop, or the relay's 429).
    pub rejected: bool,
    /// The signed-in accounts, in the Accounts table's order.
    pub order: &'a [String],
    /// The other accounts' readings.
    pub readings: &'a HashMap<String, Reading>,
    pub now: i64,
    /// When the last switch by itself happened.
    pub last_switch: Option<i64>,
}

/// The decision (Hats' `AutoSwitchPolicy.decide`, the at-a-limit branch).
pub fn decide(f: &Facts<'_>) -> Decision {
    if !f.on {
        return Decision::Hold;
    }
    let at_limit = f.rejected || f.live_reading.is_some_and(Reading::spent);
    if !at_limit {
        return Decision::Hold;
    }
    if f.last_switch.is_some_and(|t| f.now - t < COOL_DOWN_S) {
        return Decision::Hold;
    }
    let others: Vec<&String> = f.order.iter().filter(|id| id.as_str() != f.live).collect();
    let pick = |want: Room| {
        others
            .iter()
            .find(|id| room(f.readings.get(id.as_str())) == want)
            .map(|id| (*id).clone())
    };
    match pick(Room::Free).or_else(|| pick(Room::Unknown)) {
        Some(id) => Decision::Switch(id),
        None => Decision::NowhereToGo,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(h: u8, w: u8) -> Reading {
        Reading {
            five_hour: Some(h),
            weekly: Some(w),
        }
    }

    fn order() -> Vec<String> {
        vec!["default".into(), "3fa9c2d1".into(), "5be0a7c4".into()]
    }

    fn facts<'a>(
        live_reading: Option<&'a Reading>,
        order: &'a [String],
        readings: &'a HashMap<String, Reading>,
    ) -> Facts<'a> {
        Facts {
            on: true,
            live: "default",
            live_reading,
            rejected: false,
            order,
            readings,
            now: 10_000,
            last_switch: None,
        }
    }

    /// Rule 1666: off by default does nothing; under the limit holds.
    #[test]
    fn off_or_under_the_limit_holds() {
        let o = order();
        let rd = HashMap::new();
        let full = r(100, 10);
        let mut f = facts(Some(&full), &o, &rd);
        f.on = false;
        assert_eq!(decide(&f), Decision::Hold);
        let half = r(99, 99);
        assert_eq!(decide(&facts(Some(&half), &o, &rd)), Decision::Hold);
        assert_eq!(decide(&facts(None, &o, &rd)), Decision::Hold);
    }

    /// Rule 1666: at the limit, the first account in the table's order with room on both windows.
    #[test]
    fn at_the_limit_the_first_account_with_room_in_order() {
        let o = order();
        let mut rd = HashMap::new();
        rd.insert("3fa9c2d1".to_string(), r(20, 100));
        rd.insert("5be0a7c4".to_string(), r(20, 30));
        let weekly_full = r(10, 100);
        assert_eq!(
            decide(&facts(Some(&weekly_full), &o, &rd)),
            Decision::Switch("5be0a7c4".into())
        );
        rd.insert("3fa9c2d1".to_string(), r(0, 0));
        assert_eq!(
            decide(&facts(Some(&weekly_full), &o, &rd)),
            Decision::Switch("3fa9c2d1".into())
        );
    }

    #[test]
    fn a_rejected_call_counts_as_the_limit() {
        let o = order();
        let mut rd = HashMap::new();
        rd.insert("3fa9c2d1".to_string(), r(0, 0));
        let mut f = facts(None, &o, &rd);
        f.rejected = true;
        assert_eq!(decide(&f), Decision::Switch("3fa9c2d1".into()));
    }

    /// An account whose usage cannot be read is tried last; none with room is said once by the caller.
    #[test]
    fn unread_accounts_last_and_none_with_room_goes_nowhere() {
        let o = order();
        let mut rd = HashMap::new();
        rd.insert("5be0a7c4".to_string(), r(100, 0));
        let full = r(100, 100);
        assert_eq!(
            decide(&facts(Some(&full), &o, &rd)),
            Decision::Switch("3fa9c2d1".into()),
            "unread, and nothing free"
        );
        rd.insert("3fa9c2d1".to_string(), r(0, 100));
        assert_eq!(decide(&facts(Some(&full), &o, &rd)), Decision::NowhereToGo);
        let lone = vec!["default".to_string()];
        assert_eq!(
            decide(&facts(Some(&full), &lone, &rd)),
            Decision::NowhereToGo
        );
    }

    #[test]
    fn a_cool_down_follows_each_switch() {
        let o = order();
        let rd = HashMap::new();
        let full = r(100, 0);
        let mut f = facts(Some(&full), &o, &rd);
        f.last_switch = Some(f.now - COOL_DOWN_S + 1);
        assert_eq!(decide(&f), Decision::Hold);
        f.last_switch = Some(f.now - COOL_DOWN_S);
        assert_eq!(decide(&f), Decision::Switch("3fa9c2d1".into()));
    }
}
