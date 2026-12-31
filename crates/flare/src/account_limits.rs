//! What one account's usage call gives (rules 1464 and 1666), in one shape for every AI: read through
//! `accounts::AccountsIo::usage_of` with that account's own login. And the rows the quick view's popover draws of every
//! account's limits ([`lines`]). Pure: no file, no call and no token here.

use crate::auto_switch::{self, LIMIT_PCT};
use crate::quick_items::{FRESH_FOR_S, NONE, limit_parts, tone, uptime_text};
use crate::usage_api::Failure;
use crate::usage_feed::{AgentKind, AiUsage, FABLE, NamedLimit, Report, Window};

/// One account's use, as its AI gives it.
#[derive(Clone, Debug, PartialEq)]
pub enum AccountUse {
    Claude(Report),
    /// Codex's, and agy's one login's where the last use is kept (rule 2215).
    Codex(AiUsage),
}

impl AccountUse {
    /// The main limit of `w` (the 5-hour or the weekly one), read at `read_at` (Unix seconds).
    pub fn main(&self, w: Window, read_at: i64) -> Option<NamedLimit> {
        let l = match self {
            AccountUse::Claude(r) => {
                let (name, l) = match w {
                    Window::FiveHour => ("5-hour", r.five_hour?),
                    Window::Weekly => ("Weekly", r.weekly?),
                    Window::Other => return None,
                };
                NamedLimit::pct(None, w, name, l.used, Some(l.resets_at))
            }
            AccountUse::Codex(u) => u.main(w)?.clone(),
        };
        Some(NamedLimit {
            read_at: Some(read_at),
            ..l
        })
    }

    /// The same numbers as the automatic switch takes them (rule 1666): whole percents.
    pub fn reading(&self) -> auto_switch::Reading {
        let percent = |w| {
            self.main(w, 0)
                .and_then(|l| l.used)
                .map(|p| p.round().clamp(0.0, 100.0) as u8)
        };
        auto_switch::Reading {
            five_hour: percent(Window::FiveHour),
            weekly: percent(Window::Weekly),
            fable: match self {
                AccountUse::Claude(r) => (r.models.iter().flatten())
                    .find(|m| m.id() == FABLE)
                    .and_then(|m| m.limit)
                    .map(|l| l.used.round().clamp(0.0, 100.0) as u8),
                AccountUse::Codex(_) => None,
            },
        }
    }
}

/// Why an account's use could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unread {
    pub failure: Failure,
    /// Its login is proven absent. False when Flare cannot tell: a file that could not be read or is half written, or
    /// a login that may be in the system's keyring.
    pub gone: bool,
}

/// The block's title ("ACCOUNTS"), an account's head row, a limit's row, and the room under the last one.
pub const ACC_TITLE_H: f32 = 28.0;
pub const ACC_HEAD_H: f32 = 28.0;
pub const ACC_ROW_H: f32 = 22.0;
pub const ACC_FOOT: f32 = 6.0;

/// The limits a row is drawn for, in their order.
pub const MAIN: [Window; 2] = [Window::FiveHour, Window::Weekly];

/// One account, as the block needs it.
#[derive(Clone, PartialEq)]
pub struct Who {
    /// Its email, as the Accounts page shows it.
    pub name: String,
    pub in_use: bool,
    /// Its login is that of the account in use or of an earlier row: it is not asked.
    pub same_login: bool,
    pub signed_out: bool,
    /// The last known 5-hour and weekly limit, those its AI gives.
    pub used: Vec<NamedLimit>,
    /// When they were read (Unix seconds); `None`: never.
    pub at: Option<i64>,
    /// Why the last try gave nothing.
    pub failed: Option<Unread>,
    pub ai: AgentKind,
}

/// The name is an email: never in a log.
impl std::fmt::Debug for Who {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Who")
            .field("ai", &self.ai)
            .field("in_use", &self.in_use)
            .field("same_login", &self.same_login)
            .field("signed_out", &self.signed_out)
            .field("used", &self.used)
            .field("at", &self.at)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

/// One row of the block: an account's head (its name, and its state at the right) or one of its limits.
#[derive(Clone, PartialEq)]
pub struct Line {
    pub head: bool,
    pub name: String,
    pub value: String,
    pub tone: i32,
    /// Not a fresh reading: drawn dim, whatever its tone.
    pub dim: bool,
    pub y: f32,
    pub h: f32,
}

/// A head's name is an email: never in a log.
impl std::fmt::Debug for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = if self.head {
            "(hidden)"
        } else {
            self.name.as_str()
        };
        f.debug_struct("Line")
            .field("head", &self.head)
            .field("name", &name)
            .field("value", &self.value)
            .field("tone", &self.tone)
            .field("dim", &self.dim)
            .field("y", &self.y)
            .field("h", &self.h)
            .finish()
    }
}

/// Why an account's last try gave nothing, in the few words a head row has room for. A login that is proven absent is
/// [`Who::signed_out`]; here it only could not be read.
fn why_words(ai: AgentKind, f: Failure) -> &'static str {
    match f {
        Failure::NoLogin => "No login to read",
        // Flare never refreshes a login: Claude Code does it when the account is used.
        Failure::Expired if ai == AgentKind::Claude => "Login expired, renews when used",
        Failure::Expired => "Login expired",
        Failure::Refused => "Login refused",
        Failure::Busy => "Busy, asked again later",
        Failure::Network => "No connection",
        Failure::Unexpected => "Unexpected answer",
    }
}

/// How old a reading is: "2 h 10 m ago". One from ahead of the clock has no age to say.
fn age_text(age: i64) -> String {
    if age < 0 {
        return "Old reading".to_string();
    }
    format!("{} ago", uptime_text(age.max(60) as u64))
}

/// What one account's rows say.
#[derive(Default)]
struct Said {
    words: Vec<String>,
    tone: i32,
    dim: bool,
    /// Each limit's name, value, tone and whether it is dim.
    rows: Vec<(&'static str, String, i32, bool)>,
}

fn row_name(w: Window) -> &'static str {
    match w {
        Window::FiveHour => "5-hour",
        _ => "Weekly",
    }
}

fn said(w: &Who, now_unix: i64, tz: &dyn Fn(i64) -> [i32; 7]) -> Said {
    let mut out = Said::default();
    if w.in_use {
        out.words.push("In use".to_string());
    }
    if w.signed_out || w.same_login {
        let word = if w.signed_out {
            "Signed out"
        } else {
            "Same login"
        };
        out.words.push(word.to_string());
        return out;
    }
    let live = AiUsage {
        limits: w.used.clone(),
        ..AiUsage::default()
    }
    .live(now_unix);
    let limits: Vec<&NamedLimit> = MAIN.iter().filter_map(|m| live.main(*m)).collect();
    // A limit may be older than the newest reading, which did not give it.
    let read = |l: &NamedLimit| l.read_at.or(w.at);
    let recent = |at: i64| (0..=FRESH_FOR_S).contains(&now_unix.saturating_sub(at));
    let fresh = |l: &NamedLimit| w.failed.is_none() && read(l).is_some_and(recent);
    let known = || limits.iter().filter(|l| l.used.is_some());
    let dash = |m: Window| (row_name(m), NONE.to_string(), 0, false);

    if let Some(u) = w.failed {
        out.words.push(why_words(w.ai, u.failure).to_string());
        out.dim = true;
    }
    if known().next().is_none() {
        // Nothing holds any more: a failure says why; an old reading is like none, and the next one is on its way.
        if w.failed.is_none() {
            if !w.at.is_some_and(recent) {
                out.words.push("Asking".to_string());
                out.rows = Vec::from(MAIN.map(dash));
            } else if limits.is_empty() {
                out.words.push("No limits yet".to_string());
            } else {
                out.rows = limits.iter().map(|l| dash(l.window)).collect();
            }
        }
        return out;
    }
    let spent = known().any(|l| l.used.is_some_and(|u| u.round() >= f32::from(LIMIT_PCT)));
    if spent && w.failed.is_none() {
        out.words.push("At its limit".to_string());
        out.tone = 2;
    }
    if known().any(|l| !fresh(l)) {
        out.dim = true;
        let oldest = known().filter_map(|l| read(l)).min();
        out.words
            .extend(oldest.map(|at| age_text(now_unix.saturating_sub(at))));
    }
    for l in &limits {
        if l.used.is_none() {
            out.rows.push(dash(l.window));
            continue;
        }
        let fresh = fresh(l);
        // With no time of reading nothing is said of the pace.
        let l = NamedLimit {
            read_at: read(l).filter(|_| fresh),
            ..(*l).clone()
        };
        let (fraction, _, detail) = limit_parts(&l, now_unix, tz);
        out.rows
            .push((row_name(l.window), detail, tone(fraction), !fresh));
    }
    out
}

/// The rows of every account's limits, and the height of the block they stand in, its title included (Slint draws
/// that one in the first [`ACC_TITLE_H`]): the account in use first, then the order given. One account alone draws no
/// block.
pub fn lines(all: &[Who], now_unix: i64, tz: &dyn Fn(i64) -> [i32; 7]) -> (Vec<Line>, f32) {
    if all.len() < 2 {
        return (Vec::new(), 0.0);
    }
    let mut out = Vec::new();
    let mut y = ACC_TITLE_H;
    let first = all.iter().filter(|w| w.in_use);
    for w in first.chain(all.iter().filter(|w| !w.in_use)) {
        let s = said(w, now_unix, tz);
        out.push(Line {
            head: true,
            name: w.name.clone(),
            value: s.words.join(" \u{b7} "),
            tone: s.tone,
            dim: s.dim,
            y,
            h: ACC_HEAD_H,
        });
        y += ACC_HEAD_H;
        for (name, value, tone, dim) in s.rows {
            out.push(Line {
                head: false,
                name: name.to_string(),
                value,
                tone,
                dim,
                y,
                h: ACC_ROW_H,
            });
            y += ACC_ROW_H;
        }
    }
    (out, y + ACC_FOOT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage_feed::Limit;

    const NOW: i64 = 1_796_000_000;

    fn claude(five: f32, week: Option<f32>) -> AccountUse {
        let limit = |used| Limit {
            used,
            resets_at: NOW + 3_600,
        };
        AccountUse::Claude(Report {
            five_hour: Some(limit(five)),
            weekly: week.map(limit),
            models: None,
        })
    }

    /// Rule 1666: whole percents, a limit the AI did not give stays unknown, and a Codex model limit never counts as a
    /// main one.
    #[test]
    fn a_use_reads_as_the_automatic_switch_reads_it() {
        let r = claude(99.6, None).reading();
        assert_eq!((r.five_hour, r.weekly), (Some(100), None));
        assert!(r.spent());
        let r = claude(99.4, Some(0.4)).reading();
        assert_eq!((r.five_hour, r.weekly), (Some(99), Some(0)));
        assert_eq!(r.fable, None, "the account names no such limit");
        let AccountUse::Claude(mut with) = claude(20.0, Some(20.0)) else {
            unreachable!("made above");
        };
        with.models = Some(vec![crate::usage_feed::ModelLimit {
            name: "Fable".into(),
            limit: with.weekly.map(|l| Limit { used: 99.6, ..l }),
        }]);
        let r = AccountUse::Claude(with).reading();
        assert!(!r.spent() && r.fable_spent());
        let codex = AccountUse::Codex(AiUsage {
            limits: vec![
                NamedLimit::pct(Some("spark"), Window::FiveHour, "5-hour", 100.0, None),
                NamedLimit::pct(None, Window::Weekly, "Weekly", 33.3, Some(NOW)),
            ],
            ..AiUsage::default()
        });
        let r = codex.reading();
        assert_eq!((r.five_hour, r.weekly), (None, Some(33)));
        assert!(AccountUse::Codex(AiUsage::default()).reading().empty());
    }

    /// Each main limit keeps its reset time and carries the time of its reading.
    #[test]
    fn a_main_limit_has_its_reset_and_its_time_of_reading() {
        let u = claude(40.0, Some(62.0));
        let l = u.main(Window::Weekly, NOW).unwrap();
        assert_eq!((l.name.as_str(), l.used), ("Weekly", Some(62.0)));
        assert_eq!((l.resets_at, l.read_at), (Some(NOW + 3_600), Some(NOW)));
        assert_eq!(l.span, Some(604_800));
        assert_eq!(u.main(Window::Other, NOW), None);
        let codex = AccountUse::Codex(AiUsage {
            limits: vec![NamedLimit::pct(
                None,
                Window::FiveHour,
                "5-hour",
                18.0,
                Some(NOW + 60),
            )],
            ..AiUsage::default()
        });
        let l = codex.main(Window::FiveHour, NOW).unwrap();
        assert_eq!((l.resets_at, l.read_at), (Some(NOW + 60), Some(NOW)));
    }

    /// Rule 1409: what a call gives back, good or bad, never holds the login it was made with.
    #[test]
    fn the_debug_of_a_use_or_a_failure_holds_no_token() {
        const SECRET: &str = "access-SECRET";
        let creds = format!(
            r#"{{"claudeAiOauth":{{"accessToken":"{SECRET}","refreshToken":"{SECRET}-r"}}}}"#
        );
        let body = r#"{"five_hour":{"utilization":10,"resets_at":"2026-12-06T01:00:00Z"}}"#;
        let auth = format!(
            r#"{{"tokens":{{"access_token":"{SECRET}","refresh_token":"{SECRET}-r","account_id":"{SECRET}-a"}}}}"#
        );
        let claude = |status| {
            crate::usage_api::fetch_with(Some(creds.clone()), NOW, |_| Ok((status, body.into())))
                .map(AccountUse::Claude)
        };
        let codex = |status| {
            let body = r#"{"plan_type":"plus"}"#;
            crate::codex_usage::fetch_with(
                Some(auth.clone()),
                NOW,
                |_, _| Ok((status, body.into())),
                || None,
            )
            .map(|r| AccountUse::Codex(r.usage))
        };
        for got in [claude(200), claude(401), codex(200), codex(401)] {
            let got = got.map_err(|failure| Unread {
                failure,
                gone: false,
            });
            assert!(!format!("{got:?}").contains("SECRET"));
        }
        assert!(claude(200).is_ok() && codex(200).is_ok());
    }

    const MIN: i64 = 60;
    const HOUR: i64 = 3_600;

    /// UTC, near enough: the tests look at the hour and the day only.
    fn utc(ms: i64) -> [i32; 7] {
        let s = ms / 1000;
        let day = (s / 86_400 % 28) as i32 + 1;
        let (h, m) = ((s / 3600 % 24) as i32, (s / 60 % 60) as i32);
        [2026, 12, day, h, m, 0, 0]
    }

    /// An account read at `at`: `five` percent of a 5-hour window that resets in two hours, `week` of a weekly one that
    /// resets in three days.
    fn who(name: &str, five: f32, week: f32, at: i64) -> Who {
        let limit = |w, name, used, left| NamedLimit {
            read_at: Some(at),
            ..NamedLimit::pct(None, w, name, used, Some(NOW + left))
        };
        Who {
            name: name.to_string(),
            in_use: false,
            same_login: false,
            signed_out: false,
            used: vec![
                limit(Window::FiveHour, "5-hour", five, 2 * HOUR),
                limit(Window::Weekly, "Weekly", week, 72 * HOUR),
            ],
            at: Some(at),
            failed: None,
            ai: AgentKind::Claude,
        }
    }

    fn in_use() -> Who {
        Who {
            in_use: true,
            ..who("name@example.com", 10.0, 20.0, NOW)
        }
    }

    fn failed(failure: Failure) -> Option<Unread> {
        Some(Unread {
            failure,
            gone: false,
        })
    }

    /// The rows of `w` beside an account in use, its head first.
    fn rows(w: Who) -> Vec<Line> {
        let (l, _) = lines(&[in_use(), w], NOW, &utc);
        let second = l.iter().rposition(|l| l.head).unwrap();
        l[second..].to_vec()
    }

    /// The account in use comes first and says so, whatever the list's order; the rows follow each other down.
    #[test]
    fn the_account_in_use_is_first_and_marked() {
        let all = [
            who("work@company.com", 40.0, 85.0, NOW),
            who("side@example.com", 1.0, 96.0, NOW),
            in_use(),
        ];
        let (l, h) = lines(&all, NOW, &utc);
        let heads: Vec<(&str, &str)> = l
            .iter()
            .filter(|l| l.head)
            .map(|l| (l.name.as_str(), l.value.as_str()))
            .collect();
        assert!(
            heads
                == [
                    ("name@example.com", "In use"),
                    ("work@company.com", ""),
                    ("side@example.com", ""),
                ]
        );
        let names: Vec<&str> = l[1..3].iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["5-hour", "Weekly"]);
        // The popover's own words, and its present warning tones.
        assert!(l[1].value.starts_with("10% \u{b7} "), "{}", l[1].value);
        assert!(l[1].value.contains(" \u{b7} in 2 h 0 m"));
        assert!(l[1].value.ends_with(" \u{b7} will last"));
        assert_eq!((l[4].tone, l[5].tone, l[8].tone), (0, 1, 2));
        assert!(l.iter().all(|l| !l.dim));
        let mut y = ACC_TITLE_H;
        for l in &l {
            assert_eq!(l.y, y);
            y += l.h;
        }
        assert_eq!(h, y + ACC_FOOT);
    }

    /// Any failure and any age: the head says it, the number is dim and nothing is said of its pace.
    #[test]
    fn an_old_or_failed_reading_never_looks_fresh() {
        use AgentKind::{Claude, Codex};
        for (ai, f, words) in [
            (Claude, Failure::Expired, "Login expired, renews when used"),
            (Codex, Failure::Expired, "Login expired"),
            (Claude, Failure::Refused, "Login refused"),
            (Claude, Failure::Busy, "Busy, asked again later"),
            (Claude, Failure::Network, "No connection"),
            (Codex, Failure::Unexpected, "Unexpected answer"),
        ] {
            let l = rows(Who {
                ai,
                failed: failed(f),
                ..who("work@company.com", 62.0, 20.0, NOW - 2 * MIN)
            });
            assert_eq!(l[0].value, format!("{words} \u{b7} 2 m ago"));
            assert_eq!(l.len(), 3);
            assert!(l.iter().all(|l| l.dim), "{words}");
            assert!(l[1].value.starts_with("62%") && l[1].value.ends_with("in 2 h 0 m"));
            // Never read: the reason alone.
            let l = rows(Who {
                ai,
                failed: failed(f),
                used: Vec::new(),
                at: None,
                ..who("work@company.com", 0.0, 0.0, NOW)
            });
            assert_eq!((l.len(), l[0].value.as_str()), (1, words));
        }
        let old = |ago| rows(who("work@company.com", 62.0, 20.0, NOW - ago));
        let l = old(FRESH_FOR_S);
        assert_eq!(l[0].value, "");
        assert!(l[1].value.ends_with("runs out early") && !l[1].dim);
        let l = old(FRESH_FOR_S + 1);
        assert_eq!(l[0].value, "5 m ago");
        assert!(l.iter().all(|l| l.dim) && l[1].value.ends_with("in 2 h 0 m"));
        assert_eq!(old(130 * MIN)[0].value, "2 h 10 m ago");
        let l = old(-MIN);
        assert_eq!(l[0].value, "Old reading");
        assert!(l.iter().all(|l| l.dim) && l[1].value.ends_with("in 2 h 0 m"));
        // One limit was not in the newest reading: that row alone is dim, and the head gives its age.
        let mut w = who("work@company.com", 62.0, 20.0, NOW);
        w.used[1].read_at = Some(NOW - HOUR);
        let l = rows(w);
        assert_eq!(l[0].value, "1 h 0 m ago");
        assert_eq!((l[1].dim, l[2].dim), (false, true));
    }

    /// Signed out, or one login in two rows: the word alone, whatever was read before.
    #[test]
    fn a_signed_out_account_says_so_and_shows_no_numbers() {
        let w = who("work@company.com", 62.0, 20.0, NOW);
        let l = rows(Who {
            signed_out: true,
            failed: Some(Unread {
                failure: Failure::NoLogin,
                gone: true,
            }),
            ..w.clone()
        });
        assert_eq!((l.len(), l[0].value.as_str()), (1, "Signed out"));
        let l = rows(Who {
            same_login: true,
            ..w.clone()
        });
        assert_eq!((l.len(), l[0].value.as_str()), (1, "Same login"));
        let me = Who {
            signed_out: true,
            ..in_use()
        };
        let (l, _) = lines(&[w, me], NOW, &utc);
        assert_eq!(l[0].value, "In use \u{b7} Signed out");
        assert!(l[1].head);
    }

    #[test]
    fn an_account_at_its_limit_says_so_in_danger() {
        let l = rows(who("work@company.com", 12.0, 99.6, NOW));
        assert_eq!((l[0].value.as_str(), l[0].tone), ("At its limit", 2));
        assert_eq!((l[1].tone, l[2].tone, l[0].dim), (0, 2, false));
        assert!(l[2].value.starts_with("100%"));
        let l = rows(who("work@company.com", 12.0, 99.4, NOW));
        assert_eq!((l[0].value.as_str(), l[0].tone), ("", 0));
        // It lasts until the reset, so an old reading still says it, with its age.
        let l = rows(who("work@company.com", 100.0, 1.0, NOW - 20 * MIN));
        assert_eq!(l[0].value, "At its limit \u{b7} 20 m ago");
        assert!(l[0].dim);
        // Over once it has reset.
        let mut w = who("work@company.com", 100.0, 1.0, NOW);
        w.used[0].resets_at = Some(NOW);
        assert_eq!(rows(w)[0].value, "");
    }

    #[test]
    fn a_login_that_cannot_be_read_is_never_called_signed_out() {
        let l = rows(Who {
            failed: failed(Failure::NoLogin),
            used: Vec::new(),
            at: None,
            ai: AgentKind::Codex,
            ..who("work@company.com", 0.0, 0.0, NOW)
        });
        assert_eq!((l.len(), l[0].value.as_str()), (1, "No login to read"));
    }

    /// Rule 1402: after its reset a number is no longer true. With nothing left of an old reading it is as if there
    /// were none.
    #[test]
    fn a_passed_reset_reads_the_dash() {
        let mut w = who("work@company.com", 62.0, 20.0, NOW - 3 * MIN);
        w.used[0].resets_at = Some(NOW);
        let l = rows(w.clone());
        assert_eq!((l[1].value.as_str(), l[1].tone), (NONE, 0));
        assert!(l[2].value.starts_with("20%"));
        w.used[1].resets_at = Some(NOW - 1);
        let l = rows(w.clone());
        assert_eq!((l.len(), l[0].value.as_str()), (3, ""));
        assert!(l[1].value == NONE && l[2].value == NONE);
        let l = rows(Who {
            failed: failed(Failure::Network),
            ..w.clone()
        });
        assert_eq!((l.len(), l[0].value.as_str()), (1, "No connection"));
        for used in [w.used.clone(), Vec::new()] {
            let l = rows(Who {
                at: Some(NOW - HOUR),
                used,
                ..w.clone()
            });
            assert_eq!((l.len(), l[0].value.as_str()), (3, "Asking"));
            assert!(l[1].value == NONE && l[2].value == NONE);
        }
        // Its AI gives one limit only, or none.
        w.used.remove(0);
        assert_eq!(rows(w.clone()).len(), 2);
        w.used.clear();
        let l = rows(w);
        assert_eq!((l.len(), l[0].value.as_str()), (1, "No limits yet"));
    }

    #[test]
    fn one_account_draws_no_block() {
        assert_eq!(lines(&[in_use()], NOW, &utc), (Vec::new(), 0.0));
        assert_eq!(lines(&[], NOW, &utc), (Vec::new(), 0.0));
    }

    #[test]
    fn the_debug_never_shows_an_email() {
        let all = [in_use(), who("work@company.com", 40.0, 5.0, NOW)];
        let (l, _) = lines(&all, NOW, &utc);
        let text = format!("{all:?} {l:?}");
        assert!(!text.contains('@') && text.contains("5-hour"));
    }
}
