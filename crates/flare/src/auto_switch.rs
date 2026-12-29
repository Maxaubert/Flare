//! Ported from Hats by Filip Sushko (https://github.com/zyuzka/hats, MIT licence; NOTICE): AutoSwitchPolicy.
//!
//! Switching by itself at the limit (rule 1666; Max, 2026-12-16: "a toggle to auto switch at the limit"). Off by
//! default. When the Claude account in use reaches its limit (5-hour or weekly at 100%, or a call refused for the limit:
//! a tab's `rate_limit` stop, rule 1733, or the relay fallback's 429), the first account in the Accounts table's order
//! that is under 100% on both is made live. An account whose usage cannot be read is tried last. None with room: no switch
//! (one toast says so). After a switch it waits [`COOL_DOWN_S`] before the next.
//!
//! A refused call can also be a short limit of the server. The usage is asked again at once, and that reading decides: room
//! means no switch. With no reading in [`JUDGE_S`] the refusal counts. A tab on Fable can stop on that model's own weekly
//! limit: it then needs an account with room there, while the limit alone, with no such tab stopped, switches nothing.
//! The others' use is read every [`PARKED_EVERY_S`], and what the quick view's open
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
/// A refused call waits this long for a usage reading made after it: the 60 s floor of the usage call and its answer.
pub const JUDGE_S: i64 = 70;
/// An account left on a refused call counts as spent until it is read again, for this long at most (one 5-hour window).
pub const REFUSED_S: i64 = 5 * 3_600;

/// One account's use, in percent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    pub five_hour: Option<u8>,
    pub weekly: Option<u8>,
    /// The weekly limit on Fable alone. None: the account names none, or gives no numbers for it (not used yet).
    pub fable: Option<u8>,
}

impl Reading {
    /// At or past the limit on either window.
    pub fn spent(&self) -> bool {
        self.five_hour.is_some_and(|p| p >= LIMIT_PCT)
            || self.weekly.is_some_and(|p| p >= LIMIT_PCT)
    }

    /// At or past the limit on Fable alone.
    pub fn fable_spent(&self) -> bool {
        self.fable.is_some_and(|p| p >= LIMIT_PCT)
    }

    /// Spent for a tab that is on Fable (`fable`) or not.
    pub fn spent_for(&self, fable: bool) -> bool {
        self.spent() || (fable && self.fable_spent())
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

/// `fable`: for a tab on Fable, whose own limit counts too.
pub fn room(r: Option<&Reading>, fable: bool) -> Room {
    match r {
        None => Room::Unknown,
        Some(r) if r.spent_for(fable) => Room::Spent,
        Some(r) if r.empty() => Room::Unknown,
        Some(_) => Room::Free,
    }
}

/// Calls of the account in use that were refused for a limit since the last switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// When the first was seen.
    pub at: i64,
    /// A tab on Fable was refused.
    pub fable: bool,
    /// One not known to be on Fable was.
    pub other: bool,
    /// It counts as the limit: a reading made after it says so, or none can be had.
    pub judged: bool,
}

impl Refusal {
    /// Only tabs on Fable were refused.
    pub fn only_fable(&self) -> bool {
        self.fable && !self.other
    }
}

/// Why nothing is switched now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// Off, or not at a limit.
    Nothing,
    /// A refused call waits for the usage reading that judges it.
    Usage,
    /// The last switch was less than [`COOL_DOWN_S`] ago.
    CoolDown,
}

/// What to do now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Hold(Wait),
    /// At the limit, and no other account has room. `fable`: only Fable's own limit is spent here.
    NowhereToGo {
        fable: bool,
    },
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
    pub refused: Option<Refusal>,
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
    let fable = f.refused.is_some_and(|r| r.fable);
    let spent = f.live_reading.is_some_and(Reading::spent);
    if !f.on || (!spent && f.refused.is_none()) {
        return Decision::Hold(Wait::Nothing);
    }
    if !f.live_reading.is_some_and(|r| r.spent_for(fable))
        && f.refused
            .is_some_and(|r| !r.judged && f.now - r.at < JUDGE_S)
    {
        return Decision::Hold(Wait::Usage);
    }
    if f.last_switch.is_some_and(|t| f.now - t < COOL_DOWN_S) {
        return Decision::Hold(Wait::CoolDown);
    }
    let pick = |want: Room, fable: bool| {
        f.order
            .iter()
            .filter(|id| id.as_str() != f.live)
            .find(|id| room(f.readings.get(id.as_str()), fable) == want)
            .cloned()
    };
    // An account whose Fable limit is spent is no help when only tabs on Fable stopped.
    let only_fable = !spent && f.refused.is_some_and(|r| r.only_fable());
    let to = pick(Room::Free, fable)
        .or_else(|| pick(Room::Free, only_fable))
        .or_else(|| pick(Room::Unknown, only_fable));
    match to {
        Some(id) => Decision::Switch(id),
        None => Decision::NowhereToGo { fable: only_fable },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(h: u8, w: u8) -> Reading {
        Reading {
            five_hour: Some(h),
            weekly: Some(w),
            fable: None,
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
            refused: None,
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
        assert_eq!(decide(&f), Decision::Hold(Wait::Nothing));
        let half = r(99, 99);
        assert_eq!(
            decide(&facts(Some(&half), &o, &rd)),
            Decision::Hold(Wait::Nothing)
        );
        assert_eq!(decide(&facts(None, &o, &rd)), Decision::Hold(Wait::Nothing));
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
        f.refused = Some(refusal(false));
        assert_eq!(decide(&f), Decision::Switch("3fa9c2d1".into()));
    }

    fn refusal(fable: bool) -> Refusal {
        Refusal {
            at: 9_990,
            fable,
            other: !fable,
            judged: true,
        }
    }

    /// Rule 1733: a refused call waits for the reading that judges it, for [`JUDGE_S`] at most, and not at all when the
    /// account is known to be spent.
    #[test]
    fn a_refused_call_waits_for_a_reading_for_a_minute_at_most() {
        let o = order();
        let mut rd = HashMap::new();
        rd.insert("3fa9c2d1".to_string(), r(0, 0));
        let half = r(50, 50);
        let mut f = facts(Some(&half), &o, &rd);
        f.refused = Some(Refusal {
            judged: false,
            ..refusal(false)
        });
        assert_eq!(decide(&f), Decision::Hold(Wait::Usage));
        f.now = 9_990 + JUDGE_S;
        assert_eq!(decide(&f), Decision::Switch("3fa9c2d1".into()));
        f.now = 9_990;
        let full = r(100, 0);
        f.live_reading = Some(&full);
        assert_eq!(decide(&f), Decision::Switch("3fa9c2d1".into()));
    }

    /// A tab on Fable needs an account whose Fable limit has room; that limit alone, with no such tab stopped, switches
    /// nothing.
    #[test]
    fn a_fable_tab_goes_only_where_fable_has_room() {
        let o = order();
        let with = |fable: u8| Reading {
            fable: Some(fable),
            ..r(10, 10)
        };
        let live = with(100);
        let mut rd = HashMap::new();
        rd.insert("3fa9c2d1".to_string(), with(100));
        rd.insert("5be0a7c4".to_string(), with(30));
        let mut f = facts(Some(&live), &o, &rd);
        assert_eq!(decide(&f), Decision::Hold(Wait::Nothing), "no tab stopped");
        f.refused = Some(refusal(true));
        assert_eq!(decide(&f), Decision::Switch("5be0a7c4".into()));
        // Fable is spent everywhere: moving would help nobody.
        let mut none = rd.clone();
        none.insert("5be0a7c4".to_string(), with(100));
        f.readings = &none;
        assert_eq!(decide(&f), Decision::NowhereToGo { fable: true });
        // The account itself is spent: the other tabs still get the one with room.
        let full = Reading {
            five_hour: Some(100),
            ..live
        };
        f.live_reading = Some(&full);
        assert_eq!(decide(&f), Decision::Switch("3fa9c2d1".into()));
        f.readings = &rd;
        assert_eq!(
            decide(&f),
            Decision::Switch("5be0a7c4".into()),
            "Fable's room first"
        );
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
        assert_eq!(
            decide(&facts(Some(&full), &o, &rd)),
            Decision::NowhereToGo { fable: false }
        );
        let lone = vec!["default".to_string()];
        assert_eq!(
            decide(&facts(Some(&full), &lone, &rd)),
            Decision::NowhereToGo { fable: false }
        );
    }

    #[test]
    fn a_cool_down_follows_each_switch() {
        let o = order();
        let rd = HashMap::new();
        let full = r(100, 0);
        let mut f = facts(Some(&full), &o, &rd);
        f.last_switch = Some(f.now - COOL_DOWN_S + 1);
        assert_eq!(decide(&f), Decision::Hold(Wait::CoolDown));
        f.last_switch = Some(f.now - COOL_DOWN_S);
        assert_eq!(decide(&f), Decision::Switch("3fa9c2d1".into()));
    }
}
