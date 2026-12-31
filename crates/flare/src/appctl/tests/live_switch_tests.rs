//! The live account switch in the real window controller (rules 1660 to 1667 and 1730 to 1734): fake shells and the
//! accounts' fake door. No relay port, real program, login or home is touched.

use std::sync::atomic::{AtomicI64, Ordering};

use super::claude_sessions_tests::*;
use super::*;

const URL: &str = "http://127.0.0.1:4545";

/// The sample's accounts with the relay fallback on, read at start through the window's own queue.
fn with_live_accounts(f: &Fx) -> Arc<crate::accounts::FakeIo> {
    with_accounts_live(f, true, None)
}

/// The sample's accounts with the live switch on (`relay`: the hidden fallback too), on `clock` when given.
pub(super) fn with_accounts_live(
    f: &Fx,
    relay: bool,
    clock: Option<Arc<AtomicI64>>,
) -> Arc<crate::accounts::FakeIo> {
    with_accounts_live_set(f, relay, clock, |_| {})
}

/// [`with_accounts_live`]; `set` gives the stand-in its answers before anybody asks: the card asks at once (rule 2217).
pub(super) fn with_accounts_live_set(
    f: &Fx,
    relay: bool,
    clock: Option<Arc<AtomicI64>>,
    set: impl FnOnce(&crate::accounts::FakeIo),
) -> Arc<crate::accounts::FakeIo> {
    let io = Arc::new(crate::accounts::FakeIo::sample(std::path::PathBuf::from(
        "prof",
    )));
    io.set_no_login("claude", "5be0a7c4");
    set(&io);
    let post: Post = {
        let q = f.q.clone();
        Arc::new(move |m| q.lock().unwrap().push_back(m))
    };
    let mut h = crate::accounts_page::AccountsHub::new(io.clone(), post);
    if let Some(c) = clock {
        h = h.with_clock(Arc::new(move || c.load(Ordering::SeqCst)));
    }
    let hub = Rc::new(RefCell::new(h));
    hub.borrow_mut().set_live(true);
    if relay {
        hub.borrow_mut()
            .set_relay(Some(crate::claude_relay::env_for(URL)));
    }
    f.ctl.borrow_mut().set_accounts(hub.clone());
    hub.borrow().start();
    f.pump_until("the accounts", |f| {
        f.ctl
            .borrow()
            .accounts_hub()
            .is_some_and(|h| h.borrow().signed_in("claude", "3fa9c2d1"))
    });
    io
}

fn active(f: &Fx) -> String {
    f.ctl
        .borrow()
        .accounts_hub()
        .map(|h| h.borrow().store().active_id("claude").to_string())
        .unwrap_or_default()
}

/// Rules 1660 and 1662: a tab from before the relay moves once the old way and comes back with the relay's variables;
/// a tab with them is never ended for a switch, and the toast says the tabs follow, with Undo.
#[test]
fn a_live_switch_never_ends_a_relay_tab_and_moves_an_old_one_once() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.open_tabs(&["C:\\old"]);
    idle_claude(&f, "C:\\old");
    let io = with_live_accounts(&f);
    // The tab from before the relay moves once to get its variables.
    f.pump_until("old's exit", |f| written(f, "C:\\old") == "/exit");
    boxed(&f, "C:\\old", "/exit");
    later(&f, crate::claude_sessions::ENTER_AFTER_MS);
    f.pump_until("old's Enter", |f| written(f, "C:\\old") == "/exit\r");
    prompt(&f, "C:\\old");
    f.pump_until("old's new shell", |f| f.made_with("C:\\old").len() == 2);
    let again = &f.made_with("C:\\old")[1];
    assert_eq!(env_var(again, "ANTHROPIC_BASE_URL").as_deref(), Some(URL));
    assert_eq!(
        env_var(again, "_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL").as_deref(),
        Some("1")
    );
    assert!(env_var(again, "CLAUDE_CONFIG_DIR").is_none());
    // A tab opened now has the relay's variables.
    f.open_tabs(&["C:\\new"]);
    idle_claude(&f, "C:\\new");
    assert_eq!(
        env_var(&f.made_with("C:\\new")[0], "ANTHROPIC_BASE_URL").as_deref(),
        Some(URL)
    );
    // A pick: the live login is switched, the store follows, and no tab is ended.
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("the switch", |f| active(f) == "3fa9c2d1");
    assert!(io.calls().iter().any(|c| c == "make-live claude 3fa9c2d1"));
    later(&f, 2_000);
    assert!(
        !written(&f, "C:\\new").contains("/exit"),
        "a relay tab is never ended"
    );
    assert_eq!(f.made_with("C:\\new").len(), 1);
    assert_eq!(
        f.made_with("C:\\old").len(),
        2,
        "the moved tab is not moved again"
    );
    let toast = f.h.comp.get_account_toast().to_string();
    assert_eq!(toast, "Switched to work@company.com. Tabs follow in 35 s.");
    assert_eq!(f.h.comp.get_account_toast_button().as_str(), "Undo");
    // Undo goes back.
    f.ctl.borrow_mut().account_toast_clicked();
    f.pump_until("back", |f| active(f) == crate::accounts::DEFAULT_ID);
    assert!(io.calls().iter().any(|c| c == "make-live claude default"));
}

/// Rule 1665: a failed switch leaves the account in use and says so, with no Undo.
#[test]
fn a_failed_live_switch_says_it_is_still_on_the_account() {
    let f = fx_with(Opts::default());
    f.start_restore_and_wait();
    let io = with_live_accounts(&f);
    *io.live_fails.lock().unwrap() = Some(crate::live_switch::Fail::OwnerUnknown);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("the toast", |f| !f.h.comp.get_account_toast().is_empty());
    assert_eq!(
        f.h.comp.get_account_toast().as_str(),
        "Couldn't switch. Still on name@example.com."
    );
    assert_eq!(f.h.comp.get_account_toast_button().as_str(), "");
    assert_eq!(active(&f), crate::accounts::DEFAULT_ID);
}

/// Rule 1667: Undo pressed while another switch still runs is never dropped: it runs once that one is done.
#[test]
fn an_undo_pressed_while_a_switch_runs_still_goes_back() {
    let f = fx_with(Opts::default());
    f.start_restore_and_wait();
    let io = with_live_accounts(&f);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("the switch", |f| active(f) == "3fa9c2d1");
    assert_eq!(f.h.comp.get_account_toast_button().as_str(), "Undo");
    // Another pick starts a switch; Undo is pressed before it is done.
    f.ctl.borrow_mut().quick_account_picked("5be0a7c4");
    f.ctl.borrow_mut().account_toast_clicked();
    f.pump_until("back to the default", |f| {
        active(f) == crate::accounts::DEFAULT_ID
            && f.ctl
                .borrow()
                .accounts_hub()
                .is_some_and(|h| !h.borrow().live_busy())
    });
    assert_eq!(
        io.live.lock().unwrap().as_str(),
        crate::accounts::DEFAULT_ID
    );
}

/// Rules 1730 and 1734: by default (no relay) a tab gets no relay variable, a tab from before reads the live login too
/// and is never moved, a pick ends no tab, and the toast says the tabs follow on their next message.
#[test]
fn by_default_a_live_switch_ends_no_tab_and_tabs_follow_on_their_next_message() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.open_tabs(&["C:\\old"]);
    idle_claude(&f, "C:\\old");
    let io = with_accounts_live(&f, false, None);
    f.open_tabs(&["C:\\new"]);
    let new = idle_claude(&f, "C:\\new");
    // What Flare gives the tab (the test's own process may run under a relay of its own).
    let given = f.ctl.borrow().deps.host.tab_env_of(&new);
    for var in [
        "ANTHROPIC_BASE_URL",
        "_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL",
        "CLAUDE_GATEWAY_ALLOW_LOOPBACK",
        "CLAUDE_CONFIG_DIR",
    ] {
        assert!(
            given.iter().all(|(k, _)| k != var),
            "{var} is not set: {given:?}"
        );
    }
    let made = &f.made_with("C:\\new")[0];
    assert_ne!(
        env_var(made, "ANTHROPIC_BASE_URL").as_deref(),
        Some(URL),
        "never a relay's address"
    );
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("the switch", |f| active(f) == "3fa9c2d1");
    assert!(io.calls().iter().any(|c| c == "make-live claude 3fa9c2d1"));
    later(&f, 2_000);
    for dir in ["C:\\old", "C:\\new"] {
        assert!(!written(&f, dir).contains("/exit"), "{dir} is never ended");
        assert_eq!(f.made_with(dir).len(), 1, "{dir} is not started again");
    }
    assert_eq!(
        f.h.comp.get_account_toast().as_str(),
        "Switched to work@company.com. Tabs follow on their next message."
    );
    assert_eq!(f.h.comp.get_account_toast_button().as_str(), "Undo");
}

/// Rule 1733: with no relay, a tab's `rate_limit` stop is a limit seen and switches by itself; the tab still stopped
/// is seen once, so it never counts as the new account's limit.
#[test]
fn a_rate_limit_stop_switches_by_itself_once() {
    let f = fx_with(Opts::default());
    f.start_restore_and_wait();
    let clock = Arc::new(AtomicI64::new(1_000_000));
    with_accounts_live(&f, false, Some(Arc::clone(&clock)));
    flare_settings::agent_prefs::set_auto_switch_on(&f.prefs, true);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    f.ctl.borrow_mut().live_step();
    f.pump();
    assert!(!hub.borrow().limit_rejected());
    assert_eq!(active(&f), crate::accounts::DEFAULT_ID);
    f.say(
        "C:\\a",
        &format!("\x1b]777;flare-agent;state=failed;kind=rate_limit;session={SID}\x07"),
    );
    f.pump_until("the stop", |f| {
        f.ctl.borrow().hub.failed_kind(&a) == Some("rate_limit")
    });
    f.ctl.borrow_mut().live_step();
    f.pump();
    assert_eq!(
        active(&f),
        crate::accounts::DEFAULT_ID,
        "a reading may still judge it"
    );
    clock.fetch_add(crate::auto_switch::JUDGE_S, Ordering::SeqCst);
    f.pump_until("the switch by itself", |f| {
        f.ctl.borrow_mut().live_step();
        active(f) == "3fa9c2d1"
    });
    assert_eq!(f.ctl.borrow().hub.failed_kind(&a), Some("rate_limit"));
    assert_eq!(
        f.h.comp.get_account_toast().as_str(),
        "Limit reached on name@example.com. Switched to work@company.com. 1 tab goes on by itself."
    );
    // Past the readings' wait and the cool-down, the same stopped tab is not a limit of the new account.
    clock.fetch_add(
        crate::auto_switch::COOL_DOWN_S + crate::accounts_page::READINGS_WAIT_S,
        Ordering::SeqCst,
    );
    for _ in 0..5 {
        f.ctl.borrow_mut().live_step();
        f.pump();
    }
    assert!(!hub.borrow().limit_rejected());
    assert_eq!(active(&f), "3fa9c2d1", "no second switch");
}

/// Rule 1733: while switching by itself is on, the usage call runs whatever the quick view shows; off again, it
/// follows the quick view.
#[test]
fn switching_by_itself_keeps_the_usage_call_running() {
    let f = fx_with(Opts::default());
    f.start_restore_and_wait();
    with_accounts_live(&f, false, None);
    f.ctl.borrow_mut().live_step();
    assert!(!f.ctl.borrow().auto_poll);
    flare_settings::agent_prefs::set_auto_switch_on(&f.prefs, true);
    f.ctl.borrow_mut().live_step();
    assert!(f.ctl.borrow().auto_poll);
    assert!(f.ctl.borrow().quick.api.running());
    flare_settings::agent_prefs::set_auto_switch_on(&f.prefs, false);
    f.ctl.borrow_mut().live_step();
    assert!(!f.ctl.borrow().auto_poll);
}

/// Rule 1733: with no relay and the quick view not asked for Claude, the usage call's answer at 100% switches by itself.
#[test]
fn the_usage_calls_answer_at_the_limit_switches_by_itself() {
    use crate::usage_api::{ApiAnswer, ClaudeReading};
    use crate::usage_feed::{Limit, Report, unix_now};
    let f = fx_with(Opts::default());
    f.start_restore_and_wait();
    with_accounts_live(&f, false, None);
    flare_settings::agent_prefs::set_auto_switch_on(&f.prefs, true);
    f.ctl.borrow_mut().live_step();
    assert!(f.ctl.borrow().quick.api.running());
    let account = f.ctl.borrow().quick.api.account();
    f.ctl.borrow_mut().on_msg(UiMsg::UsageApi(ApiAnswer {
        account,
        at_unix: unix_now(),
        result: Ok(ClaudeReading {
            report: Report {
                five_hour: Some(Limit {
                    used: 100.0,
                    resets_at: unix_now() + 3_600,
                }),
                ..Report::default()
            },
            ..ClaudeReading::default()
        }),
        retry_unix: unix_now() + 120,
    }));
    f.pump_until("the switch by itself", |f| {
        f.ctl.borrow_mut().live_step();
        active(f) == "3fa9c2d1"
    });
    assert_eq!(
        f.h.comp.get_account_toast().as_str(),
        "Limit reached on name@example.com. Switched to work@company.com."
    );
}
