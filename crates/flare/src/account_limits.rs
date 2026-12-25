//! What one account's usage call gives (rules 1464 and 1666), in one shape for every AI: read through
//! `accounts::AccountsIo::usage_of` with that account's own login. Pure: no file, no call, no token and no email here.

use crate::auto_switch;
use crate::usage_api::Failure;
use crate::usage_feed::{AiUsage, NamedLimit, Report, Window};

/// One account's use, as its AI gives it.
#[derive(Clone, Debug, PartialEq)]
pub enum AccountUse {
    Claude(Report),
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
}
