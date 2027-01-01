//! The "Remote Control" rows (rules 1520 to 1527 and 1799) in the real window controller: fake shells that draw Claude's
//! measured screens (the strings of plan step 0's fixture, in a short tab), the rows of the Flare mark's menu (and a
//! tab's "Manage session" tick) picked through `menu_picked`, and the keys read back from what each fake shell was sent.

use std::sync::atomic::Ordering;

use flare_agent::remote_control::RcState;
use slint::Model;

use super::*;
use crate::claude_sessions::{COMPACT_TAB, END_ALL, MANAGE, RC_ALL, RC_HEAD, SEARCH, SETTINGS};
use crate::remote_control::ENTER_AFTER_MS;

const SID: &str = "5a1d0c2e-1111-4222-8333-94445555a666";
const RULE: &str = "────────────────────────────────────────";

fn written(f: &Fx, cwd: &str) -> String {
    f.drain_writes();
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
    seen(f);
}

/// The screen is fed on the reader's thread: its wake may come after the test saw the rows, so the controller takes a
/// step of its own at the same time.
fn seen(f: &Fx) {
    later(f, 0);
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

/// Opens the Flare mark's menu, as a click on the mark does (a click with it open would close it).
fn open_mark(f: &Fx) {
    assert!(!f.h.comp.get_menu_open());
    f.ctl.borrow_mut().mark_clicked();
    f.h.advance(0);
}

fn open_mark_if_closed(f: &Fx) {
    if !f.h.comp.get_menu_open() {
        open_mark(f);
    }
}

/// Picks the open menu's row `label` (the Flare mark's menu is opened first when no menu is up).
fn pick(f: &Fx, label: &str) {
    open_mark_if_closed(f);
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
    claude(&f, "C:\\a", Some(" · /rc"));
    claude(&f, "C:\\b", Some(""));
    open_mark(&f);
    let all = rows(&f);
    let labels: Vec<&str> = all.iter().map(|r| r.0.as_str()).collect();
    let head = labels.iter().position(|l| *l == RC_HEAD).expect("the row");
    assert_eq!(
        &labels[head..],
        [RC_HEAD, RC_ALL, "a", "b", SEARCH, SETTINGS],
        "{labels:?}"
    );
    assert!(labels.contains(&END_ALL));
    assert_eq!(row_of(&f, RC_HEAD).1, "1 of 2");
    assert_eq!(row_of(&f, RC_ALL).1, "1 of 2 on");
    assert_eq!(row_of(&f, RC_ALL).2, 3, "half");
    assert_eq!(row_of(&f, "a").2, 2, "ticked");
    assert_eq!(row_of(&f, "b").2, 1, "empty");
    assert!(
        all[head + 1..head + 4].iter().all(|r| r.4),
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
    pick(&f, "a");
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
    claude(&f, "C:\\a", Some(" · /rc"));
    claude(&f, "C:\\b", Some(""));
    claude(&f, "C:\\c", Some(""));
    pick(&f, RC_ALL);
    assert_eq!(written(&f, "C:\\a"), "", "the on tab gets nothing");
    assert_eq!(written(&f, "C:\\b"), "/remote-control");
    assert_eq!(written(&f, "C:\\c"), "/remote-control");
    // A second click while they type never types into them again; the rows that can act are all on now, so it
    // unticks those (spec 3.3).
    pick(&f, RC_ALL);
    assert_eq!(written(&f, "C:\\b"), "/remote-control");
    assert_eq!(written(&f, "C:\\c"), "/remote-control");
    assert_eq!(
        written(&f, "C:\\a"),
        "/remote-control",
        "an untick for the on tab"
    );
}

/// Rule 1812: a tab whose state cannot be read (no header, no hook report: a restored tab after a long reply) may be
/// ticked. The slash row says it is off, so the Enter goes and the row turns ticked.
#[test]
fn an_unread_tab_is_ticked_by_its_slash_row() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", None);
    open_mark(&f);
    let r = row_of(&f, "a");
    assert_eq!((r.1.as_str(), r.2, r.3), ("", 1, false), "empty, clickable");
    assert!(!row_of(&f, RC_ALL).3, "All sessions may tick it");
    pick(&f, "a");
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    draw(&f, "C:\\a", None, &[SLASH_CONNECT], Some("/remote-control"));
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r");
    draw(&f, "C:\\a", Some(" · /rc"), &[], Some(""));
    assert_eq!(row_of(&f, "a").2, 2, "ticked in place");
    assert!(!f.ctl.borrow().rc_running(&a));
}

/// Rule 1812: an unread tab that was on after all gets no Enter: the command is cleared again (Ctrl+U), the row shows
/// ticked, and the next click turns it off.
#[test]
fn an_unread_tab_that_is_on_is_cleared_and_shown_ticked() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", None);
    pick(&f, "a");
    let slash = [SLASH_DISCONNECT];
    draw(&f, "C:\\a", None, &slash, Some("/remote-control"));
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\x15");
    assert!(f.ctl.borrow().rc_running(&a), "until the box reads empty");
    draw(&f, "C:\\a", None, &[], Some(""));
    assert!(!f.ctl.borrow().rc_running(&a));
    assert_eq!(row_of(&f, "a").2, 2, "ticked in place");
    pick(&f, "a");
    draw(&f, "C:\\a", None, &slash, Some("/remote-control"));
    later(&f, ENTER_AFTER_MS);
    assert_eq!(
        written(&f, "C:\\a"),
        "/remote-control\x15/remote-control off"
    );
}

/// Rule 1812: a Claude that named no session (Flare's hooks off) keeps what the slash row said while it runs, and it goes
/// once the shell's prompt is back: the next Claude in the tab starts unread.
#[test]
fn a_claude_with_no_session_keeps_its_reading_until_the_shell_is_back() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = f.claude_in("C:\\a");
    draw(&f, "C:\\a", None, &[], Some(""));
    assert_eq!(f.ctl.borrow().hub.claude_session(&a), None);
    let read = || {
        f.ctl
            .borrow()
            .rc_run
            .reading(&a, &f.ctl.borrow().rc_facts(&a))
    };
    pick(&f, "a");
    draw(
        &f,
        "C:\\a",
        None,
        &[SLASH_DISCONNECT],
        Some("/remote-control"),
    );
    later(&f, ENTER_AFTER_MS);
    draw(&f, "C:\\a", None, &[], Some(""));
    later(&f, 5_000);
    assert_eq!(read(), RcState::Active, "kept");
    super::claude_sessions_tests::prompt(&f, "C:\\a");
    later(&f, 0);
    f.claude_in("C:\\a");
    draw(&f, "C:\\a", None, &[], Some(""));
    assert_eq!(read(), RcState::Unknown, "another Claude");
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
    open_mark(&f);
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
    pick(&f, "a");
    assert_eq!(row_of(&f, "a").1, "Waits until idle");
    assert!(!row_of(&f, "a").3, "a click cancels it");
    later(&f, 60_000);
    assert_eq!(written(&f, "C:\\a"), "", "no interrupt, no key");
    f.say("C:\\a", OSC_DONE);
    f.pump_until("the command", |f| written(f, "C:\\a") == "/remote-control");
}

/// Rule 1523: an untick types the command, then ` off` on the "Disconnect" slash row, then the Enter once the box reads
/// all of it. It opens no panel. (The echo with the argument and the row under it are NOT MEASURED.)
#[test]
fn an_untick_types_off_and_opens_no_panel() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(" · /rc"));
    pick(&f, "a");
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
    assert_eq!(written(&f, "C:\\a"), "/remote-control off");
    // The box still shows the bare command, whose Enter would open the panel: none is pressed.
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control off");
    draw(
        &f,
        "C:\\a",
        Some(" · /rc"),
        &[],
        Some("/remote-control off"),
    );
    later(&f, 10);
    assert_eq!(written(&f, "C:\\a"), "/remote-control off\r");
    draw(
        &f,
        "C:\\a",
        None,
        &[
            "❯ /remote-control off",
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
    pick(&f, "a");
    assert!(f.ctl.borrow().rc_running(&a));
    f.ctl.borrow_mut().close_menu();
    pick(&f, END_ALL);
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
    draw_rows(f, cwd, name, &fixture(name));
}

fn draw_rows(f: &Fx, cwd: &str, name: &str, rows: &[String]) {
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
    seen(f);
}

/// Rule 1523 on the measured screens, up to the slash row. NOT MEASURED: the rest of the screen with ` off` typed
/// and the echo with it, made here from the fixture's rows.
#[test]
fn an_untick_walks_the_fixture_screens() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(" · /rc"));
    draw_fixture(&f, "C:\\a", "r2ActiveAfterReply");
    pick(&f, "a");
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    draw_fixture(&f, "C:\\a", "r2SlashMenuConnected");
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control off");
    let mut typed = fixture("r2SlashMenuConnected");
    typed[33] = String::new();
    typed[35] = "\u{276f}\u{a0}/remote-control off".into();
    draw_rows(&f, "C:\\a", "off typed", &typed);
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control off\r");
    let mut done = fixture("r2AfterDisconnect");
    done[12] = "❯ /remote-control off".into();
    draw_rows(&f, "C:\\a", "off", &done);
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
    pick(&f, "a");
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    draw_fixture(&f, "C:\\a", "r2SlashMenuOff");
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r");
    draw_fixture(&f, "C:\\a", "r2AfterReconnect");
    assert_eq!(row_of(&f, "a").2, 2, "ticked in place");
    assert!(!f.ctl.borrow().rc_running(&a));
}

/// Only 140 columns were measured: in a narrower tab the row is greyed with the reason (rule 1812), and a click or "All
/// sessions" types nothing.
#[test]
fn a_narrow_tab_gets_no_key() {
    for cols in [100, 70] {
        let f = fx();
        f.ctl.borrow_mut().on_grid_dims(cols, 40);
        f.open_tabs(&["C:\\a", "C:\\b"]);
        claude(&f, "C:\\a", Some(" · /rc"));
        claude(&f, "C:\\b", Some(""));
        open_mark(&f);
        let r = row_of(&f, "a");
        assert_eq!((r.2, r.3), (2, true), "{cols}: ticked, greyed");
        assert_eq!(r.1, "Tab too narrow", "{cols}: the reason");
        assert!(row_of(&f, RC_ALL).3, "{cols}: nothing for All sessions");
        pick(&f, "a");
        pick(&f, "b");
        pick(&f, RC_ALL);
        later(&f, 5_000);
        assert_eq!(written(&f, "C:\\a"), "", "{cols}");
        assert_eq!(written(&f, "C:\\b"), "", "{cols}");
    }
}

/// Rule 1524: "End all" leaves a tab whose Remote Control job has typed the command, alone or with its ` off` (End
/// would find a draft), and ends the others.
#[test]
fn end_all_leaves_a_tab_whose_remote_control_job_is_typing() {
    for with_off in [false, true] {
        let f = fx();
        open(&f, &["C:\\a", "C:\\b"]);
        let a = claude(&f, "C:\\a", Some(" · /rc"));
        claude(&f, "C:\\b", Some(""));
        pick(&f, "a");
        assert_eq!(written(&f, "C:\\a"), "/remote-control");
        let mut sent = "/remote-control".to_string();
        if with_off {
            draw(
                &f,
                "C:\\a",
                Some(" · /rc"),
                &[SLASH_DISCONNECT],
                Some("/remote-control"),
            );
            later(&f, ENTER_AFTER_MS);
            sent.push_str(" off");
            assert_eq!(written(&f, "C:\\a"), sent);
        }
        f.ctl.borrow_mut().close_menu();
        pick(&f, END_ALL);
        assert!(!f.h.comp.get_dialog_open(), "nobody is busy");
        f.pump_until("b ends", |f| written(f, "C:\\b") == "/exit");
        later(&f, 50);
        assert_eq!(written(&f, "C:\\a"), sent, "with_off {with_off}: no /exit");
        assert!(f.ctl.borrow().rc_running(&a), "the job goes on");
    }
}

/// Rules 1524 and 1527: a tab that closes while the menu is open keeps its greyed row, still counted in M; its row and
/// "All sessions" then type nothing into any tab.
#[test]
fn a_tab_closed_under_the_open_menu_gets_nothing() {
    let f = fx();
    open(&f, &["C:\\a", "C:\\b"]);
    // Connecting: "All sessions" has nothing to do there.
    let a = claude(&f, "C:\\a", Some(" · /rc connecting…"));
    claude(&f, "C:\\b", Some(""));
    open_mark(&f);
    assert_eq!(row_of(&f, RC_HEAD).1, "0 of 2");
    assert!(!row_of(&f, "b").3, "b may be ticked");
    f.made_with("C:\\b")[0].exit(0);
    f.pump_until("b closes", |f| f.rows() == 1);
    assert!(f.h.comp.get_menu_open(), "the menu stays up");
    later(&f, 200);
    assert!(row_of(&f, "b").3, "b greyed");
    assert_eq!(row_of(&f, RC_HEAD).1, "0 of 2", "M counts the rows shown");
    assert_eq!(row_of(&f, RC_ALL).1, "0 of 2 on");
    pick(&f, "b");
    pick(&f, RC_ALL);
    later(&f, 5_000);
    assert_eq!(written(&f, "C:\\a"), "");
    assert!(!f.ctl.borrow().rc_running(&a));
}

/// The index of the open menu's row `label`.
fn index_of(f: &Fx, label: &str) -> i32 {
    let i = rows(f).iter().position(|r| r.0 == label).expect("the row");
    i32::try_from(i).expect("an index")
}

/// Rule 1527 through the real window: a click on a session row in the flyout (the component's own pick) acts, and the
/// menu and its flyout stay up.
#[test]
fn a_click_on_a_session_row_keeps_the_flyout_open() {
    let f = fx();
    open(&f, &["C:\\a", "C:\\b"]);
    claude(&f, "C:\\a", Some(" · /rc"));
    claude(&f, "C:\\b", Some(""));
    open_mark(&f);
    let head = index_of(&f, RC_HEAD);
    f.h.comp.set_menu_open_sub(head);
    f.h.advance(0);
    let _ = f.h.render();
    // The flyout's rows: "All sessions", then a, then b, 28 px each with a hairline between.
    let hair = 1.0;
    let x = f.h.comp.get_menu_fly_x() + 20.0;
    let y = f.h.comp.get_menu_fly_y() + hair + 2.0 * (28.0 + hair) + 14.0;
    f.h.click(x, y);
    f.h.advance(0);
    f.pump();
    assert_eq!(written(&f, "C:\\b"), "/remote-control", "the click acted");
    assert!(f.h.comp.get_menu_open(), "the menu stays up");
    assert_eq!(f.h.comp.get_menu_open_sub(), head, "the flyout stays up");
    assert_eq!(row_of(&f, "b").1, "Turning on");
}

/// Rules 1527 and 1724: the keys tick a session in the flyout, and after the row greyed in place they still walk on.
#[test]
fn the_keys_tick_a_session_and_walk_on() {
    use slint::platform::Key;
    let f = fx();
    open(&f, &["C:\\a", "C:\\b"]);
    claude(&f, "C:\\a", Some(""));
    claude(&f, "C:\\b", Some(""));
    open_mark(&f);
    let key = |k: Key| {
        f.h.key_text(slint::SharedString::from(k).as_str());
        f.h.advance(0);
        f.pump();
    };
    let head = index_of(&f, RC_HEAD);
    for _ in 0..20 {
        if f.h.comp.get_menu_kb() == head {
            break;
        }
        key(Key::DownArrow);
    }
    assert_eq!(f.h.comp.get_menu_kb(), head, "Down reaches the row");
    key(Key::RightArrow);
    assert_eq!(f.h.comp.get_menu_open_sub(), head);
    assert_eq!(f.h.comp.get_menu_kb(), index_of(&f, RC_ALL));
    key(Key::DownArrow);
    assert_eq!(f.h.comp.get_menu_kb(), index_of(&f, "a"));
    f.h.key_text(" ");
    f.h.advance(0);
    f.pump();
    assert_eq!(written(&f, "C:\\a"), "/remote-control", "Space ticks it");
    assert!(row_of(&f, "a").3, "greyed while it types");
    assert!(f.h.comp.get_menu_open());
    key(Key::DownArrow);
    assert_eq!(f.h.comp.get_menu_kb(), index_of(&f, "b"), "Down goes on");
    key(Key::UpArrow);
    assert_eq!(
        f.h.comp.get_menu_kb(),
        index_of(&f, RC_ALL),
        "the greyed row is skipped"
    );
    key(Key::LeftArrow);
    assert_eq!(f.h.comp.get_menu_kb(), head);
    assert_eq!(f.h.comp.get_menu_open_sub(), -1);
}

/// Rule 1520: a tab's own "Manage session" has its tick: it acts on this tab only, stays up, and keeps its label.
#[test]
fn a_tabs_own_tick_turns_only_that_tab() {
    let f = fx();
    open(&f, &["C:\\a", "C:\\b"]);
    let a = claude(&f, "C:\\a", Some(""));
    claude(&f, "C:\\b", Some(""));
    f.ctl.borrow_mut().open_tab_menu(&a, 10.0, 10.0);
    assert!(!rows(&f).iter().any(|r| r.0 == RC_ALL), "nothing for all");
    assert_eq!(row_of(&f, RC_HEAD).2, 1, "empty");
    pick(&f, RC_HEAD);
    assert!(f.h.comp.get_menu_open(), "the menu stays up");
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    assert_eq!(written(&f, "C:\\b"), "");
    let r = row_of(&f, RC_HEAD);
    assert_eq!((r.1.as_str(), r.2, r.3), ("Turning on", 4, true));
    draw(
        &f,
        "C:\\a",
        Some(""),
        &[SLASH_CONNECT],
        Some("/remote-control"),
    );
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r");
    draw(&f, "C:\\a", Some(" · /rc"), &[], Some(""));
    later(&f, 200);
    let r = row_of(&f, RC_HEAD);
    assert_eq!((r.1.as_str(), r.2, r.3), ("", 2, false), "ticked in place");
}

/// Rule 1799: a compact picked while a tick types waits for it; a tab whose compact waits gets no tick.
#[test]
fn a_compact_and_a_tick_never_share_the_box() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(""));
    pick(&f, "a");
    f.ctl.borrow_mut().close_menu();
    f.ctl.borrow_mut().open_tab_menu(&a, 10.0, 10.0);
    pick(&f, COMPACT_TAB);
    later(&f, 10);
    assert_eq!(written(&f, "C:\\a"), "/remote-control", "no /compact in it");
    draw(
        &f,
        "C:\\a",
        Some(""),
        &[SLASH_CONNECT],
        Some("/remote-control"),
    );
    later(&f, ENTER_AFTER_MS);
    // The Enter went and the box is empty, but the tick is not read yet: the compact still waits.
    draw(&f, "C:\\a", Some(" · /rc connecting…"), &[], Some(""));
    later(&f, 5_000);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r");
    draw(&f, "C:\\a", Some(" · /rc"), &[], Some(""));
    f.pump_until("the compact", |f| {
        written(f, "C:\\a") == "/remote-control\r/compact"
    });
    // The other way round: a queued compact has the tab, so its tick is greyed and types nothing.
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(""));
    f.say("C:\\a", OSC_WORKING);
    f.pump_until("working", |f| f.ctl.borrow().hub.working(&a));
    f.ctl.borrow_mut().open_tab_menu(&a, 10.0, 10.0);
    pick(&f, COMPACT_TAB);
    assert!(!f.h.comp.get_menu_open());
    open_mark(&f);
    assert!(row_of(&f, "a").3 && row_of(&f, RC_ALL).3, "greyed");
    pick(&f, "a");
    pick(&f, RC_ALL);
    assert!(!f.ctl.borrow().rc_running(&a));
    f.say("C:\\a", OSC_DONE);
    f.pump_until("the compact", |f| written(f, "C:\\a") == "/compact");
    later(&f, 10);
    assert_eq!(written(&f, "C:\\a"), "/compact");
}

/// Rule 1799: dictation sees a tab whose tick is typing, or whose status panel is up, as one that asks: its words wait
/// and no Enter of its own lands on a panel choice.
#[test]
fn dictation_waits_while_a_tick_types_or_the_panel_is_up() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(" · /rc"));
    let state = |f: &Fx| f.ctl.borrow().dictation_tabs()[0].state.clone();
    assert_ne!(state(&f).as_deref(), Some("question"));
    pick(&f, "a");
    assert_eq!(state(&f).as_deref(), Some("question"), "typing");
    draw(
        &f,
        "C:\\a",
        Some(" · /rc"),
        &[SLASH_DISCONNECT],
        Some("/remote-control"),
    );
    later(&f, ENTER_AFTER_MS);
    draw_panel(&f, "C:\\a", 1);
    // A panel in place of the box: no Enter, the job gives up and the panel stays for the person.
    later(&f, 60_000);
    assert!(!f.ctl.borrow().rc_running(&a));
    assert_eq!(state(&f).as_deref(), Some("question"), "the panel is up");
    draw(&f, "C:\\a", Some(" · /rc"), &[], Some(""));
    assert_ne!(state(&f).as_deref(), Some("question"), "closed");
}

/// Rule 1800: dictation also waits while a Compact's own word is typed and its Enter is due, and while a Remote Control
/// screen Flare does not know by heart (its QR code, a panel whose words changed) is up. A Compact that only waits for
/// the turn holds nothing.
#[test]
fn dictation_waits_for_a_typed_compact_and_for_a_panel_that_changed() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(""));
    let state = |f: &Fx| f.ctl.borrow().dictation_tabs()[0].state.clone();
    let asks = |f: &Fx| state(f).as_deref() == Some("question");
    f.say("C:\\a", OSC_WORKING);
    f.pump_until("working", |f| f.ctl.borrow().hub.working(&a));
    let compact = |f: &Fx| {
        f.ctl
            .borrow_mut()
            .session_pick(&a, crate::claude_sessions::Pick::CompactTab);
        f.pump();
    };
    compact(&f);
    assert_eq!(written(&f, "C:\\a"), "", "queued after the turn");
    assert!(!asks(&f), "a queued compact holds nothing");
    f.say("C:\\a", OSC_DONE);
    f.pump_until("the command", |f| written(f, "C:\\a") == "/compact");
    assert!(asks(&f), "typed, its Enter is due");
    draw(&f, "C:\\a", Some(""), &[], Some("/compact"));
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/compact\r");
    draw(&f, "C:\\a", Some(""), &[], Some(""));
    assert!(!asks(&f), "done");
    // Two rules of a reply above the panel read as an empty prompt box; the panel is not the measured one.
    let edge = "▔".repeat(40);
    let changed = [
        RULE,
        "",
        RULE,
        edge.as_str(),
        "  Remote Control",
        "",
        "  Scan with your phone",
        "  ❯ Back",
    ];
    draw(&f, "C:\\a", Some(" · /rc"), &changed, None);
    assert!(asks(&f), "a panel that changed");
    // Nor does a session row type into it.
    compact(&f);
    later(&f, 1_000);
    assert_eq!(
        written(&f, "C:\\a"),
        "/compact\r",
        "nothing typed into the panel"
    );
}

/// Rules 1730 and 1799: a live account switch (no relay) while a tick is under way ends no tab and breaks no tick: the
/// same Claude goes on and the tick is read from its screen.
#[test]
fn a_live_switch_leaves_a_tick_under_way_alone() {
    let f = fx();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(""));
    let io = super::live_switch_tests::with_accounts_live(&f, false, None);
    pick(&f, "a");
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("the switch", |_| {
        io.calls().iter().any(|c| c == "make-live claude 3fa9c2d1")
    });
    draw(
        &f,
        "C:\\a",
        Some(""),
        &[SLASH_CONNECT],
        Some("/remote-control"),
    );
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r");
    draw(&f, "C:\\a", Some(" · /rc"), &[], Some(""));
    later(&f, 200);
    assert!(!f.ctl.borrow().rc_running(&a));
    open_mark_if_closed(&f);
    assert_eq!(row_of(&f, "a").2, 2, "ticked");
    later(&f, 2_000);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r", "no /exit");
    assert_eq!(f.made_with("C:\\a").len(), 1, "the same shell");
}

/// Rules 1544 and 1799: a tab that must move the old way waits for the tick that types in it, then moves. Nothing
/// joins the command, and the move is not lost.
#[test]
fn an_account_move_waits_for_the_tick() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    open(&f, &["C:\\a"]);
    let a = claude(&f, "C:\\a", Some(""));
    pick(&f, "a");
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    // With the relay fallback a tab from before it moves once, as soon as it is at rest.
    super::live_switch_tests::with_accounts_live(&f, true, None);
    later(&f, 10);
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    draw(
        &f,
        "C:\\a",
        Some(""),
        &[SLASH_CONNECT],
        Some("/remote-control"),
    );
    later(&f, ENTER_AFTER_MS);
    draw(&f, "C:\\a", Some(" · /rc connecting…"), &[], Some(""));
    later(&f, 5_000);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r", "the move waits");
    draw(&f, "C:\\a", Some(" · /rc"), &[], Some(""));
    f.pump_until("the move's exit", |f| {
        written(f, "C:\\a") == "/remote-control\r/exit"
    });
    assert!(!f.ctl.borrow().rc_running(&a));
}

const IS_ON: &str = "  /remote-control is active · Continue here, on your phone, or at https://claude.ai/code/session_XXXX";
const ECHO: &str = "❯ /remote-control";

/// Tab `cwd` with Claude at rest under this header; the process poll says that it is Claude.
fn known_claude(f: &Fx, cwd: &str, header: Option<&str>) -> String {
    let id = claude(f, cwd, header);
    super::claude_sessions_tests::poll_says(f, &id, true);
    id
}

fn account_in_use(f: &Fx) -> String {
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    hub.borrow().store().active_id("claude").to_string()
}

/// The person picks this account in the quick view, and its login is live.
fn picks_account(f: &Fx, to: &str) {
    f.ctl.borrow_mut().quick_account_picked(to);
    f.pump_until("the switch", |f| account_in_use(f) == to);
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    f.pump_until("the readings", |_| !hub.borrow().switch_pending());
}

const OTHER: &str = "3fa9c2d1";
const THIRD: &str = "5be0a7c4";

/// The person picks the third account.
fn picks_third(f: &Fx) {
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    hub.borrow_mut().pick_live(THIRD);
    f.pump_until("the switch", |f| account_in_use(f) == THIRD);
    f.pump_until("the readings", |_| !hub.borrow().switch_pending());
}

fn coming_back(f: &Fx) -> Vec<String> {
    f.ctl.borrow().rc_coming_back()
}

/// A window with the live switch on and these tabs at the measured size.
fn with_switch(cwds: &[&str]) -> Fx {
    let f = fx();
    f.start_restore_and_wait();
    super::live_switch_tests::with_accounts_live(&f, false, None);
    open(&f, cwds);
    f
}

/// Rule 2232: after a switch Remote Control comes back where it was on, and nowhere else, with the job of a tick. What
/// still says on is no proof, and no key goes in before Claude has stopped it.
#[test]
fn remote_control_comes_back_after_an_account_switch() {
    let f = with_switch(&["C:\\a", "C:\\b"]);
    let a = known_claude(&f, "C:\\a", Some(" · /rc"));
    known_claude(&f, "C:\\b", Some(""));
    picks_account(&f, OTHER);
    assert_eq!(coming_back(&f), std::slice::from_ref(&a));
    later(&f, 5_000);
    assert_eq!(written(&f, "C:\\a"), "", "not stopped yet");
    // Claude's own word that it stopped (from its program, 2.1.358) is no "off" of the person.
    let stopped = "  Remote Control stopped because Claude Code on the computer running this session is now signed in to a";
    draw(
        &f,
        "C:\\a",
        Some(""),
        &["  \u{23bf}  Remote Control disconnected.", stopped],
        Some(""),
    );
    later(&f, 300);
    later(&f, crate::rc_back::STAND_MS - 1);
    assert_eq!(written(&f, "C:\\a"), "", "Claude may do it itself");
    later(&f, 300);
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    draw(
        &f,
        "C:\\a",
        Some(""),
        &[SLASH_CONNECT],
        Some("/remote-control"),
    );
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r");
    draw(&f, "C:\\a", Some(" · /rc"), &[], Some(""));
    later(&f, 300);
    assert!(!f.ctl.borrow().rc_running(&a) && coming_back(&f).is_empty());
    later(&f, 60_000);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r", "once");
    assert_eq!(written(&f, "C:\\b"), "", "it was off");
}

/// Rule 2232: with the header gone, the old result row and the old hook report still say on. The slash row is asked; a
/// session that is on after all gets no Enter, and the old row under the Enter is not taken for the answer.
#[test]
fn old_evidence_of_remote_control_says_nothing_after_a_switch() {
    for slash in [SLASH_DISCONNECT, SLASH_CONNECT] {
        let f = with_switch(&["C:\\a"]);
        let a = known_claude(&f, "C:\\a", None);
        f.say(
            "C:\\a",
            &format!("\x1b]777;flare-agent;state=done;session={SID};rc=1\x07"),
        );
        f.pump_until("the report", |f| f.ctl.borrow().hub.rc_hook(&a).is_some());
        draw(&f, "C:\\a", None, &[ECHO, IS_ON], Some(""));
        picks_account(&f, OTHER);
        assert_eq!(coming_back(&f), std::slice::from_ref(&a));
        later(&f, crate::rc_back::SETTLE_MS - 1_000);
        assert_eq!(written(&f, "C:\\a"), "");
        later(&f, 1_000);
        assert_eq!(written(&f, "C:\\a"), "/remote-control");
        draw(&f, "C:\\a", None, &[slash], Some("/remote-control"));
        later(&f, ENTER_AFTER_MS);
        if slash == SLASH_DISCONNECT {
            assert_eq!(written(&f, "C:\\a"), "/remote-control\x15", "no Enter");
            draw(&f, "C:\\a", None, &[ECHO, IS_ON], Some(""));
            later(&f, 300);
        } else {
            assert_eq!(written(&f, "C:\\a"), "/remote-control\r");
            draw(&f, "C:\\a", None, &[ECHO, IS_ON], Some(""));
            later(&f, 300);
            assert!(f.ctl.borrow().rc_running(&a), "the old row");
            later(&f, crate::remote_control::OLD_ROW_MS);
        }
        assert!(!f.ctl.borrow().rc_running(&a) && coming_back(&f).is_empty());
        open_mark(&f);
        assert_eq!(row_of(&f, "a").2, 2, "ticked");
    }
}

/// Rule 2232: a busy session and a draft are waited for; nothing joins what the person types.
#[test]
fn remote_control_waits_for_a_busy_session_and_a_draft() {
    let f = with_switch(&["C:\\a"]);
    let a = known_claude(&f, "C:\\a", Some(" · /rc"));
    f.say("C:\\a", OSC_WORKING);
    f.pump_until("working", |f| f.ctl.borrow().hub.working(&a));
    picks_account(&f, OTHER);
    draw(&f, "C:\\a", Some(""), &[], Some(""));
    for _ in 0..3 {
        later(&f, 3_600_000);
    }
    assert_eq!(written(&f, "C:\\a"), "");
    draw(&f, "C:\\a", Some(""), &[], Some("half a thought"));
    f.say("C:\\a", OSC_DONE);
    f.pump_until("at rest", |f| !f.ctl.borrow().hub.working(&a));
    later(&f, 60_000);
    assert_eq!(written(&f, "C:\\a"), "", "a draft");
    draw(&f, "C:\\a", Some(""), &[], Some(""));
    later(&f, 300);
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    // The slash row never shows: the command does not stay in the box.
    draw(&f, "C:\\a", Some(""), &[], Some("/remote-control"));
    later(&f, ENTER_AFTER_MS);
    later(&f, crate::remote_control::ECHO_WAIT_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\x15");
}

/// Rule 2232: Claude starts a turn between the command and its Enter. The other tabs do not wait for it, and the tab
/// itself gets a new try once it rests, with the command out of the box first.
#[test]
fn a_try_that_claudes_own_turn_cut_short_is_made_again() {
    let f = with_switch(&["C:\\a", "C:\\b"]);
    known_claude(&f, "C:\\a", Some(" · /rc"));
    known_claude(&f, "C:\\b", Some(" · /rc"));
    picks_account(&f, OTHER);
    for cwd in ["C:\\a", "C:\\b"] {
        draw(&f, cwd, Some(""), &[], Some(""));
    }
    later(&f, 300);
    later(&f, crate::rc_back::STAND_MS);
    let (first, second) = if written(&f, "C:\\a").is_empty() {
        ("C:\\b", "C:\\a")
    } else {
        ("C:\\a", "C:\\b")
    };
    let id = id_of(&f, first);
    assert_eq!(written(&f, first), "/remote-control");
    draw(
        &f,
        first,
        Some(""),
        &[SLASH_CONNECT],
        Some("/remote-control"),
    );
    f.say(first, OSC_WORKING);
    f.pump_until("working", |f| f.ctl.borrow().hub.working(&id));
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, second), "", "one look later");
    later(&f, 300);
    assert_eq!(written(&f, second), "/remote-control");
    draw(
        &f,
        second,
        Some(""),
        &[SLASH_CONNECT],
        Some("/remote-control"),
    );
    later(&f, ENTER_AFTER_MS);
    draw(&f, second, Some(" · /rc"), &[], Some(""));
    later(&f, 300);
    for _ in 0..3 {
        later(&f, 3_600_000);
    }
    assert_eq!(
        written(&f, first),
        "/remote-control",
        "no key into its turn"
    );
    f.say(first, OSC_DONE);
    f.pump_until("at rest", |f| !f.ctl.borrow().hub.working(&id));
    later(&f, 300);
    assert_eq!(written(&f, first), "/remote-control\x15");
    draw(&f, first, Some(""), &[], Some(""));
    later(&f, 300);
    assert_eq!(coming_back(&f), [id]);
    for _ in 0..40 {
        if written(&f, first).ends_with("/remote-control") {
            break;
        }
        later(&f, 300);
    }
    assert_eq!(written(&f, first), "/remote-control\x15/remote-control");
    draw(
        &f,
        first,
        Some(""),
        &[SLASH_CONNECT],
        Some("/remote-control"),
    );
    later(&f, ENTER_AFTER_MS);
    assert!(written(&f, first).ends_with("/remote-control\r"));
}

/// Rule 2232: the person's untick, here or in Claude, and the end of the session win.
#[test]
fn the_person_decides_about_remote_control_after_a_switch() {
    for what in ["untick", "in Claude", "ends"] {
        let f = with_switch(&["C:\\a"]);
        let a = known_claude(&f, "C:\\a", Some(" · /rc"));
        picks_account(&f, OTHER);
        assert_eq!(coming_back(&f).len(), 1);
        match what {
            "untick" => pick(&f, "a"),
            "in Claude" => draw(
                &f,
                "C:\\a",
                None,
                &["❯ /remote-control off", "  ⎿  Remote Control disconnected."],
                Some(""),
            ),
            _ => f.agent_exits(&a),
        }
        later(&f, 300);
        assert!(coming_back(&f).is_empty(), "{what}");
        let typed = written(&f, "C:\\a");
        assert_eq!(typed.is_empty(), what != "untick");
        draw(&f, "C:\\a", Some(""), &[], Some(""));
        for _ in 0..4 {
            later(&f, 20_000);
        }
        assert_eq!(written(&f, "C:\\a"), typed, "{what}");
    }
}

/// Rule 2232: "All sessions" that turns the rest off means a tab too whose Remote Control was to come back.
#[test]
fn all_sessions_off_means_a_tab_that_waits_too() {
    let f = with_switch(&["C:\\a", "C:\\b"]);
    let a = known_claude(&f, "C:\\a", Some(" · /rc"));
    known_claude(&f, "C:\\b", Some(" · /rc"));
    picks_account(&f, OTHER);
    assert_eq!(coming_back(&f).len(), 2);
    // Claude is at it in a: its row cannot act.
    draw(&f, "C:\\a", Some(" · /rc reconnecting"), &[], Some(""));
    pick(&f, RC_ALL);
    assert_eq!(written(&f, "C:\\b"), "/remote-control", "b goes off");
    assert!(!coming_back(&f).contains(&a));
    draw(&f, "C:\\a", Some(""), &[], Some(""));
    for _ in 0..4 {
        later(&f, 20_000);
    }
    assert_eq!(written(&f, "C:\\a"), "");
}

/// Rule 2232: a tab under the measured width gets no key and no job; it is given up after a while.
#[test]
fn a_narrow_tab_does_not_get_remote_control_back() {
    let f = with_switch(&["C:\\a"]);
    let a = known_claude(&f, "C:\\a", Some(" · /rc"));
    picks_account(&f, OTHER);
    draw(&f, "C:\\a", Some(""), &[], Some(""));
    f.ctl.borrow_mut().on_grid_dims(100, 40);
    f.pump();
    let cols = |f: &Fx| f.ctl.borrow().rc_facts(&a).cols;
    f.pump_until("the width", |f| cols(f) == 100);
    draw(&f, "C:\\a", Some(""), &[], Some(""));
    for _ in 0..4 {
        later(&f, 20_000);
        assert!(!f.ctl.borrow().rc_running(&a));
    }
    assert_eq!(coming_back(&f).len(), 1);
    later(&f, crate::rc_back::GIVE_UP_MS);
    assert!(coming_back(&f).is_empty());
    assert_eq!(written(&f, "C:\\a"), "");
}

/// Rule 2232: another program on this computer signed in to another account. The window hears of it after Claude stopped.
#[test]
fn remote_control_comes_back_after_a_switch_made_elsewhere() {
    let f = fx();
    f.start_restore_and_wait();
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(1_000_000));
    let io = super::live_switch_tests::with_accounts_live(&f, false, Some(Arc::clone(&clock)));
    open(&f, &["C:\\a"]);
    let a = known_claude(&f, "C:\\a", Some(" · /rc"));
    later(&f, 5_000);
    draw(&f, "C:\\a", Some(""), &[], Some(""));
    later(&f, 5_000);
    io.elsewhere.store(true, Ordering::SeqCst);
    f.pump_until("the news", |f| {
        clock.fetch_add(20, Ordering::SeqCst);
        f.ctl.borrow_mut().live_step();
        coming_back(f) == [a.clone()]
    });
    later(&f, crate::rc_back::STAND_MS + 300);
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
}

/// Rules 1799, 1862 and 2232: a tab that stopped at the limit with Remote Control on gets both after a switch by hand, one
/// after the other. The keys of the first are no use of the session, and they do not start the 3 in a row anew.
#[test]
fn a_stopped_tab_gets_remote_control_back_and_then_goes_on() {
    use super::auto_msg_tests::{T0, WORDS, go_to, limited, wall};
    use super::claude_sessions_tests::poll_says;
    let f = with_switch(&["C:\\a"]);
    let at = wall(&f);
    flare_settings::agent_prefs::set_auto_switch_on(&f.prefs, true);
    f.pump();
    let a = known_claude(&f, "C:\\a", Some(" · /rc"));
    f.ctl.borrow_mut().auto_msg.tally.sent(&a, 0);
    let mut want = String::new();
    let mut keys = 0;
    let mut now = T0;
    for to in [OTHER, THIRD] {
        draw(&f, "C:\\a", Some(" · /rc"), &[], Some(""));
        // The turn that stops: the stop before it is over.
        f.say("C:\\a", OSC_WORKING);
        f.pump_until("a turn", |f| f.ctl.borrow().hub.failed_kind(&a).is_none());
        later(&f, 300);
        limited(&f, "C:\\a");
        if to == THIRD {
            picks_third(&f);
        } else {
            picks_account(&f, to);
        }
        let toast = f.h.comp.get_account_toast().to_string();
        assert!(toast.ends_with(" 1 tab goes on by itself."), "{toast}");
        draw(&f, "C:\\a", Some(""), &[], Some(""));
        // The line is due, and waits for Remote Control.
        now += 15;
        go_to(&f, &at, now);
        assert!(f.ctl.borrow().claude_run.line_tabs().is_empty());
        later(&f, 300);
        poll_says(&f, &a, true);
        later(&f, crate::rc_back::STAND_MS);
        want.push_str("/remote-control");
        let facts = f.ctl.borrow().claude_facts(&a);
        assert_eq!(written(&f, "C:\\a"), want, "{facts:?}");
        draw(
            &f,
            "C:\\a",
            Some(""),
            &[SLASH_CONNECT],
            Some("/remote-control"),
        );
        later(&f, ENTER_AFTER_MS);
        want.push('\r');
        assert_eq!(written(&f, "C:\\a"), want);
        now += 15;
        go_to(&f, &at, now);
        assert!(f.ctl.borrow().claude_run.line_tabs().is_empty(), "its job");
        draw(&f, "C:\\a", Some(" · /rc"), &[], Some(""));
        later(&f, crate::claude_sessions::QUIET_MS);
        now += 15;
        go_to(&f, &at, now);
        assert_eq!(
            f.ctl.borrow().claude_run.line_tabs(),
            std::slice::from_ref(&a)
        );
        poll_says(&f, &a, true);
        want.push_str(WORDS);
        f.pump_until("the words", |f| written(f, "C:\\a") == want);
        draw(&f, "C:\\a", Some(" · /rc"), &[], Some(WORDS));
        later(&f, crate::claude_sessions::ENTER_AFTER_MS);
        poll_says(&f, &a, true);
        want.push('\r');
        f.pump_until("the Enter", |f| written(f, "C:\\a") == want);
        // The window hears of the 4 keys of this round, and then of no other for a while.
        keys += 4;
        f.pump_until("the keys", |f| {
            f.ctl.borrow_mut().host_wake();
            f.ctl.borrow().hub.typed_count(&a) == keys
        });
        later(&f, crate::claude_sessions::QUIET_MS);
    }
    let tip = f.row(0).tip.to_string();
    assert!(tip.contains("paused after 3 in a row"), "{tip}");
}

/// Rules 1862 and 2232: the person switches again between the command and its Enter. That Enter is still Flare's own, so
/// the stopped tab goes on as the toast says.
#[test]
fn another_switch_between_the_command_and_its_enter_keeps_the_tabs_wait() {
    use super::auto_msg_tests::{T0, go_to, limited, wall};
    let f = with_switch(&["C:\\a"]);
    let at = wall(&f);
    flare_settings::agent_prefs::set_auto_switch_on(&f.prefs, true);
    f.pump();
    let a = known_claude(&f, "C:\\a", Some(" · /rc"));
    limited(&f, "C:\\a");
    picks_account(&f, OTHER);
    draw(&f, "C:\\a", Some(""), &[], Some(""));
    later(&f, 300);
    super::claude_sessions_tests::poll_says(&f, &a, true);
    later(&f, crate::rc_back::STAND_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control");
    draw(
        &f,
        "C:\\a",
        Some(""),
        &[SLASH_CONNECT],
        Some("/remote-control"),
    );
    picks_third(&f);
    let toast = f.h.comp.get_account_toast().to_string();
    assert!(toast.ends_with(" 1 tab goes on by itself."), "{toast}");
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/remote-control\r");
    draw(&f, "C:\\a", Some(" · /rc"), &[], Some(""));
    f.pump_until("the keys", |f| {
        f.ctl.borrow_mut().host_wake();
        f.ctl.borrow().hub.typed_count(&a) == 2
    });
    go_to(&f, &at, T0 + 5);
    go_to(&f, &at, T0 + 60);
    assert!(f.ctl.borrow().auto_msg.limits.active(), "it still waits");
    later(&f, crate::rc_back::LINE_WAIT_MS);
    super::claude_sessions_tests::poll_says(&f, &a, true);
    go_to(&f, &at, T0 + 70);
    assert_eq!(f.ctl.borrow().claude_run.line_tabs(), [a]);
}

/// Rules 1544 and 2232: a tab that moves the old way, with a new shell, gets Remote Control back in its new Claude. An old
/// "is active" row that the resume shows again is no reading.
#[test]
fn remote_control_comes_back_in_a_tab_that_moved_the_old_way() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    super::claude_sessions_tests::with_accounts(&f);
    open(&f, &["C:\\a"]);
    let a = known_claude(&f, "C:\\a", Some(" · /rc"));
    f.ctl.borrow_mut().quick_account_picked(OTHER);
    f.pump_until("the exit", |f| written(f, "C:\\a") == "/exit");
    draw(&f, "C:\\a", Some(" · /rc"), &[], Some("/exit"));
    later(&f, crate::claude_sessions::ENTER_AFTER_MS);
    f.pump_until("the Enter", |f| written(f, "C:\\a") == "/exit\r");
    super::claude_sessions_tests::prompt(&f, "C:\\a");
    f.pump_until("the new shell", |f| f.made_with("C:\\a").len() == 2);
    assert_eq!(coming_back(&f), std::slice::from_ref(&a));
    let new = f.made_with("C:\\a")[1].clone();
    let screen = [
        "  118",
        "  119",
        "",
        ECHO,
        IS_ON,
        RULE,
        "\u{276f}\u{a0}",
        RULE,
        "  auto mode on",
    ];
    new.feed(
        format!(
            "\x1b]0;\u{2733} Claude Code\x07\x1b]777;flare-agent;state=done;session={SID}\x07\x1b[?1049h\x1b[2J\x1b[H{}",
            screen.join("\r\n")
        )
        .as_bytes(),
    );
    super::claude_sessions_tests::poll_says(&f, &a, true);
    f.pump_until("the new Claude", |f| {
        let t = f.ctl.borrow().claude_facts(&a);
        t.claude && t.look_claude && t.prompt_box.as_deref() == Some("")
    });
    later(&f, 300);
    later(&f, crate::rc_back::SETTLE_MS + 300);
    f.pump_until("the command", |_| new.written() == b"/remote-control");
}

/// Rule 1520, drawn: the Flare mark's menu with the Remote Control flyout beside its row, then a tab's "Manage session"
/// with its own tick. Off screen, saved as PNG when `FLARE_SAVE_SESSION_MENU_PNG` names a folder.
#[test]
fn the_remote_control_rows_are_drawn_in_both_menus() {
    let f = fx();
    let cwds = ["C:\\api", "C:\\docs", "C:\\flare", "C:\\site", "C:\\tools"];
    open(&f, &cwds);
    let api = claude(&f, cwds[0], Some(" · /rc"));
    claude(&f, cwds[1], Some(""));
    claude(&f, cwds[2], None);
    claude(&f, cwds[3], Some(""));
    let tools = claude(&f, cwds[4], Some(""));
    f.say(cwds[4], OSC_WORKING);
    f.pump_until("working", |f| f.ctl.borrow().hub.working(&tools));
    let save = |frame: &crate::ui_harness::Frame, name: &str| {
        if let Ok(dir) = std::env::var("FLARE_SAVE_SESSION_MENU_PNG") {
            frame
                .save_png(&std::path::Path::new(&dir).join(name))
                .unwrap();
        }
    };
    // Hovers the panel's row `i`, `gaps` group gaps above it, and gives the picture with its flyout.
    let hovered = |y: f32| {
        f.h.move_to(f.h.comp.get_menu_panel_x() + 30.0, y);
        f.h.advance(0);
        let _ = f.h.render();
        f.h.advance(0);
        f.h.render()
    };
    open_mark(&f);
    let _ = f.h.render();
    // A failed tick: a draft in the box when the job starts.
    draw(&f, cwds[3], Some(""), &[], Some("a draft"));
    pick(&f, "site");
    draw(&f, cwds[3], Some(""), &[], Some(""));
    pick(&f, "docs");
    pick(&f, "tools");
    later(&f, 200);
    let words: Vec<_> = rows(&f)
        .into_iter()
        .filter(|r| r.4)
        .map(|r| (r.0, r.1, r.2))
        .collect();
    let want = |l: &str, h: &str, c: i32| (l.to_string(), h.to_string(), c);
    assert_eq!(
        words,
        [
            want(RC_ALL, "1 of 5 on", 3),
            want("api", "", 2),
            want("docs", "Turning on", 4),
            want("flare", "", 1),
            want("site", "Failed", 5),
            want("tools", "Waits until idle", 4),
        ]
    );
    let my = f.h.comp.get_menu_panel_y();
    let shot = hovered(my + 1.0 + 3.0 * 29.0 + 14.0);
    save(&shot, "mark-menu-remote-control.png");
    assert_eq!(f.h.comp.get_menu_open_sub(), index_of(&f, RC_HEAD));
    assert!(f.h.comp.get_menu_fly_x() > f.h.comp.get_menu_panel_x() + 100.0);
    f.ctl.borrow_mut().close_menu();
    f.ctl.borrow_mut().open_tab_menu(&api, 120.0, 30.0);
    f.h.advance(0);
    let _ = f.h.render();
    let shot = hovered(calm_row_top(&f, MANAGE) + 14.0);
    save(&shot, "manage-session-remote-control.png");
    assert_eq!(row_of(&f, RC_HEAD).2, 2, "this tab's tick");
    assert!(f.h.comp.get_menu_open_sub() >= 0, "the flyout is up");
}
