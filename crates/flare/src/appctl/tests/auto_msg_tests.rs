//! "Continue after a usage limit" in the real window controller: fake shells, Claude's own hook signals, usage answers
//! handed in as the worker posts them, and a wall clock of the test's own. No network, no real process, no real login.
//! Below them "Tell the agent about its pull request", with GitHub's answers handed in as the git worker posts them.

use std::sync::atomic::{AtomicI64, Ordering};

use super::claude_sessions_tests::*;
use super::live_switch_tests::with_accounts_live;
use super::*;
use crate::appctl::auto_msg_glue::TIMER;
use crate::auto_msg::{AFTER_RESET_S, AFTER_SWITCH_S, RESET_UNKNOWN_S, REST_S, RETRY_S};
use crate::claude_sessions::{
    CANCEL_CONTINUE, ENTER_AFTER_MS, LINE_LOOK_MS, Outcome, PR_MESSAGES, QUIET_MS,
};
use crate::git_marks::PrKey;
use crate::git_watch::{FolderGit, Snapshot};
use crate::pr_news::{Answer, Heard, OWN_AFTER_S, PrFacts};
use crate::usage_feed::{Limit, Report};
use flare_settings::agent_prefs::{set_auto_switch_on, set_limit_continue_on, set_pr_tell_on};

pub(super) const T0: i64 = 1_796_000_000;
pub(super) const RESET: i64 = T0 + 3_600;
pub(super) const WORDS: &str = "Continue where you left off.";

/// The window's wall clock is the test's from here on.
pub(super) fn wall(f: &Fx) -> Rc<Cell<i64>> {
    let at = Rc::new(Cell::new(T0));
    let c = Rc::clone(&at);
    f.ctl
        .borrow_mut()
        .auto_msg
        .set_clock(Rc::new(move || c.get()));
    at
}

pub(super) fn switch(f: &Fx, on: bool) {
    set_limit_continue_on(&f.prefs, on);
    f.pump();
}

pub(super) fn go_to(f: &Fx, wall: &Rc<Cell<i64>>, at: i64) {
    wall.set(at);
    later(f, 100);
}

/// Claude's turn in `cwd` stops on the usage limit.
pub(super) fn limited(f: &Fx, cwd: &str) {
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
pub(super) fn usage(f: &Fx, at: i64, used: f32, resets_at: i64) {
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
                    models: None,
                },
                room: used < 100.0,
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
    assert_eq!(lines(&f), std::slice::from_ref(&a));
    assert_eq!(written(&f, "C:\\a"), "", "not before the look");
    poll_says(&f, &a, true);
    f.pump_until("the words", |f| written(f, "C:\\a") == WORDS);
    boxed(&f, "C:\\a", WORDS);
    // Issue #440: the words are Flare's own, so an End picked now waits for them and its row is not greyed.
    assert!(!manage_rows(&f, &a)[2].2, "End");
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
    assert_eq!(lines(&f), std::slice::from_ref(&a));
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
    assert_eq!(lines(&f), std::slice::from_ref(&a));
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

const SWITCHED: &str = "Limit reached on name@example.com. Switched to work@company.com.";

/// One Claude tab that stopped on the limit at [`T0`], with "Switch account at the limit" on and other accounts with
/// room; `reset`: "Continue after a usage limit" too. The second clock is the accounts' own.
fn stopped_with_accounts(reset: bool) -> (Fx, String, Rc<Cell<i64>>, Arc<AtomicI64>) {
    let f = fx();
    f.start_restore_and_wait();
    let at = wall(&f);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    with_accounts_live(&f, false, Some(Arc::clone(&clock)));
    set_auto_switch_on(&f.prefs, true);
    switch(&f, reset);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    limited(&f, "C:\\a");
    (f, a, at, clock)
}

fn toast(f: &Fx) -> String {
    f.h.comp.get_account_toast().to_string()
}

fn refused(f: &Fx) -> bool {
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    hub.borrow().limit_rejected()
}

/// The usage call says that the account is spent, and Flare switches. Nothing else happens in the window: every tab has
/// stopped, so only the answers themselves may move it on.
fn switches(f: &Fx) {
    usage(f, T0 + 5, 100.0, RESET);
    f.pump_until("the switch by itself", |f| active(f) == "3fa9c2d1");
    read_out(f);
}

/// After a switch the account that was left is read once: a line waits for that answer, which comes from a thread.
fn read_out(f: &Fx) {
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    f.pump_until("the readings", |_| !hub.borrow().switch_pending());
}

/// Rules 1666, 1733 and 1860: after the switch by itself the stopped tab goes on, once, with and without "Continue after
/// a usage limit".
#[test]
fn after_the_account_switch_the_stopped_tab_goes_on_once() {
    for reset in [false, true] {
        let (f, a, at, _) = stopped_with_accounts(reset);
        f.pump();
        assert_eq!(active(&f), crate::accounts::DEFAULT_ID, "not judged yet");
        switches(&f);
        assert_eq!(toast(&f), format!("{SWITCHED} 1 tab goes on by itself."));
        go_to(&f, &at, T0 + AFTER_SWITCH_S - 1);
        assert!(lines(&f).is_empty(), "Undo still shows");
        go_to(&f, &at, T0 + AFTER_SWITCH_S);
        assert_eq!(lines(&f), std::slice::from_ref(&a));
        poll_says(&f, &a, true);
        f.pump_until("the words", |f| written(f, "C:\\a") == WORDS);
        boxed(&f, "C:\\a", WORDS);
        later(&f, ENTER_AFTER_MS);
        poll_says(&f, &a, true);
        f.pump_until("the Enter", |f| written(f, "C:\\a") == format!("{WORDS}\r"));
        assert_eq!(lines_done(&f), [Outcome::Sent]);
        // The old account's reset passes: the stop had its line.
        boxed(&f, "C:\\a", "");
        usage(&f, RESET + 5, 2.0, RESET + 18_000);
        go_to(&f, &at, RESET + 600);
        later(&f, 60_000);
        assert_eq!(written(&f, "C:\\a"), format!("{WORDS}\r"));
    }
}

/// With every tab stopped the window's own timer wakes it: no reading comes, and the refused call then counts.
#[test]
fn an_idle_window_switches_by_its_timer_when_no_reading_comes() {
    let (f, _, _, clock) = stopped_with_accounts(false);
    assert!(refused(&f));
    assert!(crate::timer_registry::running(TIMER));
    clock.fetch_add(crate::auto_switch::JUDGE_S, Ordering::SeqCst);
    f.ctl.borrow_mut().auto_timer_fired();
    f.pump_until("the switch by itself", |f| active(f) == "3fa9c2d1");
}

/// Rule 1733: a refused call with room in both limits is a short limit of the server: no switch, no line.
#[test]
fn a_short_limit_of_the_server_switches_nothing() {
    let (f, _, at, clock) = stopped_with_accounts(false);
    usage(&f, T0 + 5, 40.0, RESET);
    assert!(!refused(&f));
    clock.fetch_add(crate::auto_switch::JUDGE_S, Ordering::SeqCst);
    f.ctl.borrow_mut().auto_timer_fired();
    f.pump();
    go_to(&f, &at, T0 + 600);
    assert_eq!(active(&f), crate::accounts::DEFAULT_ID);
    assert!(lines(&f).is_empty() && toast(&f).is_empty());
    assert_eq!(written(&f, "C:\\a"), "");
}

/// Rule 1733: a usage call that was already under way when the turn stopped says nothing of the stop.
#[test]
fn a_reading_asked_for_before_the_stop_does_not_judge_it() {
    let asked = |f: &Fx, ago: i64| {
        let mut p = crate::usage_api::Pacer::default();
        p.claim(0, None);
        assert!(f.ctl.borrow().quick.api.take_held(p.held(ago)));
    };
    let (f, _, _, _) = stopped_with_accounts(false);
    asked(&f, 5);
    usage(&f, T0 + 1, 40.0, RESET);
    assert!(refused(&f), "the call began before the stop");
    let next = f.ctl.borrow().quick.api.next_in();
    assert!(
        next.is_some_and(|s| s < crate::auto_switch::JUDGE_S),
        "{next:?}"
    );
    asked(&f, 0);
    usage(&f, T0 + 60, 40.0, RESET);
    assert!(!refused(&f));
}

/// Two Flares on one computer: the other one made the new account live first. The tabs stopped here go on too.
#[test]
fn a_switch_that_another_flare_made_first_continues_the_tabs_here() {
    let f = fx();
    f.start_restore_and_wait();
    let at = wall(&f);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let io = with_accounts_live(&f, false, Some(clock));
    set_auto_switch_on(&f.prefs, true);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    limited(&f, "C:\\a");
    *io.live.lock().unwrap() = "3fa9c2d1".to_string();
    switches(&f);
    assert_eq!(toast(&f), format!("{SWITCHED} 1 tab goes on by itself."));
    go_to(&f, &at, T0 + AFTER_SWITCH_S);
    assert_eq!(lines(&f), [a]);
}

const BY_HAND: &str = "Switched to work@company.com. Tabs follow on their next message.";

/// The person picks another account.
fn picked(f: &Fx) {
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("the switch", |f| active(f) == "3fa9c2d1");
    read_out(f);
}

/// Rule 1862 as the owner changed it on 2027-01-01: after a switch by hand the tab that stopped at the limit goes on as
/// after the automatic one, with either setting on. The toast says so.
#[test]
fn a_switch_by_hand_continues_the_stopped_tab_once() {
    for auto in [true, false] {
        let (f, a, at, _) = stopped_with_accounts(!auto);
        set_auto_switch_on(&f.prefs, auto);
        f.pump();
        picked(&f);
        assert_eq!(toast(&f), format!("{BY_HAND} 1 tab goes on by itself."));
        go_to(&f, &at, T0 + AFTER_SWITCH_S - 1);
        assert!(lines(&f).is_empty(), "Undo still shows");
        go_to(&f, &at, T0 + AFTER_SWITCH_S);
        assert_eq!(lines(&f), std::slice::from_ref(&a));
        poll_says(&f, &a, true);
        f.pump_until("the words", |f| written(f, "C:\\a") == WORDS);
        boxed(&f, "C:\\a", WORDS);
        later(&f, ENTER_AFTER_MS);
        poll_says(&f, &a, true);
        f.pump_until("the Enter", |f| written(f, "C:\\a") == format!("{WORDS}\r"));
        boxed(&f, "C:\\a", "");
        go_to(&f, &at, T0 + 900);
        assert_eq!(written(&f, "C:\\a"), format!("{WORDS}\r"), "once");
    }
}

/// Rule 1862: a finished Claude, one that asks, and one that stopped with both settings off get nothing after a switch
/// by hand.
#[test]
fn a_switch_by_hand_continues_only_what_stopped_at_the_limit() {
    for what in ["finished", "asks", "off"] {
        let f = fx();
        f.start_restore_and_wait();
        let at = wall(&f);
        with_accounts_live(&f, false, Some(Arc::new(AtomicI64::new(1_000_000))));
        set_auto_switch_on(&f.prefs, what != "off");
        switch(&f, what != "off");
        f.open_tabs(&["C:\\a"]);
        let a = idle_claude(&f, "C:\\a");
        poll_says(&f, &a, true);
        match what {
            "finished" => rests(&f, "C:\\a"),
            "asks" => {
                f.say("C:\\a", OSC_QUESTION);
                f.pump_until("the question", |f| f.ctl.borrow().hub.question_up(&a));
            }
            _ => limited(&f, "C:\\a"),
        }
        picked(&f);
        assert_eq!(toast(&f), BY_HAND, "{what}");
        go_to(&f, &at, T0 + 600);
        assert!(!waits(&f) && lines(&f).is_empty(), "{what}");
        assert_eq!(written(&f, "C:\\a"), "", "{what}");
    }
}

/// The person can pick an account that is at its limit: the tab does not go on there, and the toast does not say so.
#[test]
fn a_switch_by_hand_to_an_account_at_its_limit_continues_nothing() {
    let (f, _, at, _) = stopped_with_accounts(false);
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    hub.borrow_mut().set_spent("3fa9c2d1", 1_003_600);
    picked(&f);
    assert_eq!(toast(&f), BY_HAND);
    go_to(&f, &at, T0 + 60);
    assert!(lines(&f).is_empty());
    assert_eq!(written(&f, "C:\\a"), "");
}

/// Rule 1862: the tab stopped on the account left, and then on the one picked. Neither has room, whatever its last
/// reading says and with either setting on, so no line goes back and forth.
#[test]
fn a_tab_that_stopped_on_both_accounts_goes_on_on_neither() {
    for auto in [true, false] {
        let (f, a, at, _) = stopped_with_accounts(!auto);
        set_auto_switch_on(&f.prefs, auto);
        f.pump();
        picked(&f);
        assert_eq!(toast(&f), format!("{BY_HAND} 1 tab goes on by itself."));
        // The person goes on there, and the turn stops too.
        f.say("C:\\a", OSC_WORKING);
        f.pump_until("a turn", |f| f.ctl.borrow().hub.failed_kind(&a).is_none());
        later(&f, 100);
        limited(&f, "C:\\a");
        later(&f, 100);
        f.ctl
            .borrow_mut()
            .quick_account_picked(crate::accounts::DEFAULT_ID);
        f.pump_until("back", |f| active(f) == crate::accounts::DEFAULT_ID);
        read_out(&f);
        assert!(toast(&f).starts_with("Switched to"), "{}", toast(&f));
        assert!(!toast(&f).contains("by itself"), "{auto}: {}", toast(&f));
        go_to(&f, &at, T0 + 60);
        assert!(lines(&f).is_empty(), "{auto}");
        assert_eq!(written(&f, "C:\\a"), "");
    }
}

/// An Undo continues no tab: not one of the automatic switch, and not one of a switch by hand. The tab waits again, so the
/// next switch continues it.
#[test]
fn an_undo_continues_nothing() {
    for by_hand in [false, true] {
        let (f, a, at, _) = stopped_with_accounts(false);
        if by_hand {
            picked(&f);
        } else {
            switches(&f);
        }
        f.ctl.borrow_mut().account_toast_clicked();
        f.pump_until("back", |f| active(f) == crate::accounts::DEFAULT_ID);
        read_out(&f);
        assert!(!toast(&f).contains("by itself"), "{}", toast(&f));
        go_to(&f, &at, T0 + 600);
        assert!(lines(&f).is_empty());
        assert_eq!(written(&f, "C:\\a"), "");
        picked(&f);
        assert_eq!(toast(&f), format!("{BY_HAND} 1 tab goes on by itself."));
        go_to(&f, &at, T0 + 600 + AFTER_SWITCH_S);
        assert_eq!(lines(&f), [a]);
    }
}

/// The person's own words and a question on the screen stay as they are after the switch.
#[test]
fn after_the_account_switch_a_draft_or_a_question_gets_nothing() {
    let (f, _, at, _) = stopped_with_accounts(false);
    switches(&f);
    boxed(&f, "C:\\a", "half a thought");
    go_to(&f, &at, T0 + 60);
    assert!(lines(&f).is_empty());
    assert_eq!(written(&f, "C:\\a"), "");

    let (f, a, at, _) = stopped_with_accounts(false);
    switches(&f);
    f.say("C:\\a", OSC_QUESTION);
    f.pump_until("the question", |f| f.ctl.borrow().hub.question_up(&a));
    go_to(&f, &at, T0 + 60);
    assert!(lines(&f).is_empty());
    assert_eq!(written(&f, "C:\\a"), "");
}

/// A session another computer opened here, with Claude in it that stops on the limit.
fn hidden_stopped() -> (Fx, String, Rc<Cell<i64>>) {
    let f = fx();
    f.start_restore_and_wait();
    let at = wall(&f);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    with_accounts_live(&f, false, Some(clock));
    set_auto_switch_on(&f.prefs, true);
    let id = {
        let mut c = f.ctl.borrow_mut();
        let id = c.model.open_hidden("C:\\hid", "Mac Mini", None, None, 0);
        c.deps.host.spawn_hidden(&id, "C:\\hid", None, None, None);
        id
    };
    f.wait_made("C:\\hid");
    f.say("C:\\hid", TITLE_IDLE);
    f.pump_until("the agent", |f| f.agent_here(&id));
    hidden_box(&f, &id, "");
    f.say(
        "C:\\hid",
        &format!("\x1b]777;flare-agent;state=done;session={SID}\x07"),
    );
    f.pump_until("the session", |f| {
        f.ctl.borrow().hub.last_claude_session(&id) == Some(SID)
    });
    poll_says(&f, &id, true);
    f.say(
        "C:\\hid",
        &format!(
            "\x1b]777;flare-agent;state=working;session={SID}\x07\
             \x1b]777;flare-agent;state=failed;kind=rate_limit;session={SID}\x07"
        ),
    );
    f.pump_until("the stop", |f| {
        f.ctl.borrow().hub.failed_kind(&id) == Some("rate_limit")
    });
    (f, id, at)
}

fn hidden_box(f: &Fx, id: &str, text: &str) {
    let rule = "\u{2500}".repeat(40);
    f.say(
        "C:\\hid",
        &format!("\r\n{rule}\r\n\u{276f} {text}\r\n{rule}\r\n  auto mode on"),
    );
    f.pump_until("the box", |f| {
        f.ctl.borrow().claude_facts_of(id).prompt_box.as_deref() == Some(text)
    });
}

fn hidden_written(f: &Fx) -> String {
    let mgr = f.ctl.borrow().deps.host.manager();
    let id = f.ctl.borrow().model.hidden()[0].tab.id.clone();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while mgr.queued_bytes(&id) > 0 {
        assert!(std::time::Instant::now() < end, "never written");
        std::thread::sleep(Duration::from_millis(1));
    }
    String::from_utf8_lossy(&f.made_with("C:\\hid")[0].written()).into_owned()
}

/// A session another computer opened here switches the account, and goes on after it.
#[test]
fn a_session_of_another_computer_switches_and_goes_on_too() {
    let (f, id, at) = hidden_stopped();
    switches(&f);
    assert_eq!(toast(&f), format!("{SWITCHED} 1 tab goes on by itself."));
    go_to(&f, &at, T0 + AFTER_SWITCH_S);
    assert_eq!(lines(&f), std::slice::from_ref(&id));
    poll_says(&f, &id, true);
    f.pump_until("the words", |f| hidden_written(f) == WORDS);
    hidden_box(&f, &id, WORDS);
    later(&f, ENTER_AFTER_MS);
    poll_says(&f, &id, true);
    f.pump_until("the Enter", |f| hidden_written(f) == format!("{WORDS}\r"));
    assert_eq!(lines_done(&f), [Outcome::Sent]);
}

/// A tab that shows a session of another computer is that computer's: its stop switches nothing here, and no line goes in.
#[test]
fn a_tab_that_shows_another_computers_session_is_left_alone() {
    let f = fx();
    f.start_restore_and_wait();
    let at = wall(&f);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    with_accounts_live(&f, false, Some(clock));
    set_auto_switch_on(&f.prefs, true);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    f.ctl.borrow_mut().model.state.tabs[0].remote =
        Some(flare_tabs::tabs::MachineTag::of_id("mac"));
    limited(&f, "C:\\a");
    f.ctl.borrow_mut().claude_step();
    assert!(!refused(&f), "its refused turn is no limit here");
    assert!(!f.ctl.borrow().session_runs_here(&a));
    usage(&f, T0 + 5, 100.0, RESET);
    f.pump_until("the account's own limit", |f| active(f) == "3fa9c2d1");
    read_out(&f);
    assert_eq!(toast(&f), SWITCHED);
    go_to(&f, &at, T0 + 600);
    assert!(lines(&f).is_empty());
    assert_eq!(written(&f, "C:\\a"), "");
}

/// A tab on Fable whose new account has no Fable left stays stopped; it is not counted in the toast.
#[test]
fn a_fable_tab_stays_stopped_when_the_new_account_has_no_fable_left() {
    let f = fx();
    f.start_restore_and_wait();
    let at = wall(&f);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let io = with_accounts_live(&f, false, Some(clock));
    let r = crate::auto_switch::Reading {
        five_hour: Some(10),
        weekly: Some(10),
        fable: Some(100),
    };
    *io.usages.lock().unwrap() = vec![("3fa9c2d1".to_string(), r)];
    set_auto_switch_on(&f.prefs, true);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    usage_report(&f, &a, serde_json::json!({ "model": "Fable 5" }));
    limited(&f, "C:\\a");
    assert!(f.ctl.borrow().tab_on_fable(&a));
    switches(&f);
    assert_eq!(toast(&f), SWITCHED);
    go_to(&f, &at, T0 + 60);
    assert!(lines(&f).is_empty() && !waits(&f));
}

/// What the other computer types goes first: before the line starts, and between its words and the Enter.
#[test]
fn a_key_from_the_other_computer_stops_the_line() {
    use flare_term::handle::RemoteIntent;
    let key = |f: &Fx, id: &str| {
        let h = f.ctl.borrow().handle_of(id).expect("a handle");
        h.remote_input(&[RemoteIntent::Text("x".into())]);
        f.ctl.borrow_mut().host_wake();
        f.pump();
    };
    let (f, id, at) = hidden_stopped();
    switches(&f);
    key(&f, &id);
    go_to(&f, &at, T0 + 60);
    later(&f, 60_000);
    assert!(lines(&f).is_empty() && !waits(&f));
    assert_eq!(hidden_written(&f), "x");

    let (f, id, at) = hidden_stopped();
    switches(&f);
    go_to(&f, &at, T0 + AFTER_SWITCH_S);
    poll_says(&f, &id, true);
    f.pump_until("the words", |f| hidden_written(f) == WORDS);
    key(&f, &id);
    hidden_box(&f, &id, &format!("{WORDS}x"));
    later(&f, ENTER_AFTER_MS);
    poll_says(&f, &id, true);
    later(&f, 60_000);
    assert!(!hidden_written(&f).contains('\r'), "never sent");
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
            ..Reading::default()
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
    usage(&f, T0 + 10, 100.0, RESET);
    f.pump_until("no account has room", |f| {
        f.h.comp.get_account_toast().as_str() == "All accounts are at their limit."
    });
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    assert!(hub.borrow().limit_rejected());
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

/// The timer repeats: a round of its own after which nothing waits stops it.
#[test]
fn the_timer_stops_in_the_round_that_ends_the_wait() {
    // The reset time never came.
    let (f, _, at) = stopped();
    assert!(crate::timer_registry::running(TIMER));
    at.set(T0 + RESET_UNKNOWN_S);
    f.ctl.borrow_mut().auto_timer_fired();
    assert!(!waits(&f));
    assert!(!crate::timer_registry::running(TIMER));
    // The round starts the line: the runner has it from here on.
    let (f, a, at) = ready();
    assert!(crate::timer_registry::running(TIMER));
    at.set(RESET + AFTER_RESET_S);
    f.ctl.borrow_mut().auto_timer_fired();
    assert_eq!(lines(&f), [a]);
    assert!(!crate::timer_registry::running(TIMER));
}

const FAILED: &str = "Pull request 12: checks failed. Please look into it.";

/// Pull request 12 with nothing wrong, at the commit `head` (one hex digit, repeated).
fn pr(head: char) -> PrFacts {
    PrFacts {
        number: std::num::NonZeroU32::new(12).unwrap(),
        head: head.to_string().repeat(40),
        draft: false,
        checks_failed: false,
        conflict: Some(false),
        heard: Vec::new(),
    }
}

fn failed(head: char) -> PrFacts {
    PrFacts {
        checks_failed: true,
        ..pr(head)
    }
}

/// GitHub's answer for the one branch that all of `folders` are on, as the git worker posts it.
fn github(f: &Fx, folders: &[&str], pr: &PrFacts) {
    let news = (
        PrKey {
            owner: "owner".into(),
            repo: "repo".into(),
            branch: "feat/x".into(),
        },
        Answer {
            pr: Some(pr.clone()),
        },
    );
    let snap: Snapshot = folders
        .iter()
        .map(|d| {
            let git = FolderGit {
                news: Some(news.clone()),
                ..Default::default()
            };
            ((*d).to_string(), git)
        })
        .collect();
    f.ctl.borrow_mut().on_msg(UiMsg::Git(snap));
    f.pump();
}

/// The switch of the pull request messages. On: waits for the one snapshot the git worker posts by itself (empty: no
/// program runs in the tests), so it never takes the place of one a test posts.
fn tell(f: &Fx, on: bool) {
    set_pr_tell_on(&f.prefs, on);
    f.pump();
    if on {
        f.pump_until("the worker's own word", |f| f.ctl.borrow().git_got() > 0);
    }
}

/// The switch on and a tab in each of `cwds`.
fn telling(cwds: &[&str]) -> (Fx, Rc<Cell<i64>>) {
    let f = fx();
    let at = wall(&f);
    f.ctl.borrow_mut().on_grid_dims(120, 40);
    tell(&f, true);
    f.open_tabs(cwds);
    (f, at)
}

/// One idle Claude on a branch whose pull request 12 has nothing wrong. Its agent has rested by [`T0`] + 100.
fn on_a_branch() -> (Fx, String, Rc<Cell<i64>>) {
    let (f, at) = telling(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    github(&f, &["C:\\a"], &pr('1'));
    go_to(&f, &at, T0 + 100);
    assert!(lines(&f).is_empty(), "nothing is new");
    (f, a, at)
}

/// The line under way in `a` goes in: `words`, then the Enter. The tab is at rest and quiet after it.
fn goes_in(f: &Fx, a: &str, words: &str) {
    assert_eq!(lines(f), [a.to_string()]);
    let before = written(f, "C:\\a");
    let now = |f: &Fx| written(f, "C:\\a")[before.len()..].to_string();
    poll_says(f, a, true);
    f.pump_until("the words", |f| now(f) == words);
    boxed(f, "C:\\a", words);
    later(f, ENTER_AFTER_MS);
    poll_says(f, a, true);
    f.pump_until("the Enter", |f| now(f) == format!("{words}\r"));
    assert_eq!(lines_done(f), [Outcome::Sent]);
    boxed(f, "C:\\a", "");
    rests(f, "C:\\a");
    later(f, QUIET_MS);
}

/// The box and what GitHub said would allow it, but no line starts, now or in the next minutes.
fn nothing_goes_in(f: &Fx, wall: &Rc<Cell<i64>>, cwd: &str) {
    let before = written(f, cwd);
    for _ in 0..3 {
        go_to(f, wall, wall.get() + RETRY_S + REST_S);
        assert!(lines(f).is_empty(), "{:?}", lines(f));
    }
    assert_eq!(written(f, cwd), before);
}

#[test]
fn off_asks_github_nothing_new_and_tells_nothing() {
    let f = fx();
    let at = wall(&f);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    assert_eq!(f.ctl.borrow().git_asked(), None, "no worker at all");
    flare_settings::sidebar::set_git_on(&f.prefs, true);
    f.pump();
    f.pump_until("the worker's own word", |f| f.ctl.borrow().git_got() > 0);
    assert_eq!(f.ctl.borrow().git_asked(), Some(true));
    assert_eq!(f.ctl.borrow().git_news_asked(), Some(false));
    github(&f, &["C:\\a"], &pr('1'));
    github(&f, &["C:\\a"], &failed('1'));
    nothing_goes_in(&f, &at, "C:\\a");
    assert!(!tip(&f).contains("pull request"), "{}", tip(&f));
    assert!(!crate::timer_registry::running(TIMER));
}

#[test]
fn failed_checks_reach_the_one_idle_claude_once() {
    let (f, a, at) = on_a_branch();
    assert!(!crate::timer_registry::running(TIMER), "nothing waits");
    github(&f, &["C:\\a"], &failed('1'));
    assert!(
        tip(&f).ends_with("\nTells the agent about pull request 12"),
        "{}",
        tip(&f)
    );
    assert_eq!(written(&f, "C:\\a"), "", "not before the look");
    goes_in(&f, &a, FAILED);
    assert!(!tip(&f).contains("pull request"), "{}", tip(&f));
    nothing_goes_in(&f, &at, "C:\\a");
    assert!(!crate::timer_registry::running(TIMER));
    // Off and on again starts from the next answer.
    tell(&f, false);
    assert_eq!(f.ctl.borrow().git_asked(), None);
    tell(&f, true);
    github(&f, &["C:\\a"], &failed('2'));
    nothing_goes_in(&f, &at, "C:\\a");
}

#[test]
fn several_events_are_one_message() {
    let (f, a, at) = on_a_branch();
    let both = PrFacts {
        conflict: Some(true),
        ..failed('1')
    };
    github(&f, &["C:\\a"], &both);
    goes_in(
        &f,
        &a,
        "Pull request 12: checks failed, merge conflict. Please look into it.",
    );
    nothing_goes_in(&f, &at, "C:\\a");
}

#[test]
fn a_working_claude_is_told_when_it_has_rested() {
    let (f, a, at) = on_a_branch();
    working(&f, "C:\\a");
    github(&f, &["C:\\a"], &failed('1'));
    go_to(&f, &at, T0 + 200);
    assert!(lines(&f).is_empty(), "it works");
    assert!(tip(&f).contains("pull request 12"), "it will be told");
    assert!(crate::timer_registry::running(TIMER));
    assert_eq!(f.ctl.borrow().claude_next_due(), None, "rule 153");
    rests(&f, "C:\\a");
    go_to(&f, &at, T0 + 200 + REST_S - 1);
    assert!(lines(&f).is_empty(), "its last commit may not be read yet");
    go_to(&f, &at, T0 + 200 + REST_S);
    goes_in(&f, &a, FAILED);
}

#[test]
fn a_draft_or_a_question_gets_nothing_until_it_is_gone() {
    let (f, a, at) = on_a_branch();
    boxed(&f, "C:\\a", "half a thought");
    github(&f, &["C:\\a"], &failed('1'));
    nothing_goes_in(&f, &at, "C:\\a");
    boxed(&f, "C:\\a", "");
    f.say("C:\\a", OSC_QUESTION);
    f.pump_until("the question", |f| f.ctl.borrow().hub.question_up(&a));
    nothing_goes_in(&f, &at, "C:\\a");
    rests(&f, "C:\\a");
    f.pump_until("the answer", |f| !f.ctl.borrow().hub.question_up(&a));
    go_to(&f, &at, at.get() + RETRY_S + REST_S);
    goes_in(&f, &a, FAILED);
}

#[test]
fn a_check_that_passed_meanwhile_is_not_told() {
    let (f, a, at) = on_a_branch();
    github(&f, &["C:\\a"], &failed('1'));
    assert_eq!(lines(&f), [a]);
    // It passes while the line waits for its look at the processes: the line is taken back.
    github(&f, &["C:\\a"], &pr('1'));
    assert!(lines(&f).is_empty());
    assert_eq!(lines_done(&f), [Outcome::NotTyped]);
    nothing_goes_in(&f, &at, "C:\\a");
    assert_eq!(written(&f, "C:\\a"), "");
}

/// The words went in, but the box does not show them: no Enter, and the event is not told again.
#[test]
fn an_event_whose_words_stay_in_the_box_counts_as_told() {
    let (f, a, at) = on_a_branch();
    github(&f, &["C:\\a"], &failed('1'));
    assert_eq!(lines(&f), std::slice::from_ref(&a));
    poll_says(&f, &a, true);
    f.pump_until("the words", |f| written(f, "C:\\a") == FAILED);
    later(&f, LINE_LOOK_MS);
    assert_eq!(lines_done(&f), [Outcome::GaveUp]);
    later(&f, QUIET_MS);
    nothing_goes_in(&f, &at, "C:\\a");
    assert_eq!(written(&f, "C:\\a"), FAILED);
}

/// The process poll finds Codex in the tab of `cwd`.
fn codex_in(f: &Fx, cwd: &str) -> String {
    let id = id_of(f, cwd);
    let kind = Some(DetectedAgent::Codex);
    f.ctl.borrow().hub.queue_poll_answer(&id, true, kind);
    f.ctl.borrow_mut().host_wake();
    f.pump_until("Codex", |f| f.ctl.borrow().hub.agent_kind(&id) == kind);
    id
}

/// Codex counts as well, though it is never told itself.
#[test]
fn two_agents_on_one_branch_get_nothing() {
    for codex in [false, true] {
        let (f, at) = telling(&["C:\\a", "C:\\b"]);
        let a = idle_claude(&f, "C:\\a");
        poll_says(&f, &a, true);
        let b = if codex {
            codex_in(&f, "C:\\b")
        } else {
            let b = idle_claude(&f, "C:\\b");
            poll_says(&f, &b, true);
            b
        };
        let both = ["C:\\a", "C:\\b"];
        github(&f, &both, &pr('1'));
        github(&f, &both, &failed('1'));
        nothing_goes_in(&f, &at, "C:\\a");
        assert_eq!(written(&f, "C:\\b"), "");
        assert!(!tip(&f).contains("pull request"), "{}", tip(&f));
        // The other one left: now it is clear who it is for.
        f.agent_exits(&b);
        f.pump_until("one agent", |f| !f.ctl.borrow().hub.agent_here(&b));
        go_to(&f, &at, at.get() + RETRY_S);
        goes_in(&f, &a, FAILED);
        assert_eq!(written(&f, "C:\\b"), "");
    }
}

#[test]
fn a_codex_a_shell_and_a_remote_tab_get_nothing() {
    let (f, at) = telling(&["C:\\a"]);
    plain_shell(&f, "C:\\a");
    github(&f, &["C:\\a"], &pr('1'));
    github(&f, &["C:\\a"], &failed('1'));
    nothing_goes_in(&f, &at, "C:\\a");

    let (f, at) = telling(&["C:\\a"]);
    codex_in(&f, "C:\\a");
    github(&f, &["C:\\a"], &pr('1'));
    github(&f, &["C:\\a"], &failed('1'));
    nothing_goes_in(&f, &at, "C:\\a");

    // A remote tab whose folder has the same name as one here: Claude is on the other machine.
    let (f, at) = telling(&["C:\\a"]);
    let machine = crate::machines::Machine {
        id: "mac".into(),
        name: "Mac Mini".into(),
        kind: Some(flare_tabs::tabs::Os::Mac),
        ssh: "mini".into(),
        flare: "flare".into(),
        ..Default::default()
    };
    f.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![machine]));
    let far = f.ctl.borrow_mut().open_remote("mac", "/proj", None, true);
    f.ctl
        .borrow_mut()
        .hub_mut()
        .seed_remote_agent(&far, DetectedAgent::Claude);
    github(&f, &["/proj"], &pr('1'));
    github(&f, &["/proj"], &failed('1'));
    for _ in 0..3 {
        go_to(&f, &at, at.get() + RETRY_S);
        assert!(lines(&f).is_empty());
        assert!(!crate::timer_registry::running(TIMER));
    }
}

#[test]
fn a_muted_tab_gets_nothing_and_can_be_ticked_again() {
    use crate::remote_control::Check;
    let check = |f: &Fx, a: &str| {
        f.ctl.borrow_mut().open_tab_menu(a, 10.0, 10.0);
        let rows = f.h.comp.get_menu_rows();
        let check = (0..rows.row_count())
            .filter_map(|i| rows.row_data(i))
            .find(|r| r.label.as_str() == PR_MESSAGES)
            .map(|r| r.check);
        f.ctl.borrow_mut().close_menu();
        check
    };
    let (f, a, at) = on_a_branch();
    assert_eq!(check(&f, &a), Some(Check::Ticked.code()));
    github(&f, &["C:\\a"], &failed('1'));
    assert_eq!(lines(&f), std::slice::from_ref(&a));
    pick(&f, &a, PR_MESSAGES);
    assert!(lines(&f).is_empty(), "the line under way is taken back");
    assert_eq!(check(&f, &a), Some(Check::Empty.code()));
    assert!(!tip(&f).contains("pull request"), "{}", tip(&f));
    nothing_goes_in(&f, &at, "C:\\a");
    assert_eq!(lines_done(&f), [Outcome::NotTyped]);
    pick(&f, &a, PR_MESSAGES);
    assert_eq!(check(&f, &a), Some(Check::Ticked.code()));
    goes_in(&f, &a, FAILED);
    // The row is there only while the switch is on.
    tell(&f, false);
    assert_eq!(check(&f, &a), None);
}

/// What the agent writes with `gh` comes from the same login as the person's words: only one made well after its turn
/// is the person's.
#[test]
fn the_agents_own_comment_starts_no_loop() {
    let said = |at| PrFacts {
        heard: vec![Heard { at, own: true }],
        ..pr('1')
    };
    let (f, a, at) = on_a_branch();
    working(&f, "C:\\a");
    go_to(&f, &at, T0 + 200);
    github(&f, &["C:\\a"], &said(T0 + 190));
    rests(&f, "C:\\a");
    nothing_goes_in(&f, &at, "C:\\a");
    github(&f, &["C:\\a"], &said(T0 + 200 + OWN_AFTER_S));
    nothing_goes_in(&f, &at, "C:\\a");
    github(&f, &["C:\\a"], &said(T0 + 201 + OWN_AFTER_S));
    goes_in(
        &f,
        &a,
        "Pull request 12: new review or comment from a member or collaborator. Please look into it.",
    );
    nothing_goes_in(&f, &at, "C:\\a");
}

#[test]
fn three_messages_in_a_row_then_a_pause_shared_with_the_limit() {
    let (f, a, at) = on_a_branch();
    for head in ['2', '3', '4'] {
        github(&f, &["C:\\a"], &failed(head));
        go_to(&f, &at, at.get() + RETRY_S);
        goes_in(&f, &a, FAILED);
        go_to(&f, &at, at.get() + RETRY_S);
    }
    github(&f, &["C:\\a"], &failed('5'));
    nothing_goes_in(&f, &at, "C:\\a");
    assert!(
        tip(&f).ends_with("\nAutomatic messages paused after 3 in a row"),
        "{}",
        tip(&f)
    );
    {
        let c = f.ctl.borrow();
        let typed = c.hub.typed_count(&a);
        assert!(c.auto_msg.tally.full(&a, typed), "one count for both kinds");
    }
    // Somebody types there: it starts again.
    f.ctl
        .borrow_mut()
        .hub_mut()
        .on_host_events(&[HostEvent::Typed { id: a.clone() }]);
    later(&f, QUIET_MS);
    go_to(&f, &at, at.get() + RETRY_S);
    goes_in(&f, &a, FAILED);
}

/// The fixture has Git info off: the worker runs for this switch alone, and stops with it.
#[test]
fn the_switch_works_with_the_git_marks_off() {
    let (f, a, _) = on_a_branch();
    assert_eq!(f.ctl.borrow().git_asked(), Some(true));
    assert_eq!(f.ctl.borrow().git_news_asked(), Some(true));
    github(&f, &["C:\\a"], &failed('1'));
    goes_in(&f, &a, FAILED);
    tell(&f, false);
    assert_eq!(f.ctl.borrow().git_asked(), None);
}

#[test]
fn the_marks_do_not_show_for_this_switch_alone() {
    use crate::git_marks::{LocalGit, PrInfo, PrState};
    let f = fx();
    wall(&f);
    tell(&f, true);
    f.open_tabs(&["C:\\a"]);
    let before = tip(&f);
    let snap = || {
        let git = FolderGit {
            local: Some(LocalGit {
                branch: Some("feat/x".into()),
                upstream: Some("origin/feat/x".into()),
                ahead: 2,
                behind: 0,
                counted: true,
            }),
            pr: Some(PrInfo {
                number: 12,
                title: String::new(),
                state: PrState::Open,
                draft: false,
                ci_failed: true,
            }),
            ..Default::default()
        };
        Snapshot::from([("C:\\a".to_string(), git)])
    };
    f.ctl.borrow_mut().on_msg(UiMsg::Git(snap()));
    let r = f.row(0);
    assert_eq!((r.git_push.as_str(), r.git_pr.as_str()), ("", ""));
    assert_eq!(r.line_kind, 0, "the path stays");
    assert_eq!(tip(&f), before);
    // Git info on as well: the marks come, each still by its own tick.
    for id in ["git-pr", "git-fail", "git-merged"] {
        flare_settings::sidebar::set_git_tick(&f.prefs, id, false);
    }
    flare_settings::sidebar::set_git_on(&f.prefs, true);
    f.pump();
    let r = f.row(0);
    assert_eq!((r.git_push.as_str(), r.git_pr.as_str()), ("\u{2191}2", ""));
}

/// A chat takes the lines whole, three in a row at most, and the person's next message ends the pause. Its menu has the
/// tick that stops them.
#[test]
fn a_chat_has_the_same_cap_and_the_same_tick() {
    use crate::agent_send::{ChatPort, ChatSend};
    #[derive(Default)]
    struct Port(RefCell<Vec<String>>);
    impl ChatPort for Port {
        fn send(&self, _: &str, what: ChatSend<'_>) -> Result<(), &'static str> {
            let ChatSend::Message(t) = what else {
                return Err("only messages");
            };
            self.0.borrow_mut().push(t.to_string());
            Ok(())
        }
    }
    let (f, a, at) = on_a_branch();
    let chat = flare_tabs::restore::ChatTab {
        agent: AgentKind::Claude,
        session: Some(SID.to_string()),
    };
    assert!(f.ctl.borrow_mut().set_tab_chat(&a, Some(chat)));
    let port = Rc::new(Port::default());
    f.ctl.borrow_mut().chat_port = Some(port.clone());
    let before = written(&f, "C:\\a");
    let news = |head: char| {
        github(&f, &["C:\\a"], &failed(head));
        go_to(&f, &at, at.get() + RETRY_S + REST_S);
        go_to(&f, &at, at.get() + RETRY_S + REST_S);
    };
    for (n, head) in ['2', '3', '4'].into_iter().enumerate() {
        news(head);
        assert_eq!(port.0.borrow().len(), n + 1);
        f.ctl.borrow_mut().hub_mut().on_chat_message(&a, false);
    }
    assert!(port.0.borrow().iter().all(|w| w == FAILED));
    news('5');
    assert_eq!(port.0.borrow().len(), 3, "three in a row");
    f.ctl.borrow_mut().hub_mut().on_chat_message(&a, true);
    news('6');
    assert_eq!(port.0.borrow().len(), 4, "the person wrote");
    assert_eq!(written(&f, "C:\\a"), before);
    assert!(tab_menu(&f, &a).iter().any(|(l, _, _)| l == PR_MESSAGES));
    pick(&f, &a, PR_MESSAGES);
    news('7');
    assert_eq!(port.0.borrow().len(), 4, "not ticked");
}
