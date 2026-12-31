//! How much of each account's weekly limit is used, in the window: the quick view's account menu and Settings > Accounts
//! show it (`account_week` words it). The accounts are asked while one of the two shows, through the pace each account
//! already has (rules 1410 and 1871), and for Settings only while the usage of that AI is read at all: its own switch in
//! Settings > Agents, and "Usage in the sidebar".

use flare_settings::quick_view::{hidden_ais, quickview_on};

use super::AppCtl;
use crate::usage_feed::AgentKind;
use flare_agent::kinds::RESUMABLE_AGENTS;

impl AppCtl {
    /// The user lets Flare read `ai`'s usage: the quick view is on and the AI is not hidden in it.
    fn usage_wanted(&self, ai: AgentKind) -> bool {
        quickview_on(&self.prefs) && !hidden_ais(&self.prefs).iter().any(|h| h == ai.as_str())
    }

    /// Settings' Accounts page shows an account of `ai` whose usage may be read.
    pub(super) fn accounts_page_reads(&self, ai: AgentKind) -> bool {
        self.quick.accounts_page
            && self.usage_wanted(ai)
            && (ai != AgentKind::Agy || self.quick.found.contains(&ai))
            && self.accounts.as_ref().is_some_and(|h| {
                h.try_borrow().is_ok_and(|h| {
                    h.loaded() && (h.store().of(ai.as_str())).is_some_and(|a| a.active().is_some())
                })
            })
    }

    /// Settings' Accounts page came to the front, or went.
    pub(super) fn accounts_page_shows(&mut self, on: bool) {
        self.quick.accounts_page = on;
        if on {
            let reads = RESUMABLE_AGENTS
                .into_iter()
                .filter(|a| self.accounts_page_reads(*a));
            self.limits_look(&reads.collect::<Vec<_>>());
        }
        self.quick_redraw();
    }

    /// The account menu opened.
    pub(super) fn quick_account_opened(&mut self) {
        self.limits_look(&[self.quick_ai()]);
        self.quick_redraw();
    }

    /// Old readings of the accounts of `ais` are asked again as soon as each one's pace allows.
    fn limits_look(&mut self, ais: &[AgentKind]) {
        if let Some(h) = &self.accounts {
            let mut h = h.borrow_mut();
            for ai in ais {
                h.limits_opened(ai.as_str());
            }
        }
        self.quick_poke_old(ais);
    }

    /// Asks the next account not in use, one at a time: those of `open`, the AI whose popover or account menu is open,
    /// and those Settings' Accounts page shows. While the card shows (`card`) the others are asked too, slowly (rule
    /// 2217).
    pub(super) fn account_limits_step(&self, open: Option<AgentKind>, card: bool) {
        let slow = if card { self.quick_ais() } else { Vec::new() };
        for ai in RESUMABLE_AGENTS {
            let reads = open == Some(ai) || self.accounts_page_reads(ai);
            if let Some(h) = &self.accounts
                && let Ok(mut h) = h.try_borrow_mut()
            {
                if !reads && slow.contains(&ai) {
                    h.limits_step_slow(ai.as_str());
                } else {
                    h.limits_step(ai.as_str(), reads);
                }
            }
        }
    }

    /// Gives the accounts how much of each one's weekly limit is used, and draws Settings' Accounts page again when that
    /// changed.
    pub(super) fn account_weeks_step(&mut self) {
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        for ai in RESUMABLE_AGENTS {
            let (active, failed) = self.limits_in_use(ai);
            let off = !self.usage_wanted(ai);
            // agy with an API key leaves the AIs with limits (its source is then never asked again).
            let none = ai == AgentKind::Agy && self.quick.looked && !self.quick.found.contains(&ai);
            if let Ok(mut h) = hub.try_borrow_mut() {
                self.quick.weeks_due |= h.set_weeks(ai.as_str(), &active, failed, off, none);
            }
        }
        if self.quick.weeks_due
            && self.quick.accounts_page
            && let Some(s) = self.settings.clone()
            && let Ok(mut s) = s.try_borrow_mut()
        {
            self.quick.weeks_due = false;
            s.accounts_changed();
        }
    }
}
