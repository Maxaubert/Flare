//! The "Remote Control" rows of the tab menu (rules 1520 to 1527) in the real window controller: fake shells that draw
//! Claude's measured screens (the strings of plan step 0's fixture, in a short tab), the rows picked through
//! `menu_picked`, and the keys read back from what each fake shell was sent.

use slint::Model;

use super::*;
use crate::claude_sessions::{END_TAB, RC_ALL, RC_HEAD};
use crate::remote_control::{ENTER_AFTER_MS, KEY_GAP_MS};

const SID: &str = "5a1d0c2e-1111-4222-8333-94445555a666";
const RULE: &str = "────────────────────────────────────────";

fn written(f: &Fx, cwd: &str) -> String {
    String::from_utf8_lossy(&f.made_with(cwd)[0].written()).into_owned()
}

fn id_of(f: &Fx, cwd: &str) -> String {
    let i = f.cwds().iter().position(|c| c == cwd).expect("a tab there");
    f.ids()[i].clone()
}

/// Claude's fullscreen screen as measured: the header (its last row ending `suffix`, or no header), `body` rows, and
/// the prompt box holding `text`. `None` for `text`: no box (the status panel takes its place).
fn draw(f: &Fx, cwd: &str, header: Option<&str>, body: &[&str], text: Option<&str>) {
    let mut rows: Vec<String> = Vec::new();
    rows.push(String::new());
    if let Some(suffix) = header {
        rows.push(" ▐▛███▛█   Claude Code v2.1.345".into());
        rows.push("▝▜██████▀  Haiku 5.5 · Claude Ultra".into());
        rows.push(format!(" ▝▝   ▝▝   ~\\w{suffix}"));
    } else {
        rows.push("  118".into());
        rows.push("  119".into());
        rows.push("  120".into());
    }
    rows.push(String::new());
    rows.extend(body.iter().map(|s| s.to_string()));
    if let Some(t) = text {
        rows.push(RULE.into());
        rows.push(format!("\u{276f}\u{a0}{t}"));
        rows.push(RULE.into());
        rows.push("  auto mode on".into());
    }
    // Claude's fullscreen view is on the alternate screen (plan step 0's captures enter it with `ESC [ ? 1049 h`).
    f.say(
        cwd,
        &format!("\x1b[?1049h\x1b[2J\x1b[H{}", rows.join("\r\n")),
    );
    let id = id_of(f, cwd);
    let norm = |r: &str| r.replace('\u{a0}', " ").trim_end().to_string();
    let want: Vec<String> = rows.iter().map(|r| norm(r)).collect();
    f.pump_until("the screen", |f| {
        let c = f.ctl.borrow();
        let h = c.handle_of(&id).expect("a handle");
        let got: Vec<String> = h.screen_rows().iter().map(|r| norm(r)).collect();
        got.len() >= want.len()
            && got[..want.len()] == want[..]
            && got[want.len()..].iter().all(String::is_empty)
    });
}

const SLASH_CONNECT: &str =
    "  ❯ /remote-control                   Control this session from your phone or claude.ai/code";
const SLASH_DISCONNECT: &str = "  ❯ /remote-control                   Disconnect Remote Control";

/// The connected status panel with `selected` (0 Disconnect, 1 Show QR code, 2 Continue) marked.
fn panel(selected: usize) -> Vec<String> {
    let mark = |i: usize| if i == selected { "  ❯ " } else { "    " };
    vec![
        "▔".repeat(40),
        "  Remote Control".into(),
        String::new(),
        "  This session is available in the Claude mobile app and at https://claude.ai/code/session_XXXX."
            .into(),
        String::new(),
        format!("{}Disconnect this session", mark(0)),
        format!("{}Show QR code   Scan with your phone to open this session", mark(1)),
        format!("{}Continue", mark(2)),
        String::new(),
        "  ↑/↓ to navigate · enter to select · n to close".into(),
    ]
}

fn draw_panel(f: &Fx, cwd: &str, selected: usize) {
    let rows = panel(selected);
    let body: Vec<&str> = rows.iter().map(String::as_str).collect();
    draw(f, cwd, Some(" · /rc"), &body, None);
}

/// Claude at rest in `cwd`, its session named, with this header.
fn claude(f: &Fx, cwd: &str, header: Option<&str>) -> String {
    let id = f.claude_in(cwd);
    f.say(
        cwd,
        &format!("\x1b]777;flare-agent;state=done;session={SID}\x07"),
    );
    f.pump_until("the session", |f| {
        f.ctl.borrow().hub.claude_session(&id) == Some(SID)
    });
    f.pump_until("idle", |f| !f.ctl.borrow().hub.working(&id));
    draw(f, cwd, header, &[], Some(""));
    id
}

/// Tabs at the measured size (140 x 40), so the measured rows fit on one row each.
fn open(f: &Fx, cwds: &[&str]) {
    f.ctl.borrow_mut().on_grid_dims(140, 40);
    f.open_tabs(cwds);
}

fn later(f: &Fx, ms: u64) {
    f.clock.set(f.clock.get() + ms);
    f.ctl.borrow_mut().tick();
    f.pump();
}

/// The open menu's rows: (label, hint, check, disabled, keep open).
fn rows(f: &Fx) -> Vec<(String, String, i32, bool, bool)> {
    let m = f.h.comp.get_menu_rows();
    (0..m.row_count())
        .map(|i| {
            let r = m.row_data(i).unwrap();
            (
                r.label.to_string(),
                r.hint.to_string(),
                r.check,
                r.disabled,
                r.keep_open,
            )
        })
        .collect()
}

fn row_of(f: &Fx, label: &str) -> (String, String, i32, bool, bool) {
    rows(f)
        .into_iter()
        .find(|r| r.0 == label)
        .unwrap_or_else(|| panic!("no row {label}: {:?}", rows(f)))
}

/// Picks the open menu's row `label` (the tab menu of `tab` is opened first when no menu is up).
fn pick(f: &Fx, tab: &str, label: &str) {
    if !f.h.comp.get_menu_open() {
        f.ctl.borrow_mut().open_tab_menu(tab, 10.0, 10.0);
    }
    let i = rows(f)
        .iter()
        .rposition(|r| r.0 == label)
        .or_else(|| rows(f).iter().position(|r| r.0.starts_with(label)))
        .unwrap_or_else(|| panic!("no row {label}"));
    f.ctl.borrow_mut().menu_picked(i32::try_from(i).unwrap());
    f.pump();
}

/// Rule 1520: the flyout lists each Claude tab with its box and counts; a plain shell is not listed.
#[test]
fn the_flyout_lists_each_claude_tab_with_its_box() {
    let f = fx();
    open(&f, &["C:\\a", "C:\\b", "C:\\c"]);
    let a = claude(&f, "C:\\a", Some(" · /rc"));
    claude(&f, "C:\\b", Some(""));
    f.ctl.borrow_mut().open_tab_menu(&a, 10.0, 10.0);
    let all = rows(&f);
    let labels: Vec<&str> = all.iter().map(|r| r.0.as_str()).collect();
    let head = labels.iter().position(|l| *l == RC_HEAD).expect("the row");
    assert_eq!(&labels[head..], [RC_HEAD, RC_ALL, "a", "b"], "{labels:?}");
    assert!(labels.contains(&END_TAB));
    assert_eq!(row_of(&f, RC_HEAD).1, "1 of 2");
    assert_eq!(row_of(&f, RC_ALL).1, "1 of 2 on");
    assert_eq!(row_of(&f, RC_ALL).2, 3, "half");
    assert_eq!(row_of(&f, "a").2, 2, "ticked");
    assert_eq!(row_of(&f, "b").2, 1, "empty");
    assert!(
        all[head + 1..].iter().all(|r| r.4),
        "every row keeps the menu open"
    );
    assert!(!all[..head + 1].iter().any(|r| r.4));
}

/// Rule 1522: a tick types `/remote-control`, then the Enter only after the echo and its slash row; the menu stays
/// open and the row turns ticked in place.
#[test]
fn a_tick_types_the_command_then_enter_after_the_echo() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(""));
    pick(&f, &a, "a");
    assert!(f.h.comp.get_menu_open(), "the menu stays up");
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    assert_eq!(row_of(&f, "a").1, "Turning on");
    assert_eq!(row_of(&f, "a").2, 4, "working");
    // No echo yet: no Enter, however late.
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    draw(
        &f,
        "C:\\a",
        Some(""),
        &[SLASH_CONNECT],
        Some("/remote-control"),
    );
    later(&f, 10);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r");
    draw(
        &f,
        "C:\\a",
        Some(" · /rc"),
        &["  /remote-control is active · Continue here"],
        Some(""),
    );
    assert_eq!(row_of(&f, "a").2, 2, "ticked in place");
    assert_eq!(row_of(&f, "a").1, "");
    assert!(f.h.comp.get_menu_open());
    assert!(!f.ctl.borrow().rc_running(&a));
}

/// Rules 1521 and 1525: "All sessions" ticks each off tab once and types nothing into an on one.
#[test]
fn all_sessions_ticks_every_off_tab_once() {
    let f = fx();
    open(&f, &["C:\\a", "C:\\b", "C:\\c"]);
    let a = claude(&f, "C:\\a", Some(" · /rc"));
    claude(&f, "C:\\b", Some(""));
    claude(&f, "C:\\c", Some(""));
    pick(&f, &a, RC_ALL);
    assert_eq!(written(&f, "C:\\a"), "", "the on tab gets nothing");
    assert_eq!(written(&f, "C:\\b"), "/remote-control");
    assert_eq!(written(&f, "C:\\c"), "/remote-control");
    // A second click while they type never types into them again; the rows that can act are all on now, so it
    // unticks those (spec 3.3).
    pick(&f, &a, RC_ALL);
    assert_eq!(written(&f, "C:\\b"), "/remote-control");
    assert_eq!(written(&f, "C:\\c"), "/remote-control");
    assert_eq!(
        written(&f, "C:\\a"),
        "/remote-control",
        "an untick for the on tab"
    );
}

/// Rule 1521: a tab whose state cannot be read (no header, no hook report) is greyed and gets nothing.
#[test]
fn an_unknown_tab_is_greyed_and_gets_nothing() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", None);
    f.ctl.borrow_mut().open_tab_menu(&a, 10.0, 10.0);
    let r = row_of(&f, "a");
    assert!(r.3, "disabled");
    assert_eq!((r.1.as_str(), r.2), ("", 1));
    assert!(row_of(&f, RC_ALL).3, "nothing for All sessions to do");
    pick(&f, &a, "a");
    later(&f, 5_000);
    assert_eq!(written(&f, "C:\\a"), "");
}

/// Spec 4.5: with the header gone, the turn hook's report is the state; the job's own result wins over an older one.
#[test]
fn the_hook_report_reads_when_the_header_is_gone() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", None);
    f.say(
        "C:\\a",
        &format!("\x1b]777;flare-agent;state=done;session={SID};rc=1\x07"),
    );
    f.pump_until("the report", |f| f.ctl.borrow().hub.rc_hook(&a).is_some());
    f.ctl.borrow_mut().open_tab_menu(&a, 10.0, 10.0);
    let r = row_of(&f, "a");
    assert_eq!((r.2, r.3), (2, false), "ticked and may be unticked");
    assert_eq!(row_of(&f, RC_HEAD).1, "1 of 1");
}

/// Rule 1524: a busy tab waits until idle with no key, then is typed into.
#[test]
fn a_busy_tab_shows_waits_until_idle_and_acts_when_idle() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(""));
    f.say("C:\\a", OSC_WORKING);
    f.pump_until("working", |f| f.ctl.borrow().hub.working(&a));
    pick(&f, &a, "a");
    assert_eq!(row_of(&f, "a").1, "Waits until idle");
    assert!(!row_of(&f, "a").3, "a click cancels it");
    later(&f, 60_000);
    assert_eq!(written(&f, "C:\\a"), "", "no interrupt, no key");
    f.say("C:\\a", OSC_DONE);
    f.pump_until("the command", |f| written(f, "C:\\a") == "/remote-control");
}

/// Rule 1523: an untick walks the measured panel, one checked key at a time: the command, Enter, Up, Up, Enter.
#[test]
fn an_untick_walks_the_measured_panel() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(" · /rc"));
    pick(&f, &a, "a");
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    assert_eq!(row_of(&f, "a").1, "Turning off");
    draw(
        &f,
        "C:\\a",
        Some(" · /rc"),
        &[SLASH_DISCONNECT],
        Some("/remote-control"),
    );
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r");
    draw_panel(&f, "C:\\a", 2);
    later(&f, KEY_GAP_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r\x1b[A");
    // Still on Continue (not redrawn): no second Up.
    later(&f, KEY_GAP_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r\x1b[A");
    assert!(
        !f.ctl.borrow().hub.question_up(&a) && !f.ctl.borrow().hub.working(&a),
        "the panel's footer is no question"
    );
    draw_panel(&f, "C:\\a", 1);
    later(&f, KEY_GAP_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r\x1b[A\x1b[A");
    draw_panel(&f, "C:\\a", 0);
    later(&f, KEY_GAP_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r\x1b[A\x1b[A\r");
    draw(
        &f,
        "C:\\a",
        Some(""),
        &[
            "❯ /remote-control",
            "  ⎿ \u{a0}Remote Control disconnected.",
        ],
        Some(""),
    );
    assert_eq!(row_of(&f, "a").2, 1, "unticked in place");
    assert!(!f.ctl.borrow().rc_running(&a));
}

/// Rule 1524: "End all" takes a tab whose Remote Control job waits: the job goes with no key.
#[test]
fn end_all_cancels_a_queued_remote_control_job() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(""));
    f.say("C:\\a", OSC_WORKING);
    f.pump_until("working", |f| f.ctl.borrow().hub.working(&a));
    pick(&f, &a, "a");
    assert!(f.ctl.borrow().rc_running(&a));
    f.ctl.borrow_mut().close_menu();
    pick(&f, &a, "End all Claude sessions");
    assert!(f.h.comp.get_dialog_open(), "the busy question");
    f.h.comp.invoke_dialog_alt();
    f.pump();
    assert!(
        !f.ctl.borrow().rc_running(&a),
        "the Remote Control job went"
    );
    f.say("C:\\a", OSC_DONE);
    f.pump_until("the exit", |f| written(f, "C:\\a") == "/exit");
}

/// The rows of plan step 0's fixture screen `name` (Claude 2.1.345, fullscreen, 140 x 40), drawn as they were.
fn fixture(name: &str) -> Vec<String> {
    let all: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../flare-agent/tests/fixtures/remote_control_screens.json"
    ))
    .expect("fixture");
    all[name]
        .as_array()
        .unwrap_or_else(|| panic!("case {name}"))
        .iter()
        .map(|v| v.as_str().expect("row").to_string())
        .collect()
}

/// Draws the measured screen `name` on the alternate screen and waits until the tab shows it.
fn draw_fixture(f: &Fx, cwd: &str, name: &str) {
    let rows = fixture(name);
    f.say(
        cwd,
        &format!("\x1b[?1049h\x1b[2J\x1b[H{}", rows.join("\r\n")),
    );
    let id = id_of(f, cwd);
    let norm = |r: &str| r.replace('\u{a0}', " ").trim_end().to_string();
    let want: Vec<String> = rows.iter().map(|r| norm(r)).collect();
    f.pump_until(name, |f| {
        let c = f.ctl.borrow();
        let h = c.handle_of(&id).expect("a handle");
        let got: Vec<String> = h.screen_rows().iter().map(|r| norm(r)).collect();
        got == want
    });
}

/// Rule 1523 on the measured screens themselves: the untick's keys, each only after the fixture screen it was sent on.
#[test]
fn an_untick_walks_the_fixture_screens() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(" · /rc"));
    draw_fixture(&f, "C:\\a", "r2ActiveAfterReply");
    pick(&f, &a, "a");
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    draw_fixture(&f, "C:\\a", "r2SlashMenuConnected");
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r");
    later(&f, KEY_GAP_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r", "no panel yet");
    draw_fixture(&f, "C:\\a", "r2PanelOnContinue");
    later(&f, KEY_GAP_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r\x1b[A");
    later(&f, KEY_GAP_MS);
    assert_eq!(
        written(&f, "C:\\a"),
        "/remote-control\r\x1b[A",
        "not redrawn"
    );
    draw_fixture(&f, "C:\\a", "r2PanelOnShowQr");
    later(&f, KEY_GAP_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r\x1b[A\x1b[A");
    draw_fixture(&f, "C:\\a", "r2PanelOnDisconnect");
    later(&f, KEY_GAP_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r\x1b[A\x1b[A\r");
    draw_fixture(&f, "C:\\a", "r2AfterDisconnect");
    assert_eq!(row_of(&f, "a").2, 1, "unticked in place");
    assert!(!f.ctl.borrow().rc_running(&a));
}

/// Rule 1522 on the measured screens: a tick types the command, then the Enter on the off slash row.
#[test]
fn a_tick_walks_the_fixture_screens() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(""));
    draw_fixture(&f, "C:\\a", "r2OffAfterReply");
    pick(&f, &a, "a");
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    draw_fixture(&f, "C:\\a", "r2SlashMenuOff");
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r");
    draw_fixture(&f, "C:\\a", "r2AfterReconnect");
    assert_eq!(row_of(&f, "a").2, 2, "ticked in place");
    assert!(!f.ctl.borrow().rc_running(&a));
}

/// Only 140 columns were measured: in a narrower tab the row is greyed, and a click or "All sessions" types nothing.
#[test]
fn a_narrow_tab_gets_no_key() {
    for cols in [100, 70] {
        let f = fx();
        f.ctl.borrow_mut().on_grid_dims(cols, 40);
        f.open_tabs(&["C:\\a", "C:\\b"]);
        let a = claude(&f, "C:\\a", Some(" · /rc"));
        claude(&f, "C:\\b", Some(""));
        f.ctl.borrow_mut().open_tab_menu(&a, 10.0, 10.0);
        let r = row_of(&f, "a");
        assert_eq!((r.2, r.3), (2, true), "{cols}: ticked, greyed");
        assert!(row_of(&f, RC_ALL).3, "{cols}: nothing for All sessions");
        pick(&f, &a, "a");
        pick(&f, &a, "b");
        pick(&f, &a, RC_ALL);
        later(&f, 5_000);
        assert_eq!(written(&f, "C:\\a"), "", "{cols}");
        assert_eq!(written(&f, "C:\\b"), "", "{cols}");
    }
}

/// Rule 1524: "End all" leaves a tab whose Remote Control job has typed the command or is in the status panel (End
/// would find a draft, or no box), and ends the others.
#[test]
fn end_all_leaves_a_tab_whose_remote_control_job_is_typing() {
    for in_panel in [false, true] {
        let f = fx();
        open(&f, &["C:\\a", "C:\\b"]);
        let a = claude(&f, "C:\\a", Some(" · /rc"));
        claude(&f, "C:\\b", Some(""));
        pick(&f, &a, "a");
        assert_eq!(written(&f, "C:\\a"), "/remote-control");
        let mut sent = "/remote-control".to_string();
        if in_panel {
            draw(
                &f,
                "C:\\a",
                Some(" · /rc"),
                &[SLASH_DISCONNECT],
                Some("/remote-control"),
            );
            later(&f, ENTER_AFTER_MS);
            draw_panel(&f, "C:\\a", 2);
            sent.push('\r');
            assert_eq!(written(&f, "C:\\a"), sent);
        }
        f.ctl.borrow_mut().close_menu();
        pick(&f, &a, "End all Claude sessions");
        assert!(!f.h.comp.get_dialog_open(), "nobody is busy");
        f.pump_until("b ends", |f| written(f, "C:\\b") == "/exit");
        later(&f, 50);
        assert_eq!(written(&f, "C:\\a"), sent, "in_panel {in_panel}: no /exit");
        assert!(f.ctl.borrow().rc_running(&a), "the job goes on");
    }
}

/// Rules 1524 and 1527: a tab that closes while the menu is open keeps its greyed row, still counted in M; its row and
/// "All sessions" then type nothing into any tab.
#[test]
fn a_tab_closed_under_the_open_menu_gets_nothing() {
    let f = fx();
    open(&f, &["C:\\a", "C:\\b"]);
    let a = claude(&f, "C:\\a", None);
    claude(&f, "C:\\b", Some(""));
    f.ctl.borrow_mut().open_tab_menu(&a, 10.0, 10.0);
    assert_eq!(row_of(&f, RC_HEAD).1, "0 of 2");
    assert!(!row_of(&f, "b").3, "b may be ticked");
    f.made_with("C:\\b")[0].exit(0);
    f.pump_until("b closes", |f| f.rows() == 1);
    assert!(f.h.comp.get_menu_open(), "the menu stays up");
    later(&f, 200);
    assert!(row_of(&f, "b").3, "b greyed");
    assert_eq!(row_of(&f, RC_HEAD).1, "0 of 2", "M counts the rows shown");
    assert_eq!(row_of(&f, RC_ALL).1, "0 of 2 on");
    pick(&f, &a, "b");
    pick(&f, &a, RC_ALL);
    later(&f, 5_000);
    assert_eq!(written(&f, "C:\\a"), "");
    assert!(!f.ctl.borrow().rc_running(&a));
}

/// Rule 1527 through the real window: a click on a session row in the second flyout (the component's own pick) acts,
/// and the menu and both flyouts stay up.
#[test]
fn a_click_on_a_session_row_keeps_both_flyouts_open() {
    let f = fx();
    open(&f, &["C:\\a", "C:\\b"]);
    let a = claude(&f, "C:\\a", Some(" · /rc"));
    claude(&f, "C:\\b", Some(""));
    f.ctl.borrow_mut().open_tab_menu(&a, 10.0, 10.0);
    f.h.advance(0);
    let m = f.h.comp.get_menu_rows();
    let all: Vec<_> = (0..m.row_count()).map(|i| m.row_data(i).unwrap()).collect();
    let head = all
        .iter()
        .position(|r| r.label == RC_HEAD)
        .expect("the row");
    f.h.comp.set_menu_open_sub(all[head].parent);
    f.h.comp
        .set_menu_open_sub2(i32::try_from(head).expect("an index"));
    f.h.advance(0);
    let _ = f.h.render();
    assert!(f.h.comp.get_menu_fly2_open());
    // The second flyout's rows: "All sessions", then a, then b, 28 px each with a hairline between.
    let kids: Vec<usize> = (0..all.len())
        .filter(|&i| all[i].parent == i32::try_from(head).unwrap())
        .collect();
    let b = kids
        .iter()
        .position(|&i| all[i].label == "b")
        .expect("b in the flyout");
    let hair = 1.0;
    let x = f.h.comp.get_menu_fly2_x() + 20.0;
    let y = f.h.comp.get_menu_fly2_y() + hair + b as f32 * (28.0 + hair) + 14.0;
    f.h.click(x, y);
    f.h.advance(0);
    f.pump();
    assert_eq!(written(&f, "C:\\b"), "/remote-control", "the click acted");
    assert!(f.h.comp.get_menu_open(), "the menu stays up");
    assert!(f.h.comp.get_menu_fly2_open(), "both flyouts stay up");
    assert_eq!(row_of(&f, "b").1, "Turning on");
}
