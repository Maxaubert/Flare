//! Claude's plan in the side panel (issue #498, rule 2038), through the real controller: the hook's report, the question
//! painted into a fake terminal as Claude Code 2.1.358 draws it, and the keys that reach the shell.

use flare_agent::plan::read_plan;
use flare_surfaces::PanelKind;

use super::*;
use crate::ctl_app::CtlOp;

const CWD: &str = "C:\\a";
const PLAN: &str = "# Export\n\n## Steps\n1. Read the rows once\n2. Draw the pages\n3. Test it\n";

fn started() -> (Fx, String) {
    let f = fx_with(Opts {
        saved: vec![(CWD, None)],
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.wait_made(CWD);
    let tab = f.ids()[0].clone();
    (f, tab)
}

/// The hook's report, as the dispatcher hands it to the window.
fn came(f: &Fx, tab: &str, plan: &str) {
    let question = crate::pending_question::HookQuestion::from_params(
        &serde_json::json!({"kind": "permission", "tool": "ExitPlanMode"}),
    )
    .unwrap();
    f.ctl
        .borrow_mut()
        .ctl_op(CtlOp::HookQuestion {
            tab: tab.to_string(),
            question,
            plan: Some(read_plan(plan)),
        })
        .unwrap();
}

/// The question with the cursor on answer `at`, and `last` on the third row.
fn draw(f: &Fx, at: u8, last: &str) {
    let row = |n: u8, words: &str| format!("   {} {n}. {words}", if n == at { "❯" } else { " " });
    let rows = [
        "   Would you like to proceed?".to_string(),
        String::new(),
        row(1, "Yes, and use auto mode"),
        row(2, "Yes, manually approve edits"),
        row(3, last),
        "        shift+tab to approve with this feedback".to_string(),
        String::new(),
        "   ctrl+g to edit in Notepad · plan.md · esc to cancel".to_string(),
    ];
    show(f, &rows.join("\r\n"));
}

/// A whole new screen, once the terminal's reader has it: a mark on its first row says it is this one.
fn show(f: &Fx, text: &str) {
    let mark = format!("screen {}", f.clock.get());
    f.say(CWD, &format!("\x1b[2J\x1b[3J\x1b[H{mark}\r\n{text}"));
    f.pump_until("the screen", |f| {
        let h = f.ctl.borrow().handle_of(&f.ids()[0]).expect("a shell");
        h.question_rows().contains(&mark)
    });
    step(f);
}

const CHANGE: &str = "Tell Claude what to change";

/// The timer's rounds, a little apart.
fn step(f: &Fx) {
    for _ in 0..4 {
        f.pump();
        f.clock.set(f.clock.get() + 50);
        f.ctl.borrow_mut().tick();
    }
    f.h.advance(0);
}

fn written(f: &Fx) -> String {
    f.drain_writes();
    String::from_utf8_lossy(&f.made_with(CWD)[0].written()).into_owned()
}

fn open(f: &Fx, tab: &str) -> bool {
    f.ctl.borrow().panels.plan_open(tab)
}

fn asked() -> (Fx, String) {
    let (f, tab) = started();
    came(&f, &tab, PLAN);
    assert!(!open(&f, &tab), "not before the question shows");
    draw(&f, 1, CHANGE);
    assert!(open(&f, &tab));
    (f, tab)
}

#[test]
fn the_plan_opens_with_its_steps_and_goes_with_the_question() {
    let (f, tab) = asked();
    let c = &f.h.comp;
    assert_eq!(c.get_panel_kind(), 8);
    assert_eq!(c.get_panel_title(), "Plan");
    assert_eq!(c.get_panel_sub(), "3 steps");
    assert_eq!(c.get_panel_plan_name(), "Export");
    let rows: Vec<_> = c.get_panel_plan_rows().iter().collect();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.kept) && rows[1].text == "Draw the pages");
    assert_eq!(c.get_panel_plan_start_label(), "Start");
    assert_eq!(c.get_panel_plan_hint(), "Claude starts in auto mode");
    // Answered in the terminal: the panel closes by itself, after the time a repaint may take.
    show(&f, "working");
    f.clock.set(f.clock.get() + 1_000);
    step(&f);
    assert!(!open(&f, &tab) && !c.get_panel_shown());
    assert_eq!(c.get_panel_plan_rows().row_count(), 0);
    assert_eq!(written(&f), "", "Flare typed nothing");
}

#[test]
fn start_with_every_step_presses_claudes_first_yes() {
    let (f, _) = asked();
    f.h.comp.invoke_panel_plan_start();
    assert_eq!(written(&f), "1");
    step(&f);
    assert_eq!(written(&f), "1", "once");
}

#[test]
fn start_with_every_step_leaves_the_change_row_first() {
    let (f, _) = asked();
    draw(&f, 3, CHANGE);
    f.h.comp.invoke_panel_plan_start();
    assert_eq!(written(&f), "\x1b[A", "a digit there would be a word");
    draw(&f, 2, CHANGE);
    assert_eq!(written(&f), "\x1b[A1");
}

#[test]
fn start_with_some_steps_types_which_and_approves_with_it() {
    let (f, _) = asked();
    let c = &f.h.comp;
    c.invoke_panel_plan_toggled(1);
    assert_eq!(c.get_panel_sub(), "2 of 3 steps");
    assert_eq!(c.get_panel_plan_start_label(), "Start 2 steps");
    c.invoke_panel_plan_start();
    assert!(!c.get_panel_plan_live(), "no second press meanwhile");
    assert_eq!(written(&f), "3");
    draw(&f, 3, CHANGE);
    let words = "Do only steps 1 and 3. Leave out step 2.";
    assert_eq!(written(&f), format!("3{words}"));
    // Half of it is on the screen: it waits.
    draw(&f, 3, "Do only steps 1");
    assert_eq!(written(&f), format!("3{words}"));
    draw(&f, 3, words);
    assert_eq!(written(&f), format!("3{words}\x1b[Z"));
}

#[test]
fn change_goes_to_that_row_and_gives_the_terminal_the_keys() {
    let (f, tab) = asked();
    f.h.comp.invoke_panel_plan_change();
    assert_eq!(written(&f), "3");
    draw(&f, 3, CHANGE);
    assert_eq!(written(&f), "3");
    assert!(open(&f, &tab), "the plan stays in sight");
    assert!(!f.h.comp.get_panel_has_focus());
}

#[test]
fn no_step_left_cannot_start_and_space_toggles() {
    let (f, _) = asked();
    let c = &f.h.comp;
    for _ in 0..3 {
        c.invoke_panel_plan_key("down".into());
        c.invoke_panel_plan_key("space".into());
    }
    assert_eq!(c.get_panel_sub(), "0 of 3 steps");
    assert!(!c.get_panel_plan_can_start());
    c.invoke_panel_plan_start();
    assert_eq!(written(&f), "");
}

#[test]
fn a_plan_without_a_question_or_without_steps_opens_nothing() {
    let (f, tab) = started();
    came(&f, &tab, "Just do it.");
    draw(&f, 1, CHANGE);
    assert!(!open(&f, &tab), "no list of steps");
    show(&f, "");
    came(&f, &tab, PLAN);
    f.clock.set(f.clock.get() + 6_000);
    step(&f);
    draw(&f, 1, CHANGE);
    assert!(!open(&f, &tab), "the report was for another moment");
}

#[test]
fn a_new_plan_that_cannot_be_shown_ends_the_old_one() {
    let (f, tab) = asked();
    came(&f, &tab, "");
    assert!(!open(&f, &tab));
    draw(&f, 1, CHANGE);
    assert!(
        !open(&f, &tab),
        "the new question is not about the old plan"
    );
    f.h.comp.invoke_panel_plan_start();
    assert_eq!(written(&f), "");
}

#[test]
fn the_panel_shows_again_what_it_showed_before() {
    let (f, tab) = started();
    assert!(
        f.ctl
            .borrow_mut()
            .panels
            .show(&tab, PanelKind::Files, "files")
    );
    came(&f, &tab, PLAN);
    draw(&f, 1, CHANGE);
    assert!(open(&f, &tab));
    show(&f, "working");
    f.clock.set(f.clock.get() + 1_000);
    step(&f);
    let c = f.ctl.borrow();
    assert_eq!(
        c.panels.open_panel(&tab),
        Some((&PanelKind::Files, "files"))
    );
}

#[test]
fn a_web_page_keeps_its_panel() {
    let (f, tab) = started();
    assert!(
        f.ctl
            .borrow_mut()
            .panels
            .show(&tab, PanelKind::Web, "https://example.com/")
    );
    came(&f, &tab, PLAN);
    draw(&f, 1, CHANGE);
    assert!(!open(&f, &tab));
}

/// A chat has its own card for a plan: the terminal behind it gets no key, and no panel opens for it.
#[test]
fn a_tab_that_becomes_a_chat_has_no_plan_panel() {
    let (f, tab) = asked();
    f.ctl.borrow_mut().set_chat_tab(&tab, true);
    assert!(!open(&f, &tab));
    f.h.comp.invoke_panel_plan_start();
    came(&f, &tab, PLAN);
    step(&f);
    assert!(!open(&f, &tab));
    assert_eq!(written(&f), "");
}
