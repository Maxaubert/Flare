//! The session rows (rules 1380 to 1382, 1720 to 1723) in the real window controller: fake shells, the agent's title
//! and hook signals as Claude prints them, the tab menu's "Manage session" flyout and the Flare mark's menu picked
//! through `menu_picked`, the busy question answered through the dialog's own callbacks, and the keys read back from
//! what each fake shell was sent.

use slint::Model;

use super::*;
use crate::claude_sessions::{
    AFTER_TURN, BOX_EMPTY, BOX_IN_USE, CANCEL_COMPACT, COMPACT_ALL, COMPACT_TAB, END_ALL, END_TAB,
    ENTER_AFTER_MS, FORK_TAB, INTERRUPT_SETTLE_MS, MANAGE, NO_BOX, NO_SESSION, NONE_RUNNING,
    RC_ALL, RC_HEAD, SEARCH, SETTINGS, START_ALL, START_TAB,
};

pub(super) const SID: &str = "5a1d0c2e-1111-4222-8333-94445555a666";

const COPY_SESSION: &str = "Session ID";

pub(super) fn written(f: &Fx, cwd: &str) -> String {
    f.drain_writes();
    String::from_utf8_lossy(&f.made_with(cwd)[0].written()).into_owned()
}

pub(super) fn id_of(f: &Fx, cwd: &str) -> String {
    let i = f.cwds().iter().position(|c| c == cwd).expect("a tab there");
    f.ids()[i].clone()
}

/// What Flare's prompt hook reports of the folder `cwd`: OSC 7 for a Mac folder, which OSC 9;9 does not take.
pub(super) fn prompt_report(cwd: &str) -> String {
    if cwd.starts_with('/') {
        format!("\x1b]7;file://{cwd}\x07")
    } else {
        format!("\x1b]9;9;{cwd}\x07")
    }
}

/// The shell of `cwd` printed its prompt.
pub(super) fn prompt(f: &Fx, cwd: &str) {
    let before = f.ctl.borrow().hub.prompts_seen(&id_of(f, cwd));
    f.say(cwd, &prompt_report(cwd));
    f.pump_until("the prompt report", |f| {
        f.ctl.borrow().hub.prompts_seen(&id_of(f, cwd)) > before
    });
}

/// A plain shell at its prompt the poll has looked at: no agent.
pub(super) fn plain_shell(f: &Fx, cwd: &str) -> String {
    let id = id_of(f, cwd);
    f.ctl.borrow().hub.queue_poll_answer(&id, false, None);
    f.ctl.borrow_mut().host_wake();
    prompt(f, cwd);
    assert!(f.ctl.borrow().hub.polled(&id));
    id
}

/// Claude draws its prompt box holding `text`, as it does at rest and after each key.
pub(super) fn boxed(f: &Fx, cwd: &str, text: &str) {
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
pub(super) fn idle_claude(f: &Fx, cwd: &str) -> String {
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

pub(super) fn working(f: &Fx, cwd: &str) {
    let id = id_of(f, cwd);
    f.say(cwd, OSC_WORKING);
    f.pump_until("working", |f| f.ctl.borrow().hub.working(&id));
}

pub(super) fn rests(f: &Fx, cwd: &str) {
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
pub(super) fn tab_menu(f: &Fx, tab: &str) -> Vec<(String, String, bool)> {
    f.ctl.borrow_mut().open_tab_menu(tab, 10.0, 10.0);
    let rows = shown_rows()(f);
    f.ctl.borrow_mut().close_menu();
    rows
}

/// `tab`'s "Manage session" row and the rows after it, its flyout first. How many of the tab's own rows stand before
/// them depends on what is known of the tab.
pub(super) fn manage_rows(f: &Fx, tab: &str) -> Vec<(String, String, bool)> {
    let mut rows = tab_menu(f, tab);
    let at = rows.iter().position(|r| r.0 == MANAGE).expect(MANAGE);
    rows.split_off(at)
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
pub(super) fn pick(f: &Fx, tab: &str, label: &str) {
    f.ctl.borrow_mut().open_tab_menu(tab, 10.0, 10.0);
    picks_row(f, label);
}

/// `tab`'s "End session" is greyed with `why`. A pick that comes all the same (the menu opened before the box changed)
/// goes to the runner, whose own checks hold.
fn end_greyed_yet_picked(f: &Fx, tab: &str, why: &str) {
    assert_eq!(manage_rows(f, tab)[2], r(END_TAB, why, true));
    f.ctl
        .borrow_mut()
        .session_pick(tab, crate::claude_sessions::Pick::EndTab);
}

/// Clicks the Flare mark and picks the row that starts with `label`.
fn pick_mark(f: &Fx, label: &str) {
    f.ctl.borrow_mut().mark_clicked();
    picks_row(f, label);
}

/// Lets the clock run `ms` and the controller's timer body take it.
pub(super) fn later(f: &Fx, ms: u64) {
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
    assert_eq!(rows[0].0, "New tab here", "the tab's own rows stay first");
    assert_eq!(rows.last().unwrap().0, "Close tab");
    assert_eq!(
        manage_rows(&f, &a)[..4],
        [
            r(MANAGE, "", false),
            r(COMPACT_TAB, "", false),
            r(END_TAB, "", false),
            r(FORK_TAB, "", false)
        ]
    );
    assert!(
        !rows
            .iter()
            .any(|(l, _, _)| l.contains("Claude") || l.contains(" all ")),
        "{rows:?}"
    );
    assert_eq!(
        manage_rows(&f, &c)[..4],
        [
            r(MANAGE, "", false),
            r(COMPACT_TAB, NO_SESSION, true),
            r(END_TAB, NO_SESSION, true),
            r(START_TAB, "", false)
        ]
    );
    // b has no prompt report yet and the poll never looked: Start is greyed.
    let b = id_of(&f, "C:\\b");
    assert_eq!(
        manage_rows(&f, &b)[3],
        r(START_TAB, crate::claude_sessions::NOT_READY, true)
    );
    assert_eq!(
        mark_menu(&f),
        [
            r(COMPACT_ALL, "1", false),
            r(END_ALL, "1", false),
            r(START_ALL, "1", false),
            r(RC_HEAD, "0 of 1", false),
            r(RC_ALL, "0 of 1 on", true),
            r("a", "Tab too narrow", true),
            r(SEARCH, "Ctrl+Shift+H", false),
            r(SETTINGS, "Ctrl+,", false),
        ]
    );
}

/// A tab's menu copies the Claude session it is in, or was in before Claude left; a plain shell and a Codex tab have no
/// such row.
#[test]
fn copy_session_id_copies_the_tabs_own_session() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\c", "C:\\x"]);
    let c = plain_shell(&f, "C:\\c");
    let x = polled_agent(&f, "C:\\x", DetectedAgent::Codex);
    let a = idle_claude(&f, "C:\\a");
    let has = |tab: &str| tab_menu(&f, tab).iter().any(|r| r.0 == COPY_SESSION);
    assert!(!has(&c), "a plain shell");
    assert!(!has(&x), "Codex");
    pick(&f, &a, COPY_SESSION);
    assert_eq!(f.log.borrow().clipboard, [SID]);
    assert!(!f.h.comp.get_menu_open());
    f.agent_exits(&a);
    f.say("C:\\a", "\x1b]0;\x07");
    prompt(&f, "C:\\a");
    f.pump_until("a free", |f| !f.ctl.borrow().hub.agent_here(&a));
    assert!(has(&a), "the last session stays known");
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
    assert_eq!(rows[3], r(RC_HEAD, NONE_RUNNING, true));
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
    assert_eq!(
        manage_rows(&f, &b)[3],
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
    end_greyed_yet_picked(&f, &a, BOX_IN_USE);
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "");
    assert!(f.ctl.borrow().claude_running().is_empty());
}

/// Issue #440: with a `!` typed in Claude's box, as recorded, End is greyed with the reason instead of doing nothing.
#[test]
fn a_shell_prompt_of_claude_says_why_it_is_not_ended() {
    let f = fx();
    f.ctl.borrow_mut().on_grid_dims(120, 40);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    let rule = "\u{2500}".repeat(40);
    f.say(
        "C:\\a",
        &format!("\x1b[2J\x1b[H{rule}\r\n!\u{a0}\r\n{rule}\r\n  ! for bash mode"),
    );
    f.pump_until("the shell prompt", |f| {
        f.ctl.borrow().claude_facts(&a).prompt_box.as_deref() == Some("!")
    });
    end_greyed_yet_picked(&f, &a, BOX_IN_USE);
    assert_eq!(mark_menu(&f)[1], r(END_ALL, BOX_IN_USE, true));
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "");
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
    end_greyed_yet_picked(&f, &a, NO_BOX);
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

/// `tab`'s status line reported its context (rule 1531): a number, or null (`None`).
fn context_report(f: &Fx, tab: &str, used: Option<f64>) {
    usage_report(f, tab, serde_json::json!({ "context": used }));
}

/// `tab` sent a `usage.report` with `params`.
pub(super) fn usage_report(f: &Fx, tab: &str, params: serde_json::Value) {
    ctl_call(
        f,
        crate::ctl_app::CtlOp::UsageReport {
            tab: tab.to_string(),
            report: crate::usage_feed::Report::default(),
            context: crate::usage_feed::ContextNews::from_params(&params),
            about: crate::usage_feed::AboutNews::from_params(&params),
        },
    )
    .expect("the report is taken");
}

/// `tab`'s menu as (label, hint, disabled, group) rows.
fn menu_full(f: &Fx, tab: &str) -> Vec<(String, String, bool, bool)> {
    f.ctl.borrow_mut().open_tab_menu(tab, 10.0, 10.0);
    let rows = f.h.comp.get_menu_rows();
    let out = (0..rows.row_count())
        .map(|i| {
            let r = rows.row_data(i).unwrap();
            (r.label.to_string(), r.hint.to_string(), r.disabled, r.group)
        })
        .collect();
    f.ctl.borrow_mut().close_menu();
    out
}

/// `tab`'s "Compact session" row in its "Manage session" flyout (rule 1720): (hint, greyed).
fn compact_of(f: &Fx, tab: &str) -> Option<(String, bool)> {
    let rows = menu_full(f, tab);
    let i = rows.iter().position(|r| r.0 == COMPACT_TAB)?;
    Some((rows[i].1.clone(), rows[i].2))
}

/// A window whose shells can fork (a pwsh with its startup command, and cmd) and start with Flare's hooks.
fn fork_fx() -> Fx {
    let cmd = ShellDef {
        id: "cmd".into(),
        name: "Command Prompt".into(),
        exe: "cmd.exe".into(),
        args: Vec::new(),
    };
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh(), cmd]),
        plugin_dir: Some("C:\\plugin".into()),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f
}

fn has_fork(f: &Fx, tab: &str) -> bool {
    tab_menu(f, tab).iter().any(|r| r.0 == FORK_TAB)
}

/// Picks "Fork session" in `tab`'s menu: the new tab, once its shell started in `cwd` as the `nth` there.
fn fork(f: &Fx, tab: &str, cwd: &str, nth: usize) -> (String, Arc<flare_term::fake::FakeState>) {
    let before = f.ids();
    pick(f, tab, FORK_TAB);
    f.pump_until("the fork's shell", |f| f.made_with(cwd).len() > nth);
    let ids = f.ids();
    assert_eq!(ids.len(), before.len() + 1);
    assert_eq!(ids[..before.len()], before[..], "at the end of the strip");
    (ids[before.len()].clone(), f.made_with(cwd)[nth].clone())
}

/// "Fork session" opens a new tab in front, in the same folder, whose Claude starts as a copy of the session. Nothing is
/// typed in either tab, and the first keeps its session.
#[test]
fn fork_opens_a_copy_in_a_new_tab_and_leaves_the_first_alone() {
    let f = fork_fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    let a = idle_claude(&f, "C:\\a");
    working(&f, "C:\\a");
    let (new, shell) = fork(&f, &a, "C:\\a", 1);
    assert_eq!(f.cwds().last().map(String::as_str), Some("C:\\a"));
    assert_eq!(f.ctl.borrow().front_id().as_deref(), Some(new.as_str()));
    assert_eq!(env_var(&shell, "FLARE_RESUME_ID").as_deref(), Some(SID));
    let line = shell.spec().args.join(" ");
    assert!(line.contains("claude --resume $r --fork-session"), "{line}");
    assert!(!line.contains(SID), "{line}");
    f.pump();
    f.ctl.borrow_mut().sync_model_agents();
    {
        let c = f.ctl.borrow();
        assert_eq!(c.model().agent_kind(&new), Some(AgentKind::Claude));
        assert_eq!(c.model().session(&new), Some("new"), "never the first's id");
        assert_eq!(c.hub.claude_session(&new), None);
        assert_eq!(c.model().session(&a), Some(SID));
        assert_eq!(c.hub.claude_session(&a), Some(SID));
    }
    f.drain_writes();
    assert!(shell.written().is_empty(), "nothing typed in the new tab");
    assert_eq!(written(&f, "C:\\a"), "", "nor in the first");
    assert!(!f.made_with("C:\\a")[0].killed());
    assert!(!has_fork(&f, &new), "not named yet");
}

/// A fork saves the session its own hooks name, so a restart never opens one session in two tabs.
#[test]
fn a_fork_is_saved_under_its_own_id_once_named() {
    let f = fork_fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    let (new, shell) = fork(&f, &a, "C:\\a", 1);
    shell.feed(TITLE_IDLE.as_bytes());
    shell.feed(osc_session(SESSION_B).as_bytes());
    f.tick_until("the fork's own session", |f| {
        f.ctl.borrow().model().session(&new) == Some(SESSION_B)
    });
    let c = f.ctl.borrow();
    assert_eq!(c.model().session(&a), Some(SID));
    let saved = c.model().saved();
    let first = |t: &&SavedTab| t.session.as_deref() == Some(SID);
    assert_eq!(saved.tabs.iter().filter(first).count(), 1);
}

/// A fork starts where the session started (Claude keeps the conversation under that folder), in the first tab's kind of
/// shell and under its accounts, not the default shell or the account in use now.
#[test]
fn a_fork_starts_in_the_sessions_start_folder_with_the_tabs_accounts_and_shell() {
    let f = fork_fx();
    with_accounts(&f);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.prefs.set("flare.term.shell", "cmd");
    f.open_tabs(&["C:\\a"]);
    f.prefs.set("flare.term.shell", "pwsh");
    f.ctl
        .borrow_mut()
        .quick_account_picked(crate::accounts::DEFAULT_ID);
    let a = idle_claude(&f, "C:\\a");
    f.ctl
        .borrow_mut()
        .hub_mut()
        .set_agent_folder(&a, "C:\\start");
    let (new, shell) = fork(&f, &a, "C:\\start", 0);
    assert_eq!(shell.spec().exe, "cmd.exe");
    assert!(env_var(&shell, "CLAUDE_CONFIG_DIR").is_some_and(|v| v.ends_with("3fa9c2d1")));
    assert_eq!(
        f.ctl.borrow().model().accounts_of(&new),
        [("claude".to_string(), "3fa9c2d1".to_string())]
    );
    let line = shell.spec().args.join(" ");
    assert!(
        line.contains("--fork-session --allow-account-switch"),
        "{line}"
    );
    assert_eq!(written(&f, "C:\\a"), "");
    crate::accounts::set_active_dir("claude", None);
}

/// No row until the session Claude is in now is known: not before its hooks name it, and never for the conversation an
/// earlier Claude had in the tab.
#[test]
fn no_fork_row_until_the_session_is_named() {
    let f = fork_fx();
    f.open_tabs(&["C:\\a"]);
    let a = f.claude_in("C:\\a");
    boxed(&f, "C:\\a", "");
    assert!(!has_fork(&f, &a), "not named yet");
    f.say(
        "C:\\a",
        &format!("\x1b]777;flare-agent;state=done;session={SID}\x07"),
    );
    f.pump_until("the session", |f| {
        f.ctl.borrow().hub.claude_session(&a) == Some(SID)
    });
    assert!(has_fork(&f, &a));
    claude_leaves(&f, &a, "C:\\a");
    assert!(!has_fork(&f, &a), "no Claude");
    f.claude_in("C:\\a");
    boxed(&f, "C:\\a", "");
    assert_eq!(f.ctl.borrow().hub.last_claude_session(&a), Some(SID));
    assert!(!has_fork(&f, &a), "a new Claude, its session not named");
}

/// The Claude in `cwd` ends by itself: its title goes and the shell shows its prompt.
fn claude_leaves(f: &Fx, tab: &str, cwd: &str) {
    f.agent_exits(tab);
    f.say(cwd, "\x1b]0;\x07");
    prompt(f, cwd);
    f.pump_until("claude gone", |f| !f.ctl.borrow().hub.agent_here(tab));
}

/// The row is looked at again when picked: a Claude that left while the menu was up is not forked.
#[test]
fn a_fork_row_picked_after_claude_left_opens_nothing() {
    let f = fork_fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    f.ctl.borrow_mut().open_tab_menu(&a, 10.0, 10.0);
    let before = f.ids();
    claude_leaves(&f, &a, "C:\\a");
    picks_row(&f, FORK_TAB);
    f.pump();
    assert_eq!(f.ids(), before);
    assert_eq!(written(&f, "C:\\a"), "");
}

/// Rule 1531 on rule 1720's flyout: a Claude tab's "Compact session" shows its own context as the hint, none while not
/// known, and a null report (just after a compact) forgets it; another tab's report never shows there; a plain shell and
/// an agent Flare cannot read get the row greyed with their reason; the tab menu has no "Compact all" (it is the mark's).
#[test]
fn compact_shows_the_tabs_own_context() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b", "C:\\c", "C:\\d"]);
    let a = idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    let c = plain_shell(&f, "C:\\c");
    let d = polled_agent(&f, "C:\\d", DetectedAgent::Other);
    assert_eq!(
        compact_of(&f, &a),
        Some((String::new(), false)),
        "not known yet"
    );
    context_report(&f, &a, Some(62.4));
    context_report(&f, &d, Some(10.0));
    assert_eq!(compact_of(&f, &a), Some(("62%".to_string(), false)));
    assert_eq!(
        compact_of(&f, &b),
        Some((String::new(), false)),
        "a's is a's own"
    );
    assert_eq!(
        compact_of(&f, &c),
        Some((NO_SESSION.to_string(), true)),
        "a plain shell: greyed"
    );
    assert_eq!(
        compact_of(&f, &d),
        Some(("Not for this agent".to_string(), true)),
        "Flare cannot read its box"
    );
    assert!(
        !menu_full(&f, &a)
            .iter()
            .any(|r| r.0.starts_with("Compact all")),
        "no Compact all"
    );
    context_report(&f, &a, None);
    assert_eq!(
        compact_of(&f, &a),
        Some((String::new(), false)),
        "null forgets"
    );
}

/// Rule 1531: picking Compact session types "/compact" in that tab only, its Enter only once the box reads "/compact",
/// and the kept percent is forgotten; while Claude works the row says "After this turn".
#[test]
fn compact_types_in_its_tab_only_and_forgets_the_percent() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    let a = idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    context_report(&f, &a, Some(96.0));
    pick(&f, &a, COMPACT_TAB);
    f.pump_until("/compact", |f| written(f, "C:\\a") == "/compact");
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/compact", "no Enter before the echo");
    boxed(&f, "C:\\a", "/compact");
    later(&f, 0);
    f.pump_until("the Enter", |f| written(f, "C:\\a") == "/compact\r");
    assert_eq!(written(&f, "C:\\b"), "", "the other tab gets nothing");
    assert!(f.ctl.borrow().claude_running().is_empty(), "done at once");
    assert_eq!(f.ctl.borrow().usage.context_of(&a), None, "no stale 96%");
    // Working: the row says the compact waits for the turn (rule 1722 queues it).
    working(&f, "C:\\b");
    assert_eq!(compact_of(&f, &b), Some((AFTER_TURN.to_string(), false)));
    rests(&f, "C:\\b");
    assert_eq!(compact_of(&f, &b), Some((String::new(), false)));
}

/// Rule 1531 (review): the percent is the session's: when Claude leaves the tab it is forgotten, so a later Claude
/// there shows none until its own status line reports.
#[test]
fn compact_forgets_the_context_when_claude_leaves() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    context_report(&f, &a, Some(88.0));
    assert_eq!(f.ctl.borrow().usage.context_of(&a), Some(88));
    f.agent_exits(&a);
    f.say("C:\\a", "\x1b]0;\x07");
    prompt(&f, "C:\\a");
    f.pump_until("a free", |f| !f.ctl.borrow().hub.agent_here(&a));
    f.pump_until("forgotten", |f| {
        f.ctl.borrow().usage.context_of(&a).is_none()
    });
}

/// Rule 1819: with the Context bar as the second line, a tab's own percent is on its row at once, with nothing else
/// asking for a refresh; it goes when it is forgotten: a null report, a compact, Claude leaving. Another account in use
/// keeps it: the plugin sends a percent again only once it moves (rule 1580).
#[test]
fn the_context_bar_follows_the_tabs_own_context_at_once() {
    use flare_settings::tab_line::{TabLine, set_tab_line};
    let f = fx_with_prefs(Opts::default(), |p| {
        set_sidebar_mode_stored(p, SidebarMode::Open);
        set_tab_line(p, TabLine::Context);
    });
    f.open_tabs(&["C:\\a", "C:\\b"]);
    let a = idle_claude(&f, "C:\\a");
    idle_claude(&f, "C:\\b");
    f.pump();
    let line = |i: usize| (f.row(i).line_kind, f.row(i).line_pct);
    let (path, bar) = ((0, 0), |pct: i32| (2, pct));
    assert_eq!(line(0), path, "not known yet");
    context_report(&f, &a, Some(62.4));
    assert_eq!(line(0), bar(62));
    assert_eq!(line(1), path, "a's is a's own");
    context_report(&f, &a, None);
    assert_eq!(line(0), path, "null forgets");
    // A compact: the old percent goes with its Enter.
    context_report(&f, &a, Some(96.0));
    pick(&f, &a, COMPACT_TAB);
    f.pump_until("/compact", |f| written(f, "C:\\a") == "/compact");
    boxed(&f, "C:\\a", "/compact");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("the Enter", |f| written(f, "C:\\a") == "/compact\r");
    assert_eq!(line(0), path, "after the compact");
    // Another account in use: the session, and so its context, is the same.
    context_report(&f, &a, Some(20.0));
    assert_eq!(line(0), bar(20));
    f.ctl.borrow_mut().account_switched("claude");
    f.pump();
    assert_eq!(line(0), bar(20), "after the account");
    // Claude leaves.
    context_report(&f, &a, Some(88.0));
    f.agent_exits(&a);
    f.say("C:\\a", "\x1b]0;\x07");
    prompt(&f, "C:\\a");
    f.pump_until("the path again", |_| line(0) == path);
    // Not chosen: the percent is kept for the menu only.
    set_tab_line(&f.prefs, TabLine::Path);
    f.pump();
    context_report(&f, &id_of(&f, "C:\\b"), Some(50.0));
    assert_eq!(line(1), path);
    // Chosen again: the kept percent shows with no new report.
    set_tab_line(&f.prefs, TabLine::Context);
    f.pump();
    assert_eq!(line(1), bar(50));
}

/// Rule 1820: with Model or Effort as the second line, a tab's own Claude's is on its row at once, with nothing else
/// asking for a refresh. A compact, another session (a /clear) and another account keep them, for nothing sends them
/// again until they move; a null effort and Claude leaving bring the path back.
#[test]
fn the_model_and_effort_follow_the_tabs_own_claude_at_once() {
    use flare_settings::tab_line::{TabLine, set_tab_line};
    let f = fx_with_prefs(Opts::default(), |p| {
        set_sidebar_mode_stored(p, SidebarMode::Open);
        set_tab_line(p, TabLine::Model);
    });
    f.open_tabs(&["C:\\a", "C:\\b"]);
    let a = idle_claude(&f, "C:\\a");
    idle_claude(&f, "C:\\b");
    f.pump();
    let line = |i: usize| (f.row(i).line_kind, f.row(i).line.to_string());
    let path = (0, String::new());
    let text = |s: &str| (1, s.to_string());
    let says = |model: &str, effort: Option<&str>| {
        usage_report(
            &f,
            &a,
            serde_json::json!({"model": model, "effort": effort}),
        );
    };
    assert_eq!(line(0), path, "not known yet");
    says("Opus 5.6", Some("high"));
    assert_eq!(line(0), text("Opus 5.6"));
    assert_eq!(line(1), path, "a's is a's own");
    says("Sonnet 5.6", Some("high"));
    assert_eq!(line(0), text("Sonnet 5.6"));
    context_report(&f, &a, None);
    f.ctl.borrow_mut().account_switched("claude");
    let next = "11111111-2222-4333-8444-555555555555";
    f.say(
        "C:\\a",
        &format!("\x1b]777;flare-agent;state=done;session={next}\x07"),
    );
    f.pump_until("the new session", |f| {
        f.ctl.borrow().hub.claude_session(&a) == Some(next)
    });
    assert_eq!(line(0), text("Sonnet 5.6"), "still that Claude's");
    set_tab_line(&f.prefs, TabLine::Effort);
    f.pump();
    assert_eq!(line(0), text("High effort"), "the kept one, no new report");
    says("Sonnet 5.6", Some("low"));
    assert_eq!(line(0), text("Low effort"));
    says("Sonnet 4.5", None);
    assert_eq!(line(0), path, "a model without effort");
    says("Opus 5.6", Some("max"));
    assert_eq!(line(0), text("Max effort"));
    f.agent_exits(&a);
    f.say("C:\\a", "\x1b]0;\x07");
    prompt(&f, "C:\\a");
    f.pump_until("the path again", |_| line(0) == path);
    // Forgotten, not only not drawn: another Claude in the same tab starts with the path.
    idle_claude(&f, "C:\\a");
    f.pump();
    assert_eq!(line(0), path, "a new Claude's is not known yet");
    says("Opus 5.6", Some("low"));
    assert_eq!(line(0), text("Low effort"));
    f.ctl.borrow_mut().close_now(&a);
    assert_eq!(f.ctl.borrow().usage.about_of(&a), None, "closed");
}

/// The accounts of the sample (Claude: the default, `3fa9c2d1` signed in, `5be0a7c4` with no login), read at start
/// through the window's own queue.
pub(super) fn with_accounts(f: &Fx) -> std::sync::Arc<crate::accounts::FakeIo> {
    let io = std::sync::Arc::new(crate::accounts::FakeIo::sample(std::path::PathBuf::from(
        "prof",
    )));
    io.set_no_login("claude", "5be0a7c4");
    let post: Post = {
        let q = f.q.clone();
        Arc::new(move |m| q.lock().unwrap().push_back(m))
    };
    let hub = Rc::new(RefCell::new(crate::accounts_page::AccountsHub::new(
        io.clone(),
        post,
    )));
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

pub(super) fn env_var(m: &flare_term::fake::FakeState, key: &str) -> Option<String> {
    m.spec()
        .env
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.clone())
}

/// Rule 1544: a switch in the quick view moves an idle Claude tab: "/exit" the safe way, then a new shell in the same
/// tab under the new account resuming the same session with `--allow-account-switch`; the tab stays and `tabs.json`
/// keeps its new account. A busy tab is never touched until it rests.
#[test]
fn a_switch_moves_each_claude_tab_once_it_rests() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    with_accounts(&f);
    f.open_tabs(&["C:\\a", "C:\\b", "C:\\c"]);
    let a = idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    let c = plain_shell(&f, "C:\\c");
    working(&f, "C:\\b");
    assert_eq!(f.ctl.borrow().quick_ai(), AgentKind::Claude);
    let says = serde_json::json!({"model": "Opus 5.6", "effort": "high"});
    usage_report(&f, &a, says);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
    boxed(&f, "C:\\a", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("a's Enter", |f| written(f, "C:\\a") == "/exit\r");
    prompt(&f, "C:\\a");
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    let old = &f.made_with("C:\\a")[0];
    assert!(old.killed(), "the old shell ended");
    let new = &f.made_with("C:\\a")[1];
    // The new Claude may run another model (rule 1820): the row waits for its first prompt.
    assert_eq!(f.ctl.borrow().usage.about_of(&a), None);
    assert!(
        env_var(new, "CLAUDE_CONFIG_DIR").is_some_and(|v| v.ends_with("3fa9c2d1")),
        "the new account"
    );
    assert_eq!(env_var(new, "FLARE_RESUME_ID").as_deref(), Some(SID));
    let line = new.spec().args.join(" ");
    assert!(line.contains("--allow-account-switch"), "{line}");
    assert!(new.written().is_empty(), "nothing typed into the new shell");
    assert_eq!(
        f.ctl.borrow().model().accounts_of(&a),
        [("claude".to_string(), "3fa9c2d1".to_string())]
    );
    // tabs.json on disk keeps it (the save runs on a worker), so a restart brings the tab back under the new account.
    f.ctl.borrow_mut().refresh();
    let i = f.cwds().iter().position(|c| c == "C:\\a").unwrap();
    let want = vec![("claude".to_string(), "3fa9c2d1".to_string())];
    f.pump_until("tabs.json", |f| {
        std::fs::read_to_string(f.dir.path().join("tabs.json")) // sync-ok: test code only
            .ok()
            .map(|raw| flare_tabs::restore::parse_tabs(&raw))
            .is_some_and(|saved| saved.tabs.get(i).is_some_and(|t| t.accounts == want))
    });
    // The busy tab and the plain shell were not touched.
    assert_eq!(written(&f, "C:\\b"), "");
    assert_eq!(written(&f, "C:\\c"), "");
    assert_eq!(f.made_with("C:\\c").len(), 1);
    later(&f, 60_000);
    assert_eq!(written(&f, "C:\\b"), "", "nothing while it works");
    rests(&f, "C:\\b");
    f.pump_until("b's exit", |f| written(f, "C:\\b") == "/exit");
    let ids = f.ids();
    let at = |id: &String| ids.iter().position(|x| x == id);
    assert!(
        at(&a) < at(&b) && at(&b) < at(&c) && at(&a).is_some(),
        "no tab closed or moved in the sidebar: {ids:?}"
    );
}

/// Rule 1545: once "/exit" and its Enter went to Claude, a shell slow to come back still gets the new account's
/// resume when its prompt shows; and an End the person picks stands (nothing starts again after it).
#[test]
fn a_slow_exit_still_moves_and_an_end_stands() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    with_accounts(&f);
    f.open_tabs(&["C:\\a", "C:\\b"]);
    idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    working(&f, "C:\\b");
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
    boxed(&f, "C:\\a", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("a's Enter", |f| written(f, "C:\\a") == "/exit\r");
    later(&f, crate::claude_sessions::LEAVE_WAIT_MS + 1);
    assert_eq!(
        f.made_with("C:\\a").len(),
        1,
        "not before the shell is back"
    );
    prompt(&f, "C:\\a");
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    let new = &f.made_with("C:\\a")[1];
    assert_eq!(env_var(new, "FLARE_RESUME_ID").as_deref(), Some(SID));
    // b waits for its turn to end; the person ends it from the menu meanwhile: it ends, and is not started again.
    pick(&f, &b, END_TAB);
    assert!(f.h.comp.get_dialog_open(), "b is busy: the question");
    f.h.comp.invoke_dialog_alt();
    rests(&f, "C:\\b");
    f.pump_until("b's exit", |f| written(f, "C:\\b") == "/exit");
    boxed(&f, "C:\\b", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("b's Enter", |f| written(f, "C:\\b") == "/exit\r");
    prompt(&f, "C:\\b");
    later(&f, 1000);
    assert_eq!(f.made_with("C:\\b").len(), 1, "the End stands");
}

/// Rule 1544: switching back to the account a waiting tab has cancels its move; a draft in the box holds it back.
#[test]
fn back_cancels_and_a_draft_holds_the_move() {
    let f = fx();
    with_accounts(&f);
    f.open_tabs(&["C:\\a", "C:\\b"]);
    idle_claude(&f, "C:\\a");
    idle_claude(&f, "C:\\b");
    working(&f, "C:\\a");
    boxed(&f, "C:\\b", "half a thought");
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\b"), "", "a draft is never joined by /exit");
    f.ctl
        .borrow_mut()
        .quick_account_picked(crate::accounts::DEFAULT_ID);
    rests(&f, "C:\\a");
    boxed(&f, "C:\\b", "");
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "", "back to its own account: no move");
    assert_eq!(written(&f, "C:\\b"), "");
    assert_eq!(f.sp.made().len(), 2);
}

/// Rule 1544: an account with no login takes the switch, and no tab moves to it.
#[test]
fn no_tab_moves_to_an_account_with_no_login() {
    let f = fx();
    with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    f.ctl.borrow_mut().quick_account_picked("5be0a7c4");
    f.pump();
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "");
    assert_eq!(
        f.ctl
            .borrow()
            .accounts_hub()
            .map(|h| h.borrow().store().active_id("claude").to_string())
            .as_deref(),
        Some("5be0a7c4"),
        "the switch itself works"
    );
}

/// Rule 1544: a tab whose Claude ended and a new one started that has not named its session yet is not moved: the
/// move never resumes the conversation the tab had before.
#[test]
fn a_new_claude_is_never_moved_onto_the_tabs_old_conversation() {
    let f = fx();
    with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    f.agent_exits(&a);
    f.say("C:\\a", "\x1b]0;\x07");
    prompt(&f, "C:\\a");
    f.pump_until("a free", |f| !f.ctl.borrow().hub.agent_here(&a));
    f.claude_in("C:\\a");
    boxed(&f, "C:\\a", "");
    assert_eq!(f.ctl.borrow().hub.last_claude_session(&a), Some(SID));
    assert_eq!(f.ctl.borrow().hub.claude_session(&a), None);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "");
}

/// Claude of a named session draws its empty box: the session's name in the top rule (recorded, rule 1582).
fn named_box(f: &Fx, cwd: &str) {
    let id = id_of(f, cwd);
    let rule = "\u{2500}".repeat(40);
    f.say(
        cwd,
        &format!(
            "\x1b[2J\x1b[H{} fix login \u{2500}\r\n\u{276f}\u{a0}\r\n{rule}\r\n  named",
            "\u{2500}".repeat(28)
        ),
    );
    f.pump_until("the named box", |f| {
        let c = f.ctl.borrow();
        let h = c.handle_of(&id).expect("a handle");
        h.typed_tail(1) == ["  named"]
    });
}

/// Rule 1582: a Claude whose session has a name moves as any other, and "End Claude session" ends it.
#[test]
fn a_named_session_moves_and_ends() {
    let f = fx();
    with_accounts(&f);
    f.open_tabs(&["C:\\a", "C:\\b"]);
    idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    named_box(&f, "C:\\a");
    named_box(&f, "C:\\b");
    pick(&f, &b, END_TAB);
    f.pump_until("b's exit", |f| written(f, "C:\\b") == "/exit");
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
}

/// Claude's account dialog drawn at the bottom of the screen, then `below` under it.
fn account_dialog(f: &Fx, cwd: &str, below: &str) {
    let id = id_of(f, cwd);
    let rows = [
        "",
        "",
        "  This session belongs to another account",
        "  Started as    old@example.com",
        "",
        "  \u{276f} Exit Claude Code",
        "    Continue this session as new@example.com",
        "",
        "  enter to confirm \u{b7} n to exit",
        below,
    ];
    f.say(cwd, &rows.join("\r\n"));
    let last = if below.is_empty() { "n to exit" } else { below };
    f.pump_until("the dialog", |f| {
        let c = f.ctl.borrow();
        let h = c.handle_of(&id).expect("a handle");
        h.screen_tail(1)[0].ends_with(last)
    });
}

/// Rule 1623: an account switch leaves Claude's account dialog with one `n`, though an old prompt box is still on the
/// screen above it.
#[test]
fn a_switch_leaves_the_account_dialog_under_an_old_prompt_box() {
    let f = fx();
    with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    account_dialog(&f, "C:\\a", "");
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("a key", |f| !written(f, "C:\\a").is_empty());
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "n");
}

/// Rule 1623: the dialog's words quoted in a conversation, on a screen with no prompt box (the transcript view), get no
/// key.
#[test]
fn a_switch_types_nothing_where_the_account_dialog_is_only_quoted() {
    let f = fx();
    with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    f.say("C:\\a", "\x1b[2J\x1b[3J\x1b[H");
    account_dialog(&f, "C:\\a", "  Showing detailed transcript");
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "");
}

/// Rule 1583: a tab that moved once, untouched since (its new Claude resumed by itself, nothing typed), moves again: the
/// old shell's prompt never counts as the new shell's.
#[test]
fn a_moved_tab_moves_again_with_no_key_typed_in_it() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
    boxed(&f, "C:\\a", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("a's Enter", |f| written(f, "C:\\a") == "/exit\r");
    prompt(&f, "C:\\a");
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    // The resumed Claude draws its empty box in the new shell; nobody types.
    let rule = "\u{2500}".repeat(40);
    let new = f.made_with("C:\\a")[1].clone();
    new.feed(
        format!(
            "\x1b]0;\u{2733} Claude Code\x07\r\n{rule}\r\n\u{276f} \r\n{rule}\r\n  auto mode on"
        )
        .as_bytes(),
    );
    f.ctl
        .borrow()
        .hub
        .queue_poll_answer(&a, true, Some(flare_agent::kinds::DetectedAgent::Claude));
    f.pump_until("claude again", |f| {
        let t = f.ctl.borrow().claude_facts(&a);
        t.claude && !t.busy && t.prompt_box.as_deref() == Some("")
    });
    f.ctl
        .borrow_mut()
        .quick_account_picked(crate::accounts::DEFAULT_ID);
    f.pump_until("the second exit", |_| new.written() == b"/exit");
}

/// Rules 1586 and 1587: "Add account" opens the sign-in tab; once its sign-in ended the account shows its email and
/// plan, is in use, and the open Claude tabs move to it. Before that nothing switches.
#[test]
fn an_added_account_is_in_use_once_its_sign_in_ends() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    let io = with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    let before = f.ids();
    f.ctl.borrow_mut().quick_account_add();
    f.pump_until("the sign-in tab", |f| f.ids().len() == before.len() + 1);
    let at = f
        .ids()
        .iter()
        .position(|t| !before.contains(t))
        .expect("the sign-in tab");
    let home = f.cwds()[at].clone();
    f.wait_made(&home);
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    let active = || hub.borrow().store().active_id("claude").to_string();
    let new = hub.borrow().store().claude.adding[0].clone();
    later(&f, 1000);
    assert!(hub.borrow().info().rows.iter().all(|r| r.id != new));
    assert_eq!(active(), crate::accounts::DEFAULT_ID, "still signing in");
    io.set_read("claude", &new, "new@example.com", "Max 5x");
    io.set_status("claude", &new, crate::accounts::Status::SignedIn);
    prompt(&f, &home);
    f.pump_until("the switch", |_| active() == new);
    let info = hub.borrow().info();
    let row = info.rows.iter().find(|r| r.id == new).expect("its row");
    assert_eq!(
        (row.email.as_str(), row.plan.as_str()),
        ("new@example.com", "Max 5x")
    );
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
    crate::accounts::set_active_dir("claude", None);
}

/// Rules 1586 and 1617: the sign-in tab closed with no login: the account was read, the one in use stays, and the new one
/// goes with its folder. It never gave a resume the leave to cross accounts.
#[test]
fn a_closed_sign_in_tab_with_no_login_leaves_nothing() {
    let f = fx();
    f.start_restore_and_wait();
    let io = with_accounts(&f);
    let quick = |f: &Fx| {
        f.ctl.borrow_mut().refresh();
        f.h.comp.get_quick_account_lines().row_count()
    };
    let lines = quick(&f);
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    let before = f.ids();
    f.ctl.borrow_mut().quick_account_add();
    f.pump_until("the sign-in tab", |f| f.ids().len() == before.len() + 1);
    let tab = f.ids().into_iter().find(|t| !before.contains(t)).unwrap();
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    let new = hub.borrow().store().claude.adding[0].clone();
    assert_eq!(quick(&f), lines, "not in the quick view's menu");
    later(&f, 1000);
    let discard = format!("discard claude {new} No");
    assert!(!io.calls().contains(&discard), "its tab is open");
    f.ctl.borrow_mut().close_now(&tab);
    f.pump_until("the last read", |_| !hub.borrow().signing_in());
    assert!(io.calls().contains(&format!("read claude {new}")));
    f.pump_until("the account to go", |f| {
        f.ctl.borrow_mut().host_wake();
        !hub.borrow().store().claude.knows(&new)
    });
    assert!(io.calls().contains(&discard));
    assert!(!hub.borrow().store().claude.crossed);
    assert_eq!(
        hub.borrow().store().active_id("claude"),
        crate::accounts::DEFAULT_ID
    );
    assert_eq!(written(&f, "C:\\a"), "");
}

/// Removes a Claude account as the Settings page does, and takes the answer in.
pub(super) fn remove_account(f: &Fx, id: &str) {
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    let e = hub.borrow_mut().remove("claude", id);
    f.ctl.borrow_mut().accounts_effect(e);
    f.pump_until("the removal", |_| {
        hub.borrow().store().claude.find(id).is_none()
    });
}

/// The Claude in `cwd` answers "/exit": its Enter, then the shell's prompt.
pub(super) fn leaves(f: &Fx, cwd: &str) {
    f.pump_until("the exit", |f| written(f, cwd) == "/exit");
    boxed(f, cwd, "/exit");
    later(f, ENTER_AFTER_MS);
    f.pump_until("the Enter", |f| written(f, cwd) == "/exit\r");
    prompt(f, cwd);
}

/// Rules 1600 and 1601: the default account in use is removed: the open Claude tab moves to the next account with the
/// leave to cross accounts, and new tabs open under that account.
#[test]
fn removing_the_default_in_use_moves_its_tabs_to_the_next_account() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    let io = with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    let now = crate::usage_feed::unix_now();
    let left = serde_json::json!({"weekly": {"used": 99, "resets_at": now + 86400}});
    let left = crate::usage_feed::Report::from_params(&left, now);
    assert!(f.ctl.borrow_mut().usage.report(left, now));
    remove_account(&f, crate::accounts::DEFAULT_ID);
    assert!(io.calls().contains(&"sign-out claude".to_string()));
    leaves(&f, "C:\\a");
    assert_eq!(
        f.ctl.borrow().usage.limits_at(),
        None,
        "the removed account's numbers are gone"
    );
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    let new = &f.made_with("C:\\a")[1];
    assert!(env_var(new, "CLAUDE_CONFIG_DIR").is_some_and(|v| v.ends_with("3fa9c2d1")));
    assert!(new.spec().args.join(" ").contains("--allow-account-switch"));
    f.open_tabs(&["C:\\n"]);
    let n = &f.made_with("C:\\n")[0];
    assert!(env_var(n, "CLAUDE_CONFIG_DIR").is_some_and(|v| v.ends_with("3fa9c2d1")));
    crate::accounts::set_active_dir("claude", None);
}

/// Rules 1601 and 1602: the last account is removed too: its tab leaves it, its folder goes only after that, the quick
/// view says "No account", and a new tab still opens, with no account variable.
#[test]
fn removing_the_last_account_leaves_a_working_window() {
    let f = fx_with_prefs(
        Opts {
            shells: Some(vec![resume_pwsh()]),
            ..Opts::default()
        },
        |p| set_sidebar_mode_stored(p, SidebarMode::Open),
    );
    f.start_restore_and_wait();
    let io = with_accounts(&f);
    remove_account(&f, "5be0a7c4");
    remove_account(&f, crate::accounts::DEFAULT_ID);
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    working(&f, "C:\\a");
    remove_account(&f, "3fa9c2d1");
    let gone = || io.calls().contains(&"remove claude 3fa9c2d1".to_string());
    later(&f, 1000);
    assert!(!gone(), "its Claude still runs");
    rests(&f, "C:\\a");
    leaves(&f, "C:\\a");
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    let new = &f.made_with("C:\\a")[1];
    assert_eq!(env_var(new, "CLAUDE_CONFIG_DIR"), None);
    f.open_tabs(&["C:\\n"]);
    assert_eq!(env_var(&f.made_with("C:\\n")[0], "CLAUDE_CONFIG_DIR"), None);
    f.ctl.borrow_mut().refresh();
    let row = f.h.comp.get_quick_account();
    assert!(row.none);
    assert_eq!(
        (row.email.as_str(), row.plan.as_str()),
        ("No account", "Add account")
    );
    crate::accounts::set_active_dir("claude", None);
}

/// Rule 1602: a tab on a removed account that was not in use moves to the one in use, and only then the folder goes.
#[test]
fn a_tab_on_a_removed_account_not_in_use_moves_to_the_one_in_use() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    let io = with_accounts(&f);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    working(&f, "C:\\a");
    f.ctl
        .borrow_mut()
        .quick_account_picked(crate::accounts::DEFAULT_ID);
    remove_account(&f, "3fa9c2d1");
    let gone = || io.calls().contains(&"remove claude 3fa9c2d1".to_string());
    later(&f, 1000);
    assert!(!gone(), "its Claude still runs");
    rests(&f, "C:\\a");
    leaves(&f, "C:\\a");
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    assert_eq!(env_var(&f.made_with("C:\\a")[1], "CLAUDE_CONFIG_DIR"), None);
    later(&f, 1000);
    f.pump_until("the folder", |_| gone());
    crate::accounts::set_active_dir("claude", None);
}

/// Rules 1604 and 1605: "/login" typed in a tab whose login works opens "Add account"; typed again it shows that tab
/// and adds nothing; with that tab still open, an account whose last turn failed on the login gets its own sign-in;
/// one stopped with Ctrl+C is opened again.
#[test]
fn a_typed_login_opens_one_sign_in_tab_for_each_account() {
    let f = fx();
    with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    let count = || hub.borrow().store().claude.list.len();
    let front = |f: &Fx| f.ctl.borrow().model.state.active_id.clone();
    let typed = |f: &Fx| {
        f.ctl.borrow_mut().model.pick(&a);
        let r = f.ctl.borrow_mut().tab_login(&a).expect("an answer");
        r["result"].as_str().unwrap().to_string()
    };
    let before = count();
    let tabs = f.ids().len();
    assert_eq!(typed(&f), "opening");
    f.pump_until("the sign-in tab", |f| f.ids().len() == tabs + 1);
    let added = || hub.borrow().store().claude.adding.len();
    assert_eq!((count(), added()), (before, 1));
    let adding = front(&f);
    assert_eq!(typed(&f), "opening");
    f.pump_until("the same tab in front", |f| front(f) == adding);
    assert_eq!((f.ids().len(), count(), added()), (tabs + 1, before, 1));
    // The add is left open, and the tab's own account stops working: it gets its own sign-in.
    f.say(
        "C:\\a",
        &format!("\x1b]777;flare-agent;state=failed;kind=authentication_failed;session={SID}\x07"),
    );
    f.pump_until("the failure", |f| {
        f.ctl.borrow().hub.failed_kind(&a) == Some("authentication_failed")
    });
    assert_eq!(typed(&f), "opening");
    f.pump_until("the renewal", |f| f.ids().len() == tabs + 2);
    assert_eq!((count(), added()), (before, 1), "nothing added");
    let renewal = front(&f).expect("its tab");
    assert_ne!(Some(&renewal), adding.as_ref());
    assert_eq!(
        f.ctl.borrow().tab_claude_account(&renewal),
        crate::accounts::DEFAULT_ID
    );
    assert_eq!(typed(&f), "open");
    assert_eq!(front(&f).as_ref(), Some(&renewal));
    // Stopped: its shell is at the prompt, so the next one is new. (Every shell in the home folder says so: the last one
    // made there may be a warm spare.)
    let at = f.ids().iter().position(|t| *t == renewal).unwrap();
    let home = f.cwds()[at].clone();
    let before = f.ctl.borrow().hub.prompts_seen(&renewal);
    f.pump_until("the prompt", |f| {
        // Said again each time: the tab's shell starts on a worker and may not be there yet.
        for shell in f.made_with(&home) {
            shell.feed(prompt_report(&home).as_bytes());
        }
        f.ctl.borrow().hub.prompts_seen(&renewal) > before
    });
    assert_eq!(typed(&f), "opening");
    f.pump_until("a new one", |f| f.ids().len() == tabs + 3);
}

/// Rule 1602: an account is removed while its tab holds a shell, so its folder and its links stay. A Claude started there
/// has its conversation in the shared store: it moves as any other, and only then the folder goes.
#[test]
fn a_claude_started_in_a_removed_accounts_shell_moves_with_its_conversation() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    let io = with_accounts(&f);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.open_tabs(&["C:\\a"]);
    f.ctl
        .borrow_mut()
        .quick_account_picked(crate::accounts::DEFAULT_ID);
    remove_account(&f, "3fa9c2d1");
    later(&f, 2000);
    let gone = || io.calls().contains(&"remove claude 3fa9c2d1".to_string());
    assert!(!gone(), "its shell still names the folder");
    idle_claude(&f, "C:\\a");
    leaves(&f, "C:\\a");
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    let new = &f.made_with("C:\\a")[1];
    assert_eq!(env_var(new, "CLAUDE_CONFIG_DIR"), None);
    assert_eq!(env_var(new, "FLARE_RESUME_ID").as_deref(), Some(SID));
    f.pump_until("the folder", |f| {
        f.ctl.borrow_mut().host_wake();
        gone()
    });
    crate::accounts::set_active_dir("claude", None);
}

/// Rule 1602: the folder went while a shell still named it (an older Flare, or deleted by hand). A Claude started there
/// later has its conversation in a folder no other account reads: it is never ended to resume it elsewhere, not by the
/// removal and not by a later switch.
#[test]
fn a_claude_started_in_a_deleted_accounts_shell_is_left_alone() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    let io = with_accounts(&f);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.open_tabs(&["C:\\a"]);
    f.ctl
        .borrow_mut()
        .quick_account_picked(crate::accounts::DEFAULT_ID);
    remove_account(&f, "3fa9c2d1");
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    hub.borrow_mut().drop_left(&|_, _| false);
    f.pump_until("the folder", |_| {
        hub.borrow().store().claude.leaving.is_empty()
    });
    assert!(io.calls().contains(&"remove claude 3fa9c2d1".to_string()));
    idle_claude(&f, "C:\\a");
    later(&f, 2000);
    f.ctl.borrow_mut().quick_account_picked("5be0a7c4");
    f.ctl
        .borrow_mut()
        .quick_account_picked(crate::accounts::DEFAULT_ID);
    later(&f, 2000);
    assert_eq!(written(&f, "C:\\a"), "");
    assert_eq!(f.made_with("C:\\a").len(), 1);
    crate::accounts::set_active_dir("claude", None);
}

/// Rule 1625: the settings are shared when a Claude ends, when a tab closes and when an account is picked, each time
/// once, and never only because time passes.
#[test]
fn a_claude_that_ends_has_its_settings_shared_once() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    let io = with_accounts(&f);
    let shared = || io.calls().iter().filter(|c| *c == "share settings").count();
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    // The workers of the start and of the new tab.
    f.pump_until("the first shares", |_| shared() >= 2);
    later(&f, 1000);
    let mut before = shared();
    later(&f, 60_000);
    assert_eq!(shared(), before, "time alone shares nothing");
    let tab = id_of(&f, "C:\\a");
    let kind = |f: &Fx| f.ctl.borrow().model.agent_kind(&tab);
    assert_eq!(kind(&f), Some(AgentKind::Claude));
    // Claude ended by itself: the process look finds it no more, its title goes and the shell is at its prompt.
    f.say("C:\\a", "\x1b]0;\x07");
    f.agent_exits(&tab);
    prompt(&f, "C:\\a");
    f.pump_until("the tab without its agent", |f| kind(f).is_none());
    f.pump_until("the share at the end", |_| shared() > before);
    later(&f, 1000);
    assert_eq!(shared(), before + 1);
    before = shared();
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("the share at a switch", |_| shared() > before);
    f.ctl
        .borrow_mut()
        .quick_account_picked(crate::accounts::DEFAULT_ID);
    f.pump_until("the share at a switch back", |_| shared() > before + 1);
    later(&f, 1000);
    before = shared();
    f.ctl.borrow_mut().close_now(&tab);
    f.pump_until("the share at a close", |f| {
        f.ctl.borrow_mut().tick();
        shared() > before
    });
    crate::accounts::set_active_dir("claude", None);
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
    assert_eq!(manage_rows(&f, &a)[1], r(COMPACT_TAB, AFTER_TURN, false));
    pick(&f, &a, COMPACT_TAB);
    assert!(!f.h.comp.get_dialog_open(), "no question: it waits");
    assert_eq!(manage_rows(&f, &a)[1], r(CANCEL_COMPACT, AFTER_TURN, false));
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
    assert_eq!(manage_rows(&f, &a)[1], r(COMPACT_TAB, "", false));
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

/// The poll finds `kind` in the tab of `cwd`.
fn polled_agent(f: &Fx, cwd: &str, kind: DetectedAgent) -> String {
    let id = id_of(f, cwd);
    f.ctl.borrow().hub.queue_poll_answer(&id, true, Some(kind));
    f.ctl.borrow_mut().host_wake();
    f.pump_until("the agent", |f| {
        f.ctl.borrow().hub.agent_kind(&id) == Some(kind)
    });
    id
}

/// The tab of `cwd` shows a recorded screen of Codex or agy (`agent_session.script`, 120x40), its own status reports
/// included. The recording asks the terminal questions, so what was `written` before this is not compared again: use
/// [`since`].
fn agent_draws(f: &Fx, cwd: &str, agent: &str, stage: &str) {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../flare-term/tests/fixtures/{agent}_box/{stage}.raw"
    ));
    let raw = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())); // sync-ok: test fixture
    // A clean terminal first: every recording starts with the program's start.
    f.made_with(cwd)[0].feed(b"\x1bc");
    f.made_with(cwd)[0].feed(&raw);
    let id = id_of(f, cwd);
    let at_work = stage == "session-working" || stage == "session-queue-escaped";
    let last = raw.len();
    f.pump_until("the recorded screen", |f| {
        let seen = f.made_with(cwd)[0].written().len();
        last > 0 && seen > 0 && f.ctl.borrow().hub.working(&id) == at_work
    });
    // The last row the recording leaves is there: all of it was read.
    let mut e = flare_term::emulator::Emulator::new(120, 40);
    e.feed(&raw);
    e.release_sync_if_due(std::time::Instant::now() + std::time::Duration::from_secs(5));
    let want: Vec<String> = screen_text(&e.prompt_screen());
    f.pump_until("all of the screen", |f| {
        let c = f.ctl.borrow();
        let h = c.handle_of(&id).expect("a handle");
        h.with_emu_quiet(|e| screen_text(&e.prompt_screen())) == want
    });
}

fn screen_text(s: &flare_term::prompt_keys::BoxScreen) -> Vec<String> {
    s.lines
        .iter()
        .map(|l| l.cells.iter().map(|c| c.c).collect())
        .collect()
}

/// What was typed into the shell of `cwd` after its first `mark` characters.
fn since(f: &Fx, cwd: &str, mark: usize) -> String {
    written(f, cwd)[mark..].to_string()
}

/// A Codex or agy tab at rest with an empty prompt, the grid as recorded.
fn agent_fx(cwds: &[&str]) -> Fx {
    let f = fx();
    f.ctl.borrow_mut().on_grid_dims(120, 40);
    f.open_tabs(cwds);
    f
}

const CODEX_AND_AGY: [(DetectedAgent, &str, &str); 2] = [
    (DetectedAgent::Codex, "codex", "C:\\x"),
    (DetectedAgent::Agy, "agy", "C:\\y"),
];

/// Rule 1813: Compact all and End all reach Codex and Antigravity as they reach Claude, on their recorded screens: the
/// word, the Enter once the box shows exactly it, and every tab stays. An agent Flare cannot read gets nothing.
#[test]
fn compact_all_and_end_all_reach_codex_and_agy() {
    let f = agent_fx(&["C:\\x", "C:\\y", "C:\\a", "C:\\o"]);
    for (kind, name, cwd) in CODEX_AND_AGY {
        polled_agent(&f, cwd, kind);
        agent_draws(&f, cwd, name, "session-escaped");
    }
    idle_claude(&f, "C:\\a");
    let o = polled_agent(&f, "C:\\o", DetectedAgent::Other);
    let ids = f.ids();
    assert_eq!(
        mark_menu(&f)[..2],
        [r(COMPACT_ALL, "3", false), r(END_ALL, "3", false)]
    );
    assert_eq!(
        manage_rows(&f, &ids[0])[1..3],
        [r(COMPACT_TAB, "", false), r(END_TAB, "", false)]
    );
    assert_eq!(
        manage_rows(&f, &o)[1..3],
        [
            r(COMPACT_TAB, "Not for this agent", true),
            r(END_TAB, "Not for this agent", true)
        ]
    );
    for (row, word, stage) in [
        (COMPACT_ALL, "/compact", "session-compact"),
        (END_ALL, "/exit", "session-exit"),
    ] {
        let marks = CODEX_AND_AGY.map(|(_, _, cwd)| written(&f, cwd).len());
        pick_mark(&f, row);
        assert!(!f.h.comp.get_dialog_open(), "nobody works");
        for ((_, name, cwd), mark) in CODEX_AND_AGY.into_iter().zip(marks) {
            f.pump_until("the word", |f| since(f, cwd, mark) == word);
            later(&f, ENTER_AFTER_MS);
            assert_eq!(
                since(&f, cwd, mark),
                word,
                "{name}: no Enter before it shows"
            );
            agent_draws(&f, cwd, name, stage);
            // The Enter is due: it follows the recording's own answers as soon as the box reads the word.
            f.pump_until("the Enter", |f| written(f, cwd).ends_with('\r'));
            let all = since(&f, cwd, mark);
            assert_eq!(all.matches(word).count(), 1, "{name}: typed once");
            assert_eq!(all.matches('\r').count(), 1, "{name}: one Enter");
            // A recorded rest screen stands in for the end of a real compact, which was not measured (it needs a login).
            if word == "/compact" {
                agent_draws(&f, cwd, name, "session-escaped");
            }
        }
        // Claude's own word waits for its box; it is taken back so the next round starts clean.
        later(&f, crate::claude_sessions::ECHO_WAIT_MS + ENTER_AFTER_MS);
        boxed(&f, "C:\\a", "");
    }
    prompt(&f, "C:\\x");
    prompt(&f, "C:\\y");
    assert!(f.ctl.borrow().claude_running().is_empty(), "both done");
    assert_eq!(written(&f, "C:\\o"), "", "the other agent gets nothing");
    assert_eq!(f.ids(), ids, "no tab closed");
}

/// Rule 1813: a working Codex or agy (its own OSC 7501 report) is waited for, and End now stops its turn with one Escape,
/// as measured, before the word is typed.
#[test]
fn a_working_codex_or_agy_waits_or_is_stopped_first() {
    for (kind, name, cwd) in CODEX_AND_AGY {
        let f = agent_fx(&[cwd]);
        let x = polled_agent(&f, cwd, kind);
        agent_draws(&f, cwd, name, "session-working");
        assert_eq!(
            manage_rows(&f, &x)[1],
            r(COMPACT_TAB, AFTER_TURN, false),
            "{name}"
        );
        let mark = written(&f, cwd).len();
        pick(&f, &x, COMPACT_TAB);
        later(&f, 60_000);
        assert_eq!(since(&f, cwd, mark), "", "{name}: nothing while it works");
        pick(&f, &x, END_TAB);
        assert_eq!(f.h.comp.get_dialog_title().as_str(), "1 session is working");
        f.h.comp.invoke_dialog_confirm();
        f.pump_until("the Escape", |f| since(f, cwd, mark) == "\x1b");
        agent_draws(&f, cwd, name, "session-escaped");
        let mark = written(&f, cwd).len();
        later(&f, INTERRUPT_SETTLE_MS);
        f.pump_until("the exit", |f| since(f, cwd, mark) == "/exit");
    }
}

/// Rule 1813: an empty shell prompt (`!`) of Codex or agy is not an empty prompt: "/exit" there would go to a shell. Nor is
/// a draft; a picker is no prompt at all. Nothing is typed into any of them.
#[test]
fn a_shell_prompt_a_draft_or_a_picker_of_codex_or_agy_gets_nothing() {
    for (kind, name, cwd) in CODEX_AND_AGY {
        for stage in ["session-shell", "shell-typed", "typed", "model-picker"] {
            let f = agent_fx(&[cwd]);
            let x = polled_agent(&f, cwd, kind);
            agent_draws(&f, cwd, name, stage);
            let mark = written(&f, cwd).len();
            let why = if stage == "model-picker" {
                NO_BOX
            } else {
                BOX_IN_USE
            };
            end_greyed_yet_picked(&f, &x, why);
            later(&f, 5_000);
            assert_eq!(since(&f, cwd, mark), "", "{name} {stage}: End");
            assert!(f.ctl.borrow().claude_running().is_empty(), "let go");
            pick(&f, &x, COMPACT_TAB);
            // No turn runs: the row says what the compact waits for (issue #440).
            assert_eq!(manage_rows(&f, &x)[1], r(CANCEL_COMPACT, BOX_EMPTY, false));
            later(&f, 5_000);
            assert_eq!(since(&f, cwd, mark), "", "{name} {stage}: Compact");
        }
    }
}

/// Rule 1813: agy's "Nothing to compact yet." stands in its empty box with no caret until a key: End still works there.
#[test]
fn agys_note_after_a_compact_is_an_empty_box() {
    let f = agent_fx(&["C:\\y"]);
    let y = polled_agent(&f, "C:\\y", DetectedAgent::Agy);
    agent_draws(&f, "C:\\y", "agy", "session-compact-sent");
    let mark = written(&f, "C:\\y").len();
    pick(&f, &y, END_TAB);
    f.pump_until("the exit", |f| since(f, "C:\\y", mark) == "/exit");
}

/// Rules 1800 and 1813: while Flare types an End into Codex, dictation sees the tab as asking, so its words never join the
/// command.
#[test]
fn dictation_waits_while_flare_types_into_codex() {
    let f = agent_fx(&["C:\\x"]);
    let x = polled_agent(&f, "C:\\x", DetectedAgent::Codex);
    agent_draws(&f, "C:\\x", "codex", "session-escaped");
    let asks = |f: &Fx| {
        let tabs = f.ctl.borrow().dictation_tabs();
        assert_eq!(tabs[0].agent.as_deref(), Some("codex"));
        tabs[0].state.as_deref() == Some("question")
    };
    assert!(!asks(&f), "at rest");
    pick(&f, &x, END_TAB);
    assert!(asks(&f), "the word is typed");
}

/// The process poll answers about `tab`: Claude runs there, or nothing does.
pub(super) fn poll_says(f: &Fx, tab: &str, claude: bool) {
    let kind = claude.then_some(DetectedAgent::Claude);
    f.ctl.borrow().hub.queue_poll_answer(tab, claude, kind);
    f.ctl.borrow_mut().host_wake();
}

/// The ends of the lines of Flare's own since the last ask, as the window took them.
pub(super) fn lines_done(f: &Fx) -> Vec<crate::claude_sessions::Outcome> {
    std::mem::take(&mut f.ctl.borrow_mut().auto_msg.ended)
}

/// Rule 1800 with a line of Flare's own: nothing is typed before a new answer of the process poll; from the words to the
/// Enter dictation and a plugin see a tab that is taken; the Enter waits for the box and for a second answer.
#[test]
fn a_line_of_flares_own_is_typed_between_two_looks_and_holds_the_others_off() {
    use crate::claude_sessions::Outcome;
    let line = flare_term::handle::FixedLine::Continue;
    let words = line.text();
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    assert!(
        !f.ctl.borrow_mut().claude_say(&a, line),
        "the title alone is no proof that Claude runs there"
    );
    poll_says(&f, &a, true);
    boxed(&f, "C:\\a", "half a thought");
    assert!(!f.ctl.borrow_mut().claude_say(&a, line), "a draft");
    boxed(&f, "C:\\a", "");
    assert!(f.ctl.borrow_mut().claude_say(&a, line));
    later(&f, 100);
    assert_eq!(written(&f, "C:\\a"), "", "no new answer yet");
    let taken = |f: &Fx| {
        let c = f.ctl.borrow();
        let asks = c.dictation_tabs()[0].state.as_deref() == Some("question");
        assert_eq!(asks, c.flare_types_in(&a));
        assert_eq!(asks, c.claude_asks_on_screen(&a));
        asks
    };
    assert!(!taken(&f));
    poll_says(&f, &a, true);
    f.pump_until("the words", |f| written(f, "C:\\a") == words);
    assert!(taken(&f), "dictation and plugins wait");
    boxed(&f, "C:\\a", &words);
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), words, "no second answer yet");
    poll_says(&f, &a, true);
    f.pump_until("the Enter", |f| written(f, "C:\\a") == format!("{words}\r"));
    assert_eq!(lines_done(&f), [Outcome::Sent]);
    assert!(!taken(&f));
}

/// The person's key is on its way to Claude but not drawn yet, so nothing woke the window for it: it still ends the line,
/// and Flare never sends the box with it in there.
#[test]
fn a_key_that_is_not_drawn_yet_stops_the_enter_of_flares_own_line() {
    use crate::claude_sessions::Outcome;
    let line = flare_term::handle::FixedLine::Continue;
    let words = line.text();
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    assert!(f.ctl.borrow_mut().claude_say(&a, line));
    poll_says(&f, &a, true);
    f.pump_until("the words", |f| written(f, "C:\\a") == words);
    boxed(&f, "C:\\a", &words);
    // All is there for the Enter but its time.
    poll_says(&f, &a, true);
    assert!(lines_done(&f).is_empty());
    f.ctl.borrow().handle_of(&a).unwrap().send_text("x");
    f.clock.set(f.clock.get() + ENTER_AFTER_MS);
    f.ctl.borrow_mut().tick();
    assert_eq!(lines_done(&f), [Outcome::GaveUp]);
    assert_eq!(written(&f, "C:\\a"), format!("{words}x"));
}

/// The screen and the mark still say Claude, but it has left the shell: the look finds none and nothing is typed.
#[test]
fn a_line_of_flares_own_never_reaches_the_shell_claude_left() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    poll_says(&f, &a, true);
    let line = flare_term::handle::FixedLine::Continue;
    assert!(f.ctl.borrow_mut().claude_say(&a, line));
    poll_says(&f, &a, false);
    later(&f, crate::claude_sessions::LINE_LOOK_MS);
    assert_eq!(written(&f, "C:\\a"), "");
    assert_eq!(lines_done(&f), [crate::claude_sessions::Outcome::NotTyped]);
    assert!(!f.ctl.borrow_mut().claude_say(&a, line), "nor again");
}

/// Rule 1813: a switch of the Claude account moves Claude tabs only (rule 1544): Codex and agy, now ones the rows can end,
/// get no key.
#[test]
fn an_account_switch_leaves_codex_and_agy_alone() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    with_accounts(&f);
    f.ctl.borrow_mut().on_grid_dims(120, 40);
    f.open_tabs(&["C:\\x", "C:\\y", "C:\\a"]);
    for (kind, name, cwd) in CODEX_AND_AGY {
        polled_agent(&f, cwd, kind);
        agent_draws(&f, cwd, name, "session-escaped");
    }
    idle_claude(&f, "C:\\a");
    let marks = CODEX_AND_AGY.map(|(_, _, cwd)| written(&f, cwd).len());
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
    later(&f, 5_000);
    for ((_, name, cwd), mark) in CODEX_AND_AGY.into_iter().zip(marks) {
        assert_eq!(since(&f, cwd, mark), "", "{name}");
        assert_eq!(f.made_with(cwd).len(), 1, "{name}: its shell stays");
    }
    crate::accounts::set_active_dir("claude", None);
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
    // The sidebar open: the mark sits in the bar above it and does the same.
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
    let mx = f.h.comp.get_menu_panel_x();
    f.h.move_to(mx + 30.0, calm_row_top(&f, MANAGE) + 14.0);
    f.h.advance(0);
    let _ = f.h.render();
    f.h.advance(0);
    let shot = f.h.render();
    save(&shot, "tab-menu-manage-session.png");
    let mw = f.h.comp.get_menu_w();
    let row = calm_row_top(&f, MANAGE);
    // Over the flyout's first row is the page, beside the row the flyout.
    let flyout = shot.px(f.h.phys(mx + mw + 100.0), f.h.phys(row + 4.0));
    let beside = shot.px(f.h.phys(mx + mw + 100.0), f.h.phys(row - 20.0));
    assert_ne!(flyout, beside, "the flyout is drawn beside its row");
    f.ctl.borrow_mut().close_menu();
    // A busy tab's flyout, for the record.
    let b = id_of(&f, "C:\\b");
    f.ctl.borrow_mut().open_tab_menu(&b, 300.0, 30.0);
    f.h.advance(0);
    let _ = f.h.render();
    let mx = f.h.comp.get_menu_panel_x();
    f.h.move_to(mx + 30.0, calm_row_top(&f, MANAGE) + 14.0);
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
    let mx = f.h.comp.get_menu_panel_x();
    f.h.move_to(mx + 30.0, calm_row_top(&f, MANAGE) + 14.0);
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
