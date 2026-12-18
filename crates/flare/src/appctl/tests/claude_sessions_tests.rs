//! The session rows (rules 1380 to 1382, 1720 to 1723) in the real window controller: fake shells, the agent's title
//! and hook signals as Claude prints them, the tab menu's "Manage session" flyout and the Flare mark's menu picked
//! through `menu_picked`, the busy question answered through the dialog's own callbacks, and the keys read back from
//! what each fake shell was sent.

use slint::Model;

use super::*;
use crate::claude_sessions::{
    AFTER_TURN, CANCEL_COMPACT, CLOSE_ALL, COMPACT_ALL, COMPACT_TAB, END_ALL, END_TAB,
    ENTER_AFTER_MS, INTERRUPT_SETTLE_MS, MANAGE, NO_SESSION, SETTINGS, START_ALL, START_TAB,
};

const SID: &str = "5a1d0c2e-1111-4222-8333-94445555a666";

fn written(f: &Fx, cwd: &str) -> String {
    String::from_utf8_lossy(&f.made_with(cwd)[0].written()).into_owned()
}

fn id_of(f: &Fx, cwd: &str) -> String {
    let i = f.cwds().iter().position(|c| c == cwd).expect("a tab there");
    f.ids()[i].clone()
}

/// The shell of `cwd` printed its prompt (Flare's prompt hook reports the folder).
fn prompt(f: &Fx, cwd: &str) {
    let before = f.ctl.borrow().hub.prompts_seen(&id_of(f, cwd));
    f.say(cwd, &format!("\x1b]9;9;{cwd}\x07"));
    f.pump_until("the prompt report", |f| {
        f.ctl.borrow().hub.prompts_seen(&id_of(f, cwd)) > before
    });
}

/// A plain shell at its prompt the poll has looked at: no agent.
fn plain_shell(f: &Fx, cwd: &str) -> String {
    let id = id_of(f, cwd);
    f.ctl.borrow().hub.queue_poll_answer(&id, false, None);
    f.ctl.borrow_mut().host_wake();
    prompt(f, cwd);
    assert!(f.ctl.borrow().hub.polled(&id));
    id
}

/// Claude draws its prompt box holding `text`, as it does at rest and after each key.
fn boxed(f: &Fx, cwd: &str, text: &str) {
    let id = id_of(f, cwd);
    let rule = "\u{2500}".repeat(40);
    f.say(
        cwd,
        &format!("\r\n{rule}\r\n\u{276f} {text}\r\n{rule}\r\n  auto mode on"),
    );
    let want = text.to_string();
    f.pump_until("the box", |f| {
        let c = f.ctl.borrow();
        let h = c.handle_of(&id).expect("a handle");
        flare_agent::question::prompt_text(&h.typed_tail(flare_agent::indicator::SCREEN_TAIL_ROWS))
            == Some(want.clone())
    });
}

/// Claude idle in `cwd`, its session named by its hooks, its prompt box empty.
fn idle_claude(f: &Fx, cwd: &str) -> String {
    let id = f.claude_in(cwd);
    boxed(f, cwd, "");
    f.say(
        cwd,
        &format!("\x1b]777;flare-agent;state=done;session={SID}\x07"),
    );
    f.pump_until("the session", |f| {
        f.ctl.borrow().hub.last_claude_session(&id) == Some(SID)
    });
    f.pump_until("idle", |f| !f.ctl.borrow().hub.working(&id));
    id
}

fn working(f: &Fx, cwd: &str) {
    let id = id_of(f, cwd);
    f.say(cwd, OSC_WORKING);
    f.pump_until("working", |f| f.ctl.borrow().hub.working(&id));
}

fn rests(f: &Fx, cwd: &str) {
    let id = id_of(f, cwd);
    f.say(cwd, OSC_DONE);
    f.pump_until("at rest", |f| !f.ctl.borrow().hub.working(&id));
}

/// The open menu's rows: label, hint, greyed.
fn shown_rows() -> impl Fn(&Fx) -> Vec<(String, String, bool)> {
    |f: &Fx| {
        let rows = f.h.comp.get_menu_rows();
        (0..rows.row_count())
            .map(|i| {
                let r = rows.row_data(i).unwrap();
                (r.label.to_string(), r.hint.to_string(), r.disabled)
            })
            .collect()
    }
}

/// `tab`'s menu rows (label, hint, greyed).
fn tab_menu(f: &Fx, tab: &str) -> Vec<(String, String, bool)> {
    f.ctl.borrow_mut().open_tab_menu(tab, 10.0, 10.0);
    let rows = shown_rows()(f);
    f.ctl.borrow_mut().close_menu();
    rows
}

/// The Flare mark's menu rows (label, hint, greyed).
fn mark_menu(f: &Fx) -> Vec<(String, String, bool)> {
    f.ctl.borrow_mut().mark_clicked();
    let rows = shown_rows()(f);
    f.ctl.borrow_mut().close_menu();
    rows
}

fn picks_row(f: &Fx, label: &str) {
    let rows = f.h.comp.get_menu_rows();
    let i = (0..rows.row_count())
        .find(|&i| rows.row_data(i).unwrap().label.starts_with(label))
        .unwrap_or_else(|| panic!("no row {label}"));
    assert!(!rows.row_data(i).unwrap().disabled, "{label} is greyed");
    f.ctl.borrow_mut().menu_picked(i32::try_from(i).unwrap());
}

/// Opens `tab`'s menu and picks the row that starts with `label` (a row of the "Manage session" flyout too).
fn pick(f: &Fx, tab: &str, label: &str) {
    f.ctl.borrow_mut().open_tab_menu(tab, 10.0, 10.0);
    picks_row(f, label);
}

/// Clicks the Flare mark and picks the row that starts with `label`.
fn pick_mark(f: &Fx, label: &str) {
    f.ctl.borrow_mut().mark_clicked();
    picks_row(f, label);
}

/// Lets the clock run `ms` and the controller's timer body take it.
fn later(f: &Fx, ms: u64) {
    f.clock.set(f.clock.get() + ms);
    f.ctl.borrow_mut().tick();
    f.pump();
}

fn r(label: &str, hint: &str, off: bool) -> (String, String, bool) {
    (label.into(), hint.into(), off)
}

/// Rules 1720 and 1721: the tab menu has one "Manage session" flyout for its own session, the mark's menu the rows for
/// all of them with their counts; nothing about all sessions is left in the tab menu.
#[test]
fn the_rows_follow_the_tabs_and_show_their_counts() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b", "C:\\c"]);
    let c = plain_shell(&f, "C:\\c");
    let a = idle_claude(&f, "C:\\a");
    let rows = tab_menu(&f, &a);
    assert_eq!(rows[0].0, "Close tab", "the tab's own rows stay first");
    assert_eq!(rows[1].0, "Copy folder path");
    assert_eq!(
        rows[2..5],
        [
            r(MANAGE, "", false),
            r(COMPACT_TAB, "", false),
            r(END_TAB, "", false)
        ]
    );
    assert!(
        !rows
            .iter()
            .any(|(l, _, _)| l.contains("Claude") || l.contains(" all ")),
        "{rows:?}"
    );
    let rows = tab_menu(&f, &c);
    assert_eq!(
        rows[2..6],
        [
            r(MANAGE, "", false),
            r(COMPACT_TAB, NO_SESSION, true),
            r(END_TAB, NO_SESSION, true),
            r(START_TAB, "", false)
        ]
    );
    // b has no prompt report yet and the poll never looked: Start is greyed.
    let b = id_of(&f, "C:\\b");
    let rows = tab_menu(&f, &b);
    assert_eq!(
        rows[5],
        r(START_TAB, crate::claude_sessions::NOT_READY, true)
    );
    assert_eq!(
        mark_menu(&f),
        [
            r(COMPACT_ALL, "1", false),
            r(END_ALL, "1", false),
            r(START_ALL, "1", false),
            r(CLOSE_ALL, "3", false),
            r(SETTINGS, "Ctrl+,", false),
        ]
    );
}

/// Rule 1721: with no session and no free shell, the mark's session rows are greyed with their reasons.
#[test]
fn nothing_to_act_on_greys_the_rows() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let rows = mark_menu(&f);
    assert_eq!(
        rows[0],
        r(COMPACT_ALL, crate::claude_sessions::NONE_RUNNING, true)
    );
    assert_eq!(
        rows[1],
        r(END_ALL, crate::claude_sessions::NONE_RUNNING, true)
    );
    assert_eq!(
        rows[2],
        r(START_ALL, crate::claude_sessions::NO_IDLE_SHELL, true)
    );
    assert_eq!(rows[3], r(CLOSE_ALL, "1", false));
}

/// Rule 1381: End all types "/exit" in each idle Claude, the Enter 300 ms later, and every tab stays open.
#[test]
fn end_all_types_exit_then_enter_and_keeps_every_tab() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b", "C:\\c"]);
    let c = plain_shell(&f, "C:\\c");
    let a = idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    pick_mark(&f, END_ALL);
    assert!(!f.h.comp.get_dialog_open(), "no question: nobody works");
    f.pump_until("the exits", |f| {
        written(f, "C:\\a") == "/exit" && written(f, "C:\\b") == "/exit"
    });
    boxed(&f, "C:\\a", "/exit");
    boxed(&f, "C:\\b", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("the Enters", |f| {
        written(f, "C:\\a") == "/exit\r" && written(f, "C:\\b") == "/exit\r"
    });
    assert_eq!(written(&f, "C:\\c"), "", "the plain shell gets nothing");
    prompt(&f, "C:\\a");
    prompt(&f, "C:\\b");
    assert!(f.ctl.borrow().claude_running().is_empty(), "both done");
    assert_eq!(f.ids(), [a, b, c], "no tab closed");
}

/// Rule 1382: a busy Claude asks first; Cancel does nothing at all, the idle tab included.
#[test]
fn a_busy_claude_asks_and_cancel_does_nothing() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    idle_claude(&f, "C:\\a");
    idle_claude(&f, "C:\\b");
    working(&f, "C:\\b");
    pick_mark(&f, END_ALL);
    assert!(f.h.comp.get_dialog_open());
    assert_eq!(f.h.comp.get_dialog_title().as_str(), "1 session is working");
    assert_eq!(f.h.comp.get_dialog_alt_label().as_str(), "Wait");
    assert_eq!(f.h.comp.get_dialog_primary().as_str(), "End now");
    f.h.comp.invoke_dialog_cancel();
    assert!(!f.h.comp.get_dialog_open());
    assert_eq!(
        f.h.comp.get_dialog_alt_label().as_str(),
        "",
        "the next question has two buttons"
    );
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "");
    assert_eq!(written(&f, "C:\\b"), "");
}

/// Rule 1382: Wait ends the idle one now and the busy one once it rests, with no key before that.
#[test]
fn wait_ends_the_busy_claude_once_it_rests() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    idle_claude(&f, "C:\\a");
    idle_claude(&f, "C:\\b");
    working(&f, "C:\\b");
    pick_mark(&f, END_ALL);
    f.h.comp.invoke_dialog_alt();
    assert!(!f.h.comp.get_dialog_open());
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
    later(&f, 120_000);
    assert_eq!(written(&f, "C:\\b"), "", "nothing while it works");
    rests(&f, "C:\\b");
    f.pump_until("b's exit", |f| written(f, "C:\\b") == "/exit");
    // The exit came from the terminal's drain, not the timer: the Enter still needs the timer running.
    assert!(f.ctl.borrow().timer_on, "the Enter has a timer");
    boxed(&f, "C:\\b", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("b's Enter", |f| written(f, "C:\\b") == "/exit\r");
}

/// Rule 1382: End now sends Escape to the busy Claude first, then ends it once it rests.
#[test]
fn end_now_interrupts_then_ends() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    working(&f, "C:\\a");
    pick(&f, &a, END_TAB);
    assert_eq!(f.h.comp.get_dialog_title().as_str(), "1 session is working");
    f.h.comp.invoke_dialog_confirm();
    f.pump_until("the Escape", |f| written(f, "C:\\a") == "\x1b");
    rests(&f, "C:\\a");
    later(&f, INTERRUPT_SETTLE_MS);
    f.pump_until("the exit", |f| written(f, "C:\\a") == "\x1b/exit");
    boxed(&f, "C:\\a", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("the Enter", |f| written(f, "C:\\a") == "\x1b/exit\r");
}

/// Rule 1381: Start Claude types the line in the free shell, resuming the session it last had.
#[test]
fn start_types_the_resume_line_of_the_last_session() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    let a = idle_claude(&f, "C:\\a");
    let b = plain_shell(&f, "C:\\b");
    // a's Claude ends: the poll no longer finds it and its shell is back at the prompt.
    f.agent_exits(&a);
    f.say("C:\\a", "\x1b]0;\x07");
    prompt(&f, "C:\\a");
    f.pump_until("a free", |f| !f.ctl.borrow().hub.agent_here(&a));
    assert_eq!(mark_menu(&f)[2], r(START_ALL, "2", false));
    pick_mark(&f, START_ALL);
    f.pump_until("the lines", |f| {
        written(f, "C:\\a") == format!("claude --resume {SID}\r")
            && written(f, "C:\\b") == "claude\r"
    });
    // Typed once: the prompt is no longer fresh, so a second pick finds nothing to start.
    f.ctl.borrow_mut().host_wake();
    let rows = tab_menu(&f, &b);
    assert_eq!(
        rows[5],
        r(START_TAB, crate::claude_sessions::SHELL_BUSY, true)
    );
}

/// Rule 1381: a draft in Claude's prompt box keeps the tab: nothing is typed into it.
#[test]
fn a_draft_is_never_sent() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    // Claude's prompt box with unsent words, as it draws it.
    boxed(&f, "C:\\a", "half a thought");
    assert!(f.ctl.borrow().claude_facts(&a).draft());
    pick(&f, &a, END_TAB);
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "");
    assert!(f.ctl.borrow().claude_running().is_empty());
}

/// Review: the shell reported its prompt after the last key (Claude quit, its mark not yet gone): "/exit" is never
/// typed into the shell.
#[test]
fn a_shell_back_at_its_prompt_gets_no_exit() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    prompt(&f, "C:\\a");
    assert!(
        f.ctl.borrow().claude_facts(&a).claude,
        "the mark is still there"
    );
    pick(&f, &a, END_TAB);
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "");
    assert!(f.ctl.borrow().claude_running().is_empty());
}

/// Review: no prompt box on the screen (a picker or menu of Claude's): nothing is typed.
#[test]
fn no_prompt_box_gets_no_exit() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    // A picker fills the screen's tail: the box is no longer among the rows read.
    let picker: String = (1..=20).map(|i| format!("\r\n  {i}. a model")).collect();
    f.say("C:\\a", &format!("\r\n  Select model{picker}"));
    f.pump_until("the box gone", |f| {
        f.ctl.borrow().claude_facts(&a).prompt_box.is_none()
    });
    pick(&f, &a, END_TAB);
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "");
}

/// Review: the Enter waits for "/exit" to show in the box; with other words there it is never pressed.
#[test]
fn the_enter_waits_for_the_echo() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    pick(&f, &a, END_TAB);
    f.pump_until("the exit", |f| written(f, "C:\\a") == "/exit");
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/exit", "no echo yet: no Enter");
    boxed(&f, "C:\\a", "hi/exit");
    later(&f, crate::claude_sessions::ECHO_WAIT_MS);
    assert_eq!(written(&f, "C:\\a"), "/exit", "never sends other words");
    assert!(f.ctl.borrow().claude_running().is_empty(), "given up");
}

/// Rule 1722: Compact session types "/compact" into an idle Claude, its Enter once the box shows it; the tab stays.
#[test]
fn compact_types_the_word_then_the_enter() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    pick(&f, &a, COMPACT_TAB);
    f.pump_until("the word", |f| written(f, "C:\\a") == "/compact");
    boxed(&f, "C:\\a", "/compact");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("the Enter", |f| written(f, "C:\\a") == "/compact\r");
    assert!(f.ctl.borrow().claude_running().is_empty(), "done");
    assert_eq!(f.ids(), [a]);
}

/// Rule 1722: a busy Claude's compact waits for the turn (the row says so and can take it back), then fires once.
#[test]
fn a_busy_compact_waits_for_the_turn_and_fires_once() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    working(&f, "C:\\a");
    assert_eq!(tab_menu(&f, &a)[3], r(COMPACT_TAB, AFTER_TURN, false));
    pick(&f, &a, COMPACT_TAB);
    assert!(!f.h.comp.get_dialog_open(), "no question: it waits");
    assert_eq!(tab_menu(&f, &a)[3], r(CANCEL_COMPACT, AFTER_TURN, false));
    assert_eq!(mark_menu(&f)[0], r(COMPACT_ALL, "1 later", false));
    later(&f, 600_000);
    assert_eq!(written(&f, "C:\\a"), "", "nothing while it works");
    rests(&f, "C:\\a");
    boxed(&f, "C:\\a", "");
    f.pump_until("the word", |f| written(f, "C:\\a") == "/compact");
    boxed(&f, "C:\\a", "/compact");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("the Enter", |f| written(f, "C:\\a") == "/compact\r");
    // Once: the next turn and rest type nothing more.
    working(&f, "C:\\a");
    rests(&f, "C:\\a");
    boxed(&f, "C:\\a", "");
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "/compact\r");
    assert_eq!(tab_menu(&f, &a)[3], r(COMPACT_TAB, "", false));
}

/// Rule 1722: a draft holds the compact; once the person clears the box it waits for the box to settle, then the
/// window's own timer types it (no terminal output needed).
#[test]
fn a_compact_held_by_a_draft_waits_for_the_box_to_settle() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    boxed(&f, "C:\\a", "half a thought");
    pick(&f, &a, COMPACT_TAB);
    assert_eq!(written(&f, "C:\\a"), "", "a draft is never typed into");
    boxed(&f, "C:\\a", "");
    later(&f, 10);
    assert_eq!(
        written(&f, "C:\\a"),
        "",
        "a box just cleared is not typed into"
    );
    later(&f, crate::claude_sessions::DRAFT_SETTLE_MS);
    f.pump_until("the word", |f| written(f, "C:\\a") == "/compact");
}

/// Rule 1722: a queued compact is taken back by its row, and goes with its tab.
#[test]
fn a_queued_compact_is_cancelled_or_goes_with_its_tab() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    let a = idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    working(&f, "C:\\a");
    working(&f, "C:\\b");
    pick_mark(&f, COMPACT_ALL);
    assert_eq!(f.ctl.borrow().claude_running(), [a.clone(), b.clone()]);
    pick(&f, &a, CANCEL_COMPACT);
    f.ctl.borrow_mut().close_now(&b);
    later(&f, 10);
    assert!(f.ctl.borrow().claude_running().is_empty(), "both gone");
    rests(&f, "C:\\a");
    boxed(&f, "C:\\a", "");
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "", "taken back: nothing typed");
}

/// Rule 1720: a Codex tab's rows are greyed and named; Compact all and End all leave it alone.
#[test]
fn a_codex_tab_is_greyed_and_left_alone() {
    let f = fx();
    f.open_tabs(&["C:\\x", "C:\\a"]);
    let x = id_of(&f, "C:\\x");
    f.ctl
        .borrow()
        .hub
        .queue_poll_answer(&x, true, Some(flare_agent::kinds::DetectedAgent::Codex));
    f.ctl.borrow_mut().host_wake();
    f.pump_until("codex", |f| f.ctl.borrow().hub.agent_here(&x));
    idle_claude(&f, "C:\\a");
    let rows = tab_menu(&f, &x);
    assert_eq!(
        rows[2..5],
        [
            r(MANAGE, "", false),
            r(COMPACT_TAB, "Not for Codex", true),
            r(END_TAB, "Not for Codex", true)
        ]
    );
    pick_mark(&f, COMPACT_ALL);
    f.pump_until("a's word", |f| written(f, "C:\\a") == "/compact");
    assert_eq!(written(&f, "C:\\x"), "", "Codex gets nothing");
}

/// Rule 1721: Close all sessions closes every tab at once when no agent works, and asks first when one does: Cancel
/// keeps them all, the go-ahead closes them all and the window stays.
#[test]
fn close_all_closes_every_tab_and_asks_when_one_works() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    idle_claude(&f, "C:\\a");
    working(&f, "C:\\a");
    pick_mark(&f, CLOSE_ALL);
    assert!(f.h.comp.get_dialog_open());
    assert_eq!(
        f.h.comp.get_dialog_title().as_str(),
        "Stop the agent and close all tabs?"
    );
    assert_eq!(f.h.comp.get_dialog_primary().as_str(), "Close all tabs");
    f.h.comp.invoke_dialog_cancel();
    assert_eq!(f.ids().len(), 2, "Cancel keeps them");
    pick_mark(&f, CLOSE_ALL);
    f.h.comp.invoke_dialog_confirm();
    assert!(f.ids().is_empty(), "all closed");
    assert!(!f.ctl.borrow().ended, "the window stays");
    // Nothing at work: no question.
    f.open_tabs(&["C:\\c", "C:\\d"]);
    pick_mark(&f, CLOSE_ALL);
    assert!(!f.h.comp.get_dialog_open());
    assert!(f.ids().is_empty());
    assert_eq!(
        mark_menu(&f)[3],
        r(CLOSE_ALL, crate::claude_sessions::NO_TABS, true)
    );
}

/// Rule 1721: the Settings row opens Settings, and never closes it.
#[test]
fn the_settings_row_opens_settings() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let settings_up = |f: &Fx| {
        let c = f.ctl.borrow();
        let front = c.model.state.active_id.clone();
        c.model
            .state
            .tabs
            .iter()
            .any(|t| Some(&t.id) == front.as_ref() && t.kind == TabKind::Settings)
    };
    pick_mark(&f, SETTINGS);
    assert!(settings_up(&f));
    pick_mark(&f, SETTINGS);
    assert!(settings_up(&f), "still up");
}

/// Rule 1721: a click on the Flare mark opens its menu under the mark; a press that moves past the drag threshold
/// moves the window instead and opens nothing; a click with the menu up closes it.
#[test]
fn a_click_on_the_mark_opens_its_menu_and_a_drag_does_not() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    f.h.drag((22.0, 18.0), (60.0, 30.0), 6);
    f.h.advance(0);
    assert!(!f.h.comp.get_menu_open(), "a drag opens nothing");
    f.h.click(22.0, 18.0);
    f.h.advance(0);
    assert!(f.h.comp.get_menu_open(), "a click opens it");
    assert!(f.h.comp.get_mark_menu_open(), "the mark stays lit");
    assert_eq!(
        f.h.comp.get_menu_x(),
        crate::appctl::claude_glue::MARK_MENU_X
    );
    assert_eq!(f.h.comp.get_menu_y(), BAR_H);
    let first =
        f.h.comp
            .get_menu_rows()
            .row_data(0)
            .unwrap()
            .label
            .to_string();
    assert_eq!(first, COMPACT_ALL);
    // The menu's own scrim takes the next press: the menu closes.
    f.h.click(22.0, 18.0);
    f.h.advance(0);
    assert!(!f.h.comp.get_menu_open());
    assert!(!f.h.comp.get_mark_menu_open());
    // Tabs in the sidebar: the mark sits in the bar above it and does the same.
    f.ctl.borrow_mut().toggle_sidebar();
    f.h.advance(0);
    f.h.drag((24.0, 18.0), (70.0, 30.0), 6);
    f.h.advance(0);
    assert!(!f.h.comp.get_menu_open(), "a drag opens nothing");
    f.h.click(24.0, 18.0);
    f.h.advance(0);
    assert!(f.h.comp.get_mark_menu_open(), "a click opens it");
}

/// Rules 1720 and 1721, drawn: the mark's menu hangs under the mark, and the tab menu's "Manage session" flyout opens
/// beside its row. Off screen (the test window), saved as PNG when `FLARE_SAVE_SESSION_MENU_PNG` names a folder.
#[test]
fn both_menus_are_drawn_where_they_belong() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b", "C:\\c"]);
    plain_shell(&f, "C:\\c");
    let a = idle_claude(&f, "C:\\a");
    idle_claude(&f, "C:\\b");
    working(&f, "C:\\b");
    let save = |frame: &crate::ui_harness::Frame, name: &str| {
        if let Ok(dir) = std::env::var("FLARE_SAVE_SESSION_MENU_PNG") {
            frame
                .save_png(&std::path::Path::new(&dir).join(name))
                .unwrap();
        }
    };
    f.h.click(22.0, 18.0);
    f.h.advance(0);
    let _ = f.h.render();
    f.h.advance(0);
    let shot = f.h.render();
    save(&shot, "mark-menu.png");
    let (px, py) = (f.h.comp.get_menu_panel_x(), f.h.comp.get_menu_panel_y());
    assert_eq!((px, py), (crate::appctl::claude_glue::MARK_MENU_X, BAR_H));
    // The panel's flat colour inside it, under the mark.
    let inside = shot.px(f.h.phys(px + 150.0), f.h.phys(py + 4.0));
    let bar = shot.px(f.h.phys(px + 150.0), f.h.phys(BAR_H - 4.0));
    assert_ne!(inside, bar, "a panel under the bar");
    // Keys: Down walks onto the first row.
    f.h.key_text(slint::SharedString::from(slint::platform::Key::DownArrow).as_str());
    f.h.advance(0);
    save(&f.h.render(), "mark-menu-keyed.png");
    f.h.key_text(slint::SharedString::from(slint::platform::Key::Escape).as_str());
    f.h.advance(0);
    assert!(!f.h.comp.get_menu_open(), "Escape closes it");
    // The tab menu, its "Manage session" row hovered: the flyout beside it.
    f.ctl.borrow_mut().open_tab_menu(&a, 120.0, 30.0);
    f.h.advance(0);
    let _ = f.h.render();
    let (mx, my) = (f.h.comp.get_menu_panel_x(), f.h.comp.get_menu_panel_y());
    let hr = 1.0;
    f.h.move_to(mx + 30.0, my + hr + 2.0 * (28.0 + hr) + 14.0);
    f.h.advance(0);
    let _ = f.h.render();
    f.h.advance(0);
    let shot = f.h.render();
    save(&shot, "tab-menu-manage-session.png");
    let mw = f.h.comp.get_menu_w();
    let flyout = shot.px(f.h.phys(mx + mw + 60.0), f.h.phys(my + 2.0 * 29.0 + 14.0));
    let beside = shot.px(f.h.phys(mx + mw + 60.0), f.h.phys(my + 8.0 * 29.0));
    assert_ne!(flyout, beside, "the flyout is drawn beside its row");
    f.ctl.borrow_mut().close_menu();
    // A busy tab's flyout, for the record.
    let b = id_of(&f, "C:\\b");
    f.ctl.borrow_mut().open_tab_menu(&b, 300.0, 30.0);
    f.h.advance(0);
    let _ = f.h.render();
    let (mx, my) = (f.h.comp.get_menu_panel_x(), f.h.comp.get_menu_panel_y());
    f.h.move_to(mx + 30.0, my + hr + 2.0 * (28.0 + hr) + 14.0);
    f.h.advance(0);
    let _ = f.h.render();
    f.h.advance(0);
    save(&f.h.render(), "tab-menu-busy.png");
    f.ctl.borrow_mut().close_menu();
    // A plain shell's.
    let c = id_of(&f, "C:\\c");
    f.ctl.borrow_mut().open_tab_menu(&c, 480.0, 30.0);
    f.h.advance(0);
    let _ = f.h.render();
    let (mx, my) = (f.h.comp.get_menu_panel_x(), f.h.comp.get_menu_panel_y());
    f.h.move_to(mx + 30.0, my + hr + 2.0 * (28.0 + hr) + 14.0);
    f.h.advance(0);
    let _ = f.h.render();
    f.h.advance(0);
    save(&f.h.render(), "tab-menu-plain-shell.png");
}

/// Rule 1721: the mark is icon-only, so it has a tooltip, "Sessions"; a press on it puts the tooltip away.
#[test]
fn the_mark_has_a_tooltip() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    f.h.move_to(22.0, 18.0);
    f.h.advance(0);
    f.clock.set(f.clock.get() + 1001);
    f.ctl.borrow_mut().tick();
    f.h.advance(0);
    assert!(f.h.comp.get_tip_visible());
    assert_eq!(f.h.comp.get_tip_text().as_str(), "Sessions");
    f.h.click(22.0, 18.0);
    f.h.advance(0);
    assert!(!f.h.comp.get_tip_visible(), "the press puts it away");
    assert!(f.h.comp.get_mark_menu_open());
}
