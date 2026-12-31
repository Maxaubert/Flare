//! How much of each account's weekly limit is used, for the quick view's account menu and Settings > Accounts (the owner's
//! picks: `docs/mockups/2026-12-29-account-week-left.html`, menu 5 and Settings A, turned round to the percent used on 2026-12-30). Pure: no file and no call here. The
//! readings are those of the popover's list of accounts ([`crate::account_limits`]).

use flare_settings::page::accounts::WeekUsed;

use crate::account_limits::Who;
use crate::quick_items::{FRESH_FOR_S, NONE, reset_text};
use crate::usage_api::Failure;
use crate::usage_feed::{AgentKind, Window};

/// From this percent used the number is in the warning colour.
pub const HIGH_AT: u8 = 70;

/// What is known of an account besides its reading.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Known {
    /// The user turned the reading of this AI's usage off: nothing is asked for the page.
    pub off: bool,
    /// Its own program said that the login no longer works, and nothing was read of it since.
    pub sign_in: bool,
    /// Its AI answered and gave no weekly limit.
    pub no_limit: bool,
    /// Its login cannot be read on this computer while it is not in use (Claude on a Mac).
    pub hidden: bool,
}

/// The whole percent used, rounded as the card rounds it, so the two say the same.
pub fn percent(used: f32) -> u8 {
    used.round().clamp(0.0, 100.0) as u8
}

/// How long a number of `ai` counts as fresh, in seconds. agy is asked every 5 minutes, so its number lasts until the
/// next answer is in.
fn fresh_for(ai: AgentKind) -> i64 {
    match ai {
        AgentKind::Agy => crate::agy_usage::EVERY_S + 60,
        _ => FRESH_FOR_S,
    }
}

/// The tone of a percent used: 0 plain, 1 warn, 2 danger.
pub fn tone(used: u8) -> i32 {
    match used {
        100.. => 2,
        HIGH_AT.. => 1,
        _ => 0,
    }
}

fn words(short: &str, text: &str, sub: &str) -> WeekUsed {
    WeekUsed {
        used: None,
        tone: 0,
        dim: true,
        meter: false,
        short: short.to_string(),
        text: text.to_string(),
        sub: sub.to_string(),
    }
}

fn sign_in() -> WeekUsed {
    words("Sign in again", "Sign in to see it", "")
}

/// Why the last try gave no number.
fn failed(f: Failure) -> WeekUsed {
    let same = |w| words(w, w, "");
    match f {
        Failure::NoLogin => same("No login to read"),
        // Flare never refreshes a login: the AI's own program does it when the account is used. The login itself works.
        Failure::Expired => same("Renews when used"),
        Failure::Refused => sign_in(),
        Failure::Busy => words("Busy", "Busy", "Asked again later"),
        Failure::Network => same("No connection"),
        Failure::Unexpected => same("Unexpected answer"),
    }
}

/// How much of the weekly limit of `w` is used, or why there is no number. A number that is still true shows, dim when it is
/// not a fresh reading, as in the popover.
pub fn week(w: &Who, k: Known, now_unix: i64, tz: &dyn Fn(i64) -> [i32; 7]) -> WeekUsed {
    if w.same_login {
        return words("Same login", "Same login", "");
    }
    if w.signed_out || k.sign_in {
        return sign_in();
    }
    let weekly = w.used.iter().find(|l| l.window == Window::Weekly);
    let holds = weekly.filter(|l| l.resets_at.or(l.expires_at).is_none_or(|t| t > now_unix));
    if let Some((l, used)) = holds.and_then(|l| Some((l, l.used?))) {
        let used = percent(used);
        let read = l.read_at.or(w.at);
        let new =
            read.is_some_and(|at| (0..=fresh_for(w.ai)).contains(&now_unix.saturating_sub(at)));
        // A new number stands: the login may just have been renewed under the try. An old one hides that it is refused.
        if !new && w.failed.is_some_and(|u| u.failure == Failure::Refused) {
            return sign_in();
        }
        let fresh = new && w.failed.is_none();
        return WeekUsed {
            used: Some(used),
            tone: tone(used),
            dim: !fresh,
            meter: true,
            short: format!("{used}%"),
            text: format!("{used}% used"),
            sub: l
                .resets_at
                .map(|t| format!("Resets {}", reset_text(t, now_unix, tz)))
                .unwrap_or_default(),
        };
    }
    // An amount with no whole to take a part of (agy may give one): "12 left", as in the popover.
    if let Some((l, n)) = holds.and_then(|l| Some((l, l.left?))) {
        let t = format!("{} left", n.trunc() as i64);
        let reset = (l.resets_at).map(|t| format!("Resets {}", reset_text(t, now_unix, tz)));
        return words(&t, &t, &reset.unwrap_or_default());
    }
    if k.off {
        return words("Usage is off", "Usage is off", "Turn it on in Agents");
    }
    if k.hidden {
        return words("Not read on a Mac", "Not read on a Mac", "");
    }
    if let Some(u) = w.failed {
        return failed(u.failure);
    }
    if k.no_limit {
        return words("No weekly limit", "No weekly limit", "");
    }
    // Not asked yet, or its week is over and the next answer is on its way.
    debug_assert_eq!(WeekUsed::default().text, NONE);
    WeekUsed::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_limits::Unread;
    use crate::usage_feed::NamedLimit;

    const NOW: i64 = 1_796_000_000;

    /// Every time is 14:00 on its day, on any machine.
    fn utc(ms: i64) -> [i32; 7] {
        let day = ms.div_euclid(86_400_000).rem_euclid(28) as i32;
        [2026, 12, day + 1, 14, 0, 0, 0]
    }

    fn who(used: Option<f32>, resets_in: i64, ago: i64) -> Who {
        let limit = |w, name: &str, u| NamedLimit::pct(None, w, name, u, Some(NOW + resets_in));
        Who {
            name: "name@example.com".into(),
            in_use: false,
            same_login: false,
            signed_out: false,
            // The 5-hour limit is spent in every case: it never shows.
            used: std::iter::once(limit(Window::FiveHour, "5-hour", 100.0))
                .chain(used.map(|u| limit(Window::Weekly, "Weekly", u)))
                .collect(),
            at: Some(NOW - ago),
            failed: None,
            ai: AgentKind::Claude,
        }
    }

    fn at(w: &Who, k: Known) -> WeekUsed {
        week(w, k, NOW, &utc)
    }

    fn said(w: &Who, k: Known) -> (String, String, String, bool) {
        let l = at(w, k);
        assert!(l.used.is_none() && l.tone == 0 && l.dim, "{l:?}");
        for t in [&l.short, &l.text, &l.sub] {
            assert!(!t.contains(','), "short and plain: {t}");
        }
        (l.short, l.text, l.sub, l.meter)
    }

    fn says(short: &str, text: &str, sub: &str) -> (String, String, String, bool) {
        (short.into(), text.into(), sub.into(), false)
    }

    /// agy may give an amount with no percent: it is not "Asking" for ever.
    #[test]
    fn an_amount_without_a_percent_is_said_as_it_is() {
        let mut w = who(Some(0.0), 3_600, 0);
        let weekly = w.used.last_mut().unwrap();
        (weekly.used, weekly.left) = (None, Some(12.0));
        let (short, text, sub, meter) = said(&w, Known::default());
        assert_eq!(
            (short.as_str(), text.as_str(), meter),
            ("12 left", "12 left", false)
        );
        assert!(sub.starts_with("Resets "), "{sub}");
    }

    #[test]
    fn the_percent_used_is_the_cards() {
        for (used, want) in [
            (0.0, 0),
            (0.4, 0),
            (0.6, 1),
            (26.0, 26),
            (69.4, 69),
            (69.6, 70),
            (99.4, 99),
            (99.6, 100),
            (104.0, 100),
            (-1.0, 0),
        ] {
            assert_eq!(percent(used), want, "{used}");
        }
        let l = at(&who(Some(37.5), 86_400, 10), Known::default());
        let limit = NamedLimit::pct(None, Window::Weekly, "Weekly", 37.5, None);
        assert_eq!(
            l.short,
            crate::quick_items::limit_parts(&limit, NOW, &utc).1
        );
    }

    #[test]
    fn orange_from_70_and_red_at_100() {
        assert_eq!((tone(0), tone(69)), (0, 0));
        assert_eq!((tone(70), tone(99)), (1, 1));
        assert_eq!(tone(100), 2);
    }

    #[test]
    fn a_reading_gives_the_percent_used_and_its_reset_and_only_of_the_week() {
        let l = at(&who(Some(26.0), 86_400, 10), Known::default());
        assert_eq!((l.used, l.tone, l.dim, l.meter), (Some(26), 0, false, true));
        assert_eq!((l.short.as_str(), l.text.as_str()), ("26%", "26% used"));
        let reset = reset_text(NOW + 86_400, NOW, &utc);
        assert_eq!(l.sub, format!("Resets {reset}"));
        assert!(reset.contains(' '), "the day too: {reset}");
        let l = at(&who(Some(100.0), 86_400, 10), Known::default());
        assert_eq!((l.short.as_str(), l.text.as_str()), ("100%", "100% used"));
        assert_eq!((l.used, l.tone), (Some(100), 2));
    }

    #[test]
    fn an_old_number_stays_and_is_dim() {
        assert!(!at(&who(Some(26.0), 86_400, 300), Known::default()).dim);
        let old = at(&who(Some(26.0), 86_400, 301), Known::default());
        assert_eq!((old.used, old.dim), (Some(26), true));
        // So does one whose last try failed, and one that is there while the reading is off.
        for f in [Failure::Busy, Failure::Expired, Failure::Network] {
            let mut w = who(Some(26.0), 86_400, 10);
            w.failed = Some(Unread {
                failure: f,
                gone: false,
            });
            assert_eq!(
                (at(&w, Known::default()).used, at(&w, Known::default()).dim),
                (Some(26), true)
            );
        }
        let off = Known {
            off: true,
            ..Known::default()
        };
        assert_eq!(at(&who(Some(26.0), 86_400, 10), off).used, Some(26));
    }

    /// A refused login says so once its last number is old; until then the number stands (the login may just have been
    /// renewed under the try).
    #[test]
    fn a_refused_login_asks_to_sign_in_once_its_number_is_old() {
        let refused = |ago| {
            let mut w = who(Some(26.0), 86_400, ago);
            w.failed = Some(Unread {
                failure: Failure::Refused,
                gone: false,
            });
            at(&w, Known::default())
        };
        assert_eq!((refused(120).used, refused(120).dim), (Some(26), true));
        let old = refused(301);
        assert_eq!((old.used, old.short.as_str()), (None, "Sign in again"));
    }

    /// agy is asked every 5 minutes: its number does not go dim for the seconds each answer takes.
    #[test]
    fn agys_number_stays_bright_between_two_answers() {
        let agy = |ago| {
            let mut w = who(Some(26.0), 86_400, ago);
            w.ai = AgentKind::Agy;
            at(&w, Known::default()).dim
        };
        assert!(!agy(crate::agy_usage::EVERY_S + 30));
        assert!(agy(crate::agy_usage::EVERY_S + 61));
    }

    #[test]
    fn a_week_that_is_over_waits_for_the_next_answer() {
        for resets_in in [0, -60] {
            let l = at(&who(Some(100.0), resets_in, 10), Known::default());
            assert_eq!(l, WeekUsed::default());
        }
        let mut never = who(None, 86_400, 0);
        never.at = None;
        let l = at(&never, Known::default());
        assert_eq!(
            (l.short.as_str(), l.sub.as_str(), l.meter),
            (NONE, "Asking", true)
        );
    }

    #[test]
    fn no_number_says_why() {
        let none = who(None, 86_400, 10);
        let k = Known::default();
        let no_limit = Known {
            no_limit: true,
            ..k
        };
        assert_eq!(
            said(&none, no_limit),
            says("No weekly limit", "No weekly limit", "")
        );
        let off = Known {
            off: true,
            ..no_limit
        };
        let want = says("Usage is off", "Usage is off", "Turn it on in Agents");
        assert_eq!(said(&none, off), want);
        let hidden = Known { hidden: true, ..k };
        assert_eq!(said(&none, hidden).0, "Not read on a Mac");
        for (failure, short, text) in [
            (Failure::NoLogin, "No login to read", "No login to read"),
            (Failure::Expired, "Renews when used", "Renews when used"),
            (Failure::Refused, "Sign in again", "Sign in to see it"),
            (Failure::Busy, "Busy", "Busy"),
            (Failure::Network, "No connection", "No connection"),
            (
                Failure::Unexpected,
                "Unexpected answer",
                "Unexpected answer",
            ),
        ] {
            let mut w = none.clone();
            w.failed = Some(Unread {
                failure,
                gone: false,
            });
            let s = said(&w, k);
            assert_eq!((s.0.as_str(), s.1.as_str()), (short, text));
        }
    }

    /// A login that is gone or no longer works asks for a sign-in, also over an old number.
    #[test]
    fn a_login_that_does_not_work_asks_to_sign_in() {
        let want = says("Sign in again", "Sign in to see it", "");
        let mut w = who(Some(26.0), 86_400, 4_000);
        let sign_in = Known {
            sign_in: true,
            ..Known::default()
        };
        assert_eq!(said(&w, sign_in), want);
        w.signed_out = true;
        assert_eq!(said(&w, Known::default()), want);
        w.same_login = true;
        assert_eq!(said(&w, Known::default()).0, "Same login");
    }
}
