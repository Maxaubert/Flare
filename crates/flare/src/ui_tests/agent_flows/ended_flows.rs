//! The notifications of an agent that stopped, through the real window controller: finished, failed and stopped at its
//! usage limit, each by its own switch. A tab's shell is a fake that "prints" Claude's hooks, and the desktop's
//! notifications are a recorder. The rules alone are `flare_surfaces::ended`; the remote tabs' are in `remote_flows`.
//!
//! Held: one notification with the tab's name and a fixed sentence for an agent that stopped out of sight, after a short
//! wait; none by default, none in view, none while work runs in the background; quick turns say it once; a question's
//! switch and these are apart; a click brings the tab up.

use std::cell::RefCell;
use std::rc::Rc;

use flare_settings::agent_prefs::{
    set_notify_ask_on, set_notify_done_on, set_notify_failed_on, set_notify_limit_on,
};
use flare_surfaces::ended::{RUN_GAP_MS, SETTLE_MS};
use flare_surfaces::notify::Toast;

use super::*;

/// A failure that is not the usage limit (`F` is that one).
const E: &str = "\x1b]777;flare-agent;state=failed;kind=server_error\x07";

/// The notifications shown, with the switches for finished, failed and limit as given.
fn alerts(f: &Fx, [done, failed, limit]: [bool; 3]) -> Rc<RefCell<Vec<Toast>>> {
    set_notify_done_on(&f.prefs, done);
    set_notify_failed_on(&f.prefs, failed);
    set_notify_limit_on(&f.prefs, limit);
    let got: Rc<RefCell<Vec<Toast>>> = Rc::default();
    let sink = Rc::clone(&got);
    f.ctl
        .borrow_mut()
        .set_toast_sink(Rc::new(move |t: &Toast| sink.borrow_mut().push(t.clone())));
    got
}

fn at(f: &Fx, cwd: &str) -> usize {
    f.cwds().iter().position(|c| c == cwd).expect("the tab")
}

/// A Claude tab in `cwd`: the agent is known and idle.
fn claude(f: &Fx, cwd: &str) {
    f.say(cwd, &title(T_IDLE));
    f.pump_until("the agent", |f| f.agent_here(at(f, cwd)));
}

/// The agent in `cwd` works.
fn works(f: &Fx, cwd: &str) {
    f.say(cwd, W);
    f.pump_until("the work", |f| f.working(at(f, cwd)));
}

/// One turn in `cwd`, out of sight, that ends with the hook `end`. The clock stands still, so the wait starts now.
fn turn(f: &Fx, cwd: &str, end: &str) {
    works(f, cwd);
    f.say(cwd, end);
    f.pump_until("the mark", |f| {
        let i = at(f, cwd);
        !f.working(i) && (f.in_set("done", i) || f.in_set("failed", i))
    });
}

/// How many ends wait to be told.
fn waiting(f: &Fx) -> u64 {
    f.ctl.borrow().surf7_probe()["ends_waiting"]
        .as_u64()
        .expect("a count")
}

/// `ms` of the clock in slices, for "nothing more comes".
fn pass(f: &Fx, ms: u64) {
    for _ in 0..ms / 500 {
        f.step(500);
    }
}

#[test]
fn a_finished_agent_out_of_sight_notifies_once_with_the_tabs_name() {
    let f = Fx::new();
    let got = alerts(&f, [true, false, false]);
    let ids = f.tabs(&["C:\\work", "C:\\other"]);
    f.visit(1);
    claude(&f, "C:\\work");
    turn(&f, "C:\\work", D);
    assert_eq!(waiting(&f), 1);
    f.step(SETTLE_MS - 1);
    assert!(got.borrow().is_empty(), "a new turn may still come");
    f.step(1);
    assert_eq!(
        *got.borrow(),
        [Toast {
            tab: ids[0].clone(),
            title: "work".into(),
            body: "Claude finished.".into(),
        }]
    );
    assert_eq!(waiting(&f), 0);
    pass(&f, 2 * RUN_GAP_MS);
    assert_eq!(got.borrow().len(), 1, "the mark stands, told once");
}

#[test]
fn each_way_to_stop_is_told_by_its_own_switch() {
    let cases = [
        ([true, false, false], "done", "Claude finished."),
        (
            [false, true, false],
            "error",
            "Claude stopped with an error.",
        ),
        (
            [false, false, true],
            "limit",
            "Claude stopped at its usage limit.",
        ),
    ];
    for (on, name, body) in cases {
        let f = Fx::new();
        let got = alerts(&f, on);
        f.tabs(&["C:\\done", "C:\\error", "C:\\limit", "C:\\other"]);
        f.visit(3);
        for (cwd, end) in [("C:\\done", D), ("C:\\error", E), ("C:\\limit", F)] {
            claude(&f, cwd);
            turn(&f, cwd, end);
        }
        pass(&f, SETTLE_MS + RUN_GAP_MS);
        let all = got.borrow().clone();
        assert_eq!(all.len(), 1, "{on:?}: {all:?}");
        assert_eq!((all[0].title.as_str(), all[0].body.as_str()), (name, body));
    }
}

#[test]
fn by_default_no_end_shows_a_notification() {
    let f = Fx::new();
    let got: Rc<RefCell<Vec<Toast>>> = Rc::default();
    let sink = Rc::clone(&got);
    f.ctl
        .borrow_mut()
        .set_toast_sink(Rc::new(move |t: &Toast| sink.borrow_mut().push(t.clone())));
    f.tabs(&["C:\\work", "C:\\other"]);
    f.visit(1);
    claude(&f, "C:\\work");
    for end in [D, E, F] {
        turn(&f, "C:\\work", end);
        assert_eq!(waiting(&f), 0, "and nothing keeps the timer");
        pass(&f, SETTLE_MS + 500);
    }
    // Switched on now, the end that stands stays quiet.
    set_notify_limit_on(&f.prefs, true);
    pass(&f, SETTLE_MS + 500);
    assert!(got.borrow().is_empty(), "{:?}", got.borrow());
}

#[test]
fn the_questions_switch_tells_no_end_and_the_ends_switches_no_question() {
    let f = Fx::new();
    let got = alerts(&f, [false; 3]);
    set_notify_ask_on(&f.prefs, true);
    f.tabs(&["C:\\work", "C:\\other"]);
    f.visit(1);
    claude(&f, "C:\\work");
    for end in [D, E, F] {
        turn(&f, "C:\\work", end);
        pass(&f, SETTLE_MS + 500);
    }
    assert!(got.borrow().is_empty(), "{:?}", got.borrow());
    let ask = |f: &Fx| {
        works(f, "C:\\work");
        f.say("C:\\work", Q);
        f.pump_until("the question", |f| f.in_set("question", 0));
        pass(f, SETTLE_MS + 500);
    };
    ask(&f);
    assert_eq!(got.borrow().len(), 1, "the question is told as before");
    set_notify_ask_on(&f.prefs, false);
    set_notify_done_on(&f.prefs, true);
    set_notify_failed_on(&f.prefs, true);
    set_notify_limit_on(&f.prefs, true);
    ask(&f);
    assert_eq!(got.borrow().len(), 1, "{:?}", got.borrow());
}

#[test]
fn nothing_while_the_person_looks_at_the_tab_that_finished() {
    let f = Fx::new();
    let got = alerts(&f, [true; 3]);
    f.tabs(&["C:\\work"]);
    f.visit(0);
    claude(&f, "C:\\work");
    works(&f, "C:\\work");
    f.say("C:\\work", D);
    f.pump_until("the end", |f| !f.working(0));
    pass(&f, 2 * SETTLE_MS);
    assert!(got.borrow().is_empty(), "in view");
    // The window goes behind; the person is back before the wait is over.
    f.ctl.borrow_mut().on_focus(false);
    turn(&f, "C:\\work", D);
    f.step(1_000);
    f.ctl.borrow_mut().on_focus(true);
    pass(&f, 2 * SETTLE_MS);
    assert!(got.borrow().is_empty(), "seen in time");
    // Behind for longer: the tab in front is told too.
    f.ctl.borrow_mut().on_focus(false);
    turn(&f, "C:\\work", D);
    f.step(SETTLE_MS);
    assert_eq!(got.borrow().len(), 1);
}

/// Claude's turn ended but its screen says a shell still runs: that is work, and is told once the shell is done.
#[test]
fn work_still_running_in_the_background_is_not_finished() {
    let f = Fx::new();
    let got = alerts(&f, [true; 3]);
    f.tabs(&["C:\\work", "C:\\other"]);
    f.visit(1);
    claude(&f, "C:\\work");
    let rule = "\u{2500}".repeat(40);
    f.say(
        "C:\\work",
        &paint(&[
            "\u{273b} Churned for 8s \u{b7} done 7:49 \u{b7} 1 shell still running",
            rule.as_str(),
            "\u{276f} ",
            rule.as_str(),
        ]),
    );
    works(&f, "C:\\work");
    f.say("C:\\work", D);
    f.holds_for("work in the background", 250, 4 * SETTLE_MS, |f| {
        f.working(0) && got.borrow().is_empty()
    });
    f.say("C:\\work", clear());
    f.until_step("finished", 250, 4_000, |f| f.in_set("done", 0));
    f.step(SETTLE_MS);
    assert_eq!(got.borrow().len(), 1);
    assert_eq!(got.borrow()[0].body, "Claude finished.");
}

#[test]
fn quick_turns_in_a_row_notify_once() {
    let f = Fx::new();
    let got = alerts(&f, [true; 3]);
    f.tabs(&["C:\\work", "C:\\other"]);
    f.visit(1);
    claude(&f, "C:\\work");
    for _ in 0..8 {
        turn(&f, "C:\\work", D);
        f.step(20_000);
    }
    assert_eq!(got.borrow().len(), 1, "{:?}", got.borrow());
    // The last of them stops with an error, long after the one that was told.
    turn(&f, "C:\\work", E);
    f.step(SETTLE_MS);
    assert_eq!(got.borrow().len(), 2);
    assert_eq!(got.borrow()[1].body, "Claude stopped with an error.");
    // A turn well after them is news again.
    f.step(RUN_GAP_MS + 1);
    turn(&f, "C:\\work", D);
    f.step(SETTLE_MS);
    assert_eq!(got.borrow().len(), 3);
}

#[test]
fn a_new_turn_or_a_look_in_the_wait_cancels_it() {
    let f = Fx::new();
    let got = alerts(&f, [true; 3]);
    f.tabs(&["C:\\work", "C:\\other"]);
    f.visit(1);
    claude(&f, "C:\\work");
    turn(&f, "C:\\work", D);
    f.step(1_000);
    works(&f, "C:\\work");
    pass(&f, 2 * SETTLE_MS);
    assert!(got.borrow().is_empty(), "it works again");
    turn(&f, "C:\\work", D);
    f.step(1_000);
    f.visit(0);
    f.visit(1);
    pass(&f, 2 * SETTLE_MS);
    assert!(got.borrow().is_empty(), "it was looked at");
}

#[test]
fn a_click_on_a_finish_notification_brings_the_tab_to_the_front() {
    let f = Fx::new();
    let got = alerts(&f, [true; 3]);
    let ids = f.tabs(&["C:\\work", "C:\\other"]);
    f.visit(1);
    claude(&f, "C:\\work");
    turn(&f, "C:\\work", D);
    f.step(SETTLE_MS);
    let tab = got.borrow()[0].tab.clone();
    f.ctl.borrow_mut().on_msg(UiMsg::ToastClicked(tab));
    f.pump();
    assert_eq!(f.front(), ids[0]);
}

/// The tab's name and a fixed sentence are all that leaves the window: not the screen, the folder's path or the error.
#[test]
fn no_words_of_the_turn_reach_the_notification() {
    let f = Fx::new();
    let got = alerts(&f, [true; 3]);
    let ids = f.tabs(&["C:\\secret\\work", "C:\\other"]);
    f.visit(1);
    claude(&f, "C:\\secret\\work");
    f.say(
        "C:\\secret\\work",
        &paint(&[
            "\u{276f} my private prompt",
            "\u{25cf} API Error: 500 the private answer",
        ]),
    );
    turn(&f, "C:\\secret\\work", E);
    f.step(SETTLE_MS);
    assert_eq!(
        *got.borrow(),
        [Toast {
            tab: ids[0].clone(),
            title: "work".into(),
            body: "Claude stopped with an error.".into(),
        }]
    );
}
