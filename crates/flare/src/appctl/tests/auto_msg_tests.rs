//! "Continue after a usage limit" in the real window controller: fake shells, Claude's own hook signals, usage answers
//! handed in as the worker posts them, and a wall clock of the test's own. No network, no real process, no real login.

use std::sync::atomic::{AtomicI64, Ordering};

use super::claude_sessions_tests::*;
use super::live_switch_tests::with_accounts_live;
use super::*;
use crate::appctl::auto_msg_glue::TIMER;
use crate::auto_msg::AFTER_RESET_S;
use crate::claude_sessions::{CANCEL_CONTINUE, ENTER_AFTER_MS, Outcome};
use crate::usage_feed::{Limit, Report};
use flare_settings::agent_prefs::{set_auto_switch_on, set_limit_continue_on};

const T0: i64 = 1_796_000_000;
const RESET: i64 = T0 + 3_600;
const WORDS: &str = "Continue where you left off.";

/// The window's wall clock is the test's from here on.
fn wall(f: &Fx) -> Rc<Cell<i64>> {
    let at = Rc::new(Cell::new(T0));
    let c = Rc::clone(&at);
    f.ctl
        .borrow_mut()
        .auto_msg
        .set_clock(Rc::new(move || c.get()));
    at
}

fn switch(f: &Fx, on: bool) {
    set_limit_continue_on(&f.prefs, on);
    f.pump();
}

fn go_to(f: &Fx, wall: &Rc<Cell<i64>>, at: i64) {
    wall.set(at);
    later(f, 100);
}

/// Claude's turn in `cwd` stops on the usage limit.
fn limited(f: &Fx, cwd: &str) {
    let id = id_of(f, cwd);
    f.say(
        cwd,
        &format!(
            "\x1b]777;flare-agent;state=working;session={SID}\x07\
             \x1b]777;flare-agent;state=failed;kind=rate_limit;session={SID}\x07"
        ),
    );
    f.pump_until("the stop", |f| {
        f.ctl.borrow().hub.failed_kind(&id) == Some("rate_limit")
    });
}

/// The usage call answers at `at`: the 5-hour limit, and a weekly one with room.
fn usage(f: &Fx, at: i64, used: f32, resets_at: i64) {
    let account = f.ctl.borrow().quick.api.account();
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::UsageApi(crate::usage_api::ApiAnswer {
            account,
            at_unix: at,
            result: Ok(crate::usage_api::ClaudeReading {
                report: Report {
                    five_hour: Some(Limit { used, resets_at }),
                    weekly: Some(Limit {
                        used: 20.0,
                        resets_at: T0 + 400_000,
                    }),
                    fable: None,
                },
                ..Default::default()
            }),
            retry_unix: at + 120,
        }));
    f.pump();
}

fn api_runs(f: &Fx) -> bool {
    f.ctl.borrow().quick.api.running()
}

fn waits(f: &Fx) -> bool {
    f.ctl.borrow().auto_msg.limits.active()
}

fn lines(f: &Fx) -> Vec<String> {
    f.ctl.borrow().claude_run.line_tabs()
}

fn tip(f: &Fx) -> String {
    f.row(0).tip.to_string()
}

/// One Claude tab that stopped on the limit at [`T0`], with the switch on and the process poll's word that it is Claude.
fn stopped() -> (Fx, String, Rc<Cell<i64>>) {
    let f = fx();
    let at = wall(&f);
    switch(&f, true);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    limited(&f, "C:\\a");
    (f, a, at)
}

/// The same, with the reset passed and a reading that shows room: due at [`RESET`] + [`AFTER_RESET_S`].
fn ready() -> (Fx, String, Rc<Cell<i64>>) {
    let (f, a, at) = stopped();
    usage(&f, T0 + 10, 100.0, RESET);
    go_to(&f, &at, RESET);
    usage(&f, RESET + 5, 2.0, RESET + 18_000);
    assert!(waits(&f));
    (f, a, at)
}

#[test]
fn off_types_nothing() {
    let f = fx();
    let at = wall(&f);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    limited(&f, "C:\\a");
    assert!(!waits(&f) && !api_runs(&f), "nothing is asked");
    assert!(!tip(&f).contains("reset"), "{}", tip(&f));
    go_to(&f, &at, RESET + 600);
    assert!(lines(&f).is_empty());
    assert!(!crate::timer_registry::running(TIMER));
    // On now: this stop is from before.
    switch(&f, true);
    assert!(!waits(&f) && !api_runs(&f));
    assert_eq!(written(&f, "C:\\a"), "");
}

/// The whole way: the reset time is asked for, nothing is asked until the reset, room is proved, and one line goes in
/// between two looks at the processes.
#[test]
fn a_limited_claude_is_continued_after_the_reset() {
    let (f, a, at) = stopped();
    assert!(api_runs(&f), "the reset time is asked for");
    usage(&f, T0 + 10, 100.0, RESET);
    assert!(waits(&f) && !api_runs(&f), "known: nothing more is asked");
    go_to(&f, &at, RESET - 1);
    assert!(!api_runs(&f));
    go_to(&f, &at, RESET);
    assert!(api_runs(&f), "the reset is to be proved");
    go_to(&f, &at, RESET + 300);
    assert!(lines(&f).is_empty(), "the time alone is no proof");
    usage(&f, RESET + 301, 2.0, RESET + 18_000);
    assert_eq!(lines(&f), [a.clone()]);
    assert_eq!(written(&f, "C:\\a"), "", "not before the look");
    poll_says(&f, &a, true);
    f.pump_until("the words", |f| written(f, "C:\\a") == WORDS);
    boxed(&f, "C:\\a", WORDS);
    later(&f, ENTER_AFTER_MS);
    poll_says(&f, &a, true);
    f.pump_until("the Enter", |f| written(f, "C:\\a") == format!("{WORDS}\r"));
    assert_eq!(lines_done(&f), [Outcome::Sent]);
    assert!(!waits(&f) && !api_runs(&f));
    // The same stop never gets a second one.
    boxed(&f, "C:\\a", "");
    go_to(&f, &at, RESET + 900);
    later(&f, 60_000);
    assert_eq!(written(&f, "C:\\a"), format!("{WORDS}\r"));
}

#[test]
fn a_menu_a_question_or_a_draft_gets_nothing() {
    let (f, a, at) = ready();
    f.say("C:\\a", "\x1b[2J\x1b[3J\x1b[H  Some other screen\r\n");
    f.pump_until("no box", |f| {
        f.ctl.borrow().claude_facts(&a).prompt_box.is_none()
    });
    go_to(&f, &at, RESET + AFTER_RESET_S);
    assert!(lines(&f).is_empty(), "no prompt box");
    boxed(&f, "C:\\a", "half a thought");
    go_to(&f, &at, RESET + 100);
    assert!(lines(&f).is_empty(), "a draft");
    assert!(waits(&f), "it still waits");
    boxed(&f, "C:\\a", "");
    go_to(&f, &at, RESET + 120);
    assert_eq!(lines(&f), [a]);

    let (f, a, at) = ready();
    f.say("C:\\a", OSC_QUESTION);
    f.pump_until("the question", |f| f.ctl.borrow().hub.question_up(&a));
    go_to(&f, &at, RESET + AFTER_RESET_S);
    assert!(lines(&f).is_empty());
    assert_eq!(written(&f, "C:\\a"), "");
}

#[test]
fn a_plain_shell_after_claude_left_gets_nothing() {
    let (f, a, at) = ready();
    f.agent_exits(&a);
    f.pump();
    go_to(&f, &at, RESET + AFTER_RESET_S);
    later(&f, 60_000);
    assert!(lines(&f).is_empty() && !waits(&f));
    assert_eq!(written(&f, "C:\\a"), "");
    // It leaves while the line waits for its look: the look finds no Claude.
    let (f, a, at) = ready();
    go_to(&f, &at, RESET + AFTER_RESET_S);
    assert_eq!(lines(&f), [a.clone()]);
    poll_says(&f, &a, false);
    later(&f, crate::claude_sessions::LINE_LOOK_MS);
    assert_eq!(written(&f, "C:\\a"), "");
    assert!(lines(&f).is_empty());
}

/// A new prompt is a use of the session: the wait is over, also for a line that waits for its look.
#[test]
fn a_new_prompt_ends_the_wait() {
    let (f, a, at) = ready();
    go_to(&f, &at, RESET + AFTER_RESET_S);
    assert_eq!(lines(&f), [a.clone()]);
    f.say(
        "C:\\a",
        &format!("\x1b]777;flare-agent;state=working;session={SID}\x07"),
    );
    f.pump_until("the prompt", |f| {
        f.ctl.borrow().hub.failed_kind(&a).is_none()
    });
    later(&f, 100);
    assert!(lines(&f).is_empty() && !waits(&f));
    assert_eq!(written(&f, "C:\\a"), "");
}

fn active(f: &Fx) -> String {
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    hub.borrow().store().active_id("claude").to_string()
}

/// Rules 1666 and 1733: with "Switch account at the limit" on, the switch takes the stop and the line never comes.
#[test]
fn the_account_switch_goes_first_and_cancels_the_wait() {
    let f = fx();
    f.start_restore_and_wait();
    let at = wall(&f);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    with_accounts_live(&f, false, Some(Arc::clone(&clock)));
    set_auto_switch_on(&f.prefs, true);
    switch(&f, true);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    limited(&f, "C:\\a");
    f.pump_until("the switch by itself", |f| {
        f.ctl.borrow_mut().claude_step();
        active(f) == "3fa9c2d1"
    });
    assert_eq!(f.ctl.borrow().hub.failed_kind(&a), Some("rate_limit"));
    assert!(!waits(&f), "the wait went with the old account");
    usage(&f, T0 + 60, 100.0, RESET);
    go_to(&f, &at, RESET);
    usage(&f, RESET + 5, 2.0, RESET + 18_000);
    go_to(&f, &at, RESET + 600);
    assert!(lines(&f).is_empty());
    assert_eq!(written(&f, "C:\\a"), "");
}

/// No account has room, so the stop waits for its reset. Once that is proved, the old refusal moves no account any more.
#[test]
fn a_continued_stop_never_switches_the_account_later() {
    use crate::auto_switch::Reading;
    let f = fx();
    f.start_restore_and_wait();
    let at = wall(&f);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let io = with_accounts_live(&f, false, Some(Arc::clone(&clock)));
    let other = |five: u8| {
        let r = Reading {
            five_hour: Some(five),
            weekly: Some(10),
        };
        *io.usages.lock().unwrap() = vec![("3fa9c2d1".to_string(), r)];
    };
    other(100);
    set_auto_switch_on(&f.prefs, true);
    switch(&f, true);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    limited(&f, "C:\\a");
    f.pump_until("no account has room", |f| {
        f.ctl.borrow_mut().claude_step();
        f.h.comp.get_account_toast().as_str() == "All accounts are at their limit."
    });
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    assert!(hub.borrow().limit_rejected());
    usage(&f, T0 + 10, 100.0, RESET);
    go_to(&f, &at, RESET);
    assert!(waits(&f));
    usage(&f, RESET + 5, 2.0, RESET + 18_000);
    assert!(!hub.borrow().limit_rejected());
    // The other account has room now, and Flare reads that.
    other(0);
    let asked = || {
        let calls = io.calls();
        calls
            .iter()
            .filter(|c| *c == "usage claude 3fa9c2d1")
            .count()
    };
    let before = asked();
    clock.fetch_add(crate::auto_switch::PARKED_EVERY_S, Ordering::SeqCst);
    f.pump_until("the other account's reading", |f| {
        f.ctl.borrow_mut().claude_step();
        asked() > before && !hub.borrow().switch_pending()
    });
    for _ in 0..5 {
        f.ctl.borrow_mut().claude_step();
        f.pump();
    }
    assert_eq!(active(&f), crate::accounts::DEFAULT_ID);
    go_to(&f, &at, RESET + AFTER_RESET_S);
    assert_eq!(lines(&f), [a]);
}

#[test]
fn a_tab_on_another_account_or_in_wsl_is_left_alone() {
    let f = fx();
    f.start_restore_and_wait();
    with_accounts(&f);
    wall(&f);
    switch(&f, true);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.open_tabs(&["C:\\a"]);
    f.ctl
        .borrow_mut()
        .quick_account_picked(crate::accounts::DEFAULT_ID);
    crate::accounts::set_active_dir("claude", None);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    limited(&f, "C:\\a");
    assert!(!waits(&f) && !api_runs(&f), "another account");

    let mut wsl = resume_pwsh();
    wsl.id = "wsl-Ubuntu".into();
    let f = fx_with(Opts {
        shells: Some(vec![wsl]),
        ..Opts::default()
    });
    wall(&f);
    switch(&f, true);
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    limited(&f, "C:\\a");
    assert!(!waits(&f) && !api_runs(&f), "WSL");
}

#[test]
fn the_tooltip_and_the_menu_row_follow_the_wait_and_cancel_it() {
    let row = |f: &Fx, a: &str| {
        let rows = tab_menu(f, a);
        rows.into_iter().find(|(l, _, _)| l == CANCEL_CONTINUE)
    };
    let (f, a, at) = stopped();
    assert!(
        tip(&f).ends_with("\nWaits for the reset time"),
        "{}",
        tip(&f)
    );
    assert_eq!(
        row(&f, &a),
        Some((CANCEL_CONTINUE.into(), String::new(), false))
    );
    usage(&f, T0 + 10, 100.0, RESET);
    let time = crate::quick_items::reset_text(
        RESET + AFTER_RESET_S,
        at.get(),
        &crate::quick_items::local_fields,
    );
    assert!(
        tip(&f).ends_with(&format!("\nContinues at {time}")),
        "{}",
        tip(&f)
    );
    assert_eq!(row(&f, &a), Some((CANCEL_CONTINUE.into(), time, false)));
    go_to(&f, &at, RESET + AFTER_RESET_S);
    assert!(tip(&f).ends_with("\nContinues soon"), "{}", tip(&f));
    pick(&f, &a, CANCEL_CONTINUE);
    assert!(!waits(&f) && !api_runs(&f));
    assert!(!tip(&f).contains("Continue"), "{}", tip(&f));
    assert_eq!(row(&f, &a), None);
    assert!(!crate::timer_registry::running(TIMER));
    go_to(&f, &at, RESET + 300);
    assert!(!waits(&f), "for good");
    // The switch going off ends a wait too.
    let (f, a, _) = stopped();
    switch(&f, false);
    assert!(!waits(&f) && !api_runs(&f));
    assert!(!tip(&f).contains("reset"), "{}", tip(&f));
    assert_eq!(row(&f, &a), None);
}

#[test]
fn a_tab_that_had_three_in_a_row_is_paused_and_says_so() {
    let f = fx();
    wall(&f);
    switch(&f, true);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    {
        let mut c = f.ctl.borrow_mut();
        let typed = c.hub.typed_count(&a);
        for i in 0..3 {
            c.auto_msg.tally.sent(&a, typed + 2 * i);
        }
    }
    limited(&f, "C:\\a");
    later(&f, 100);
    assert!(!waits(&f) && !api_runs(&f));
    assert!(
        tip(&f).ends_with("\nAutomatic messages paused after 3 in a row"),
        "{}",
        tip(&f)
    );
}

/// Rule 153: a wait can last for hours. It has its own timer, never the 50 ms one.
#[test]
fn a_wait_does_not_hold_the_window_timer() {
    let (f, _, _) = stopped();
    usage(&f, T0 + 10, 100.0, RESET);
    assert!(waits(&f));
    assert_eq!(f.ctl.borrow().claude_next_due(), None);
    assert!(crate::timer_registry::running(TIMER));
}
