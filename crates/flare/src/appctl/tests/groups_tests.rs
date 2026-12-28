//! The sidebar's groups by computer, a tab named in place and the menu of the empty space (2026-12-26), in the real
//! window with real clicks and keys.

use slint::Model;
use slint::platform::{Key, PointerEventButton};

use super::claude_sessions_tests::{idle_claude, working};
use super::*;
use crate::TabRow;
use crate::e2e_probes::vertical::{card_rect, card_tops, group_slots};
use crate::machines::Machine;
use crate::menus_ui::{
    COMPUTER_ICON_PREFIX, COMPUTER_RENAME, FIND_SESSION, HIDE_SIDEBAR, REOPEN_TAB, SECOND_LINE,
    SETTINGS, TAB_RENAME,
};
use flare_settings::quick_view::set_quickview_on;
use flare_settings::sidebar::{folded_computers, set_computer_folded};
use flare_tabs::tabs::Os;

fn machine(id: &str, name: &str, kind: Os) -> Machine {
    Machine {
        id: id.into(),
        name: name.into(),
        kind: Some(kind),
        ssh: id.into(),
        flare: "flare".into(),
        ..Machine::default()
    }
}

fn sidebar(opts: Opts, prep: impl FnOnce(&PrefStore)) -> Fx {
    let f = fx_with_prefs(opts, |p| {
        set_sidebar_mode_stored(p, SidebarMode::Open);
        set_quickview_on(p, false);
        prep(p);
    });
    f.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![
        machine("mac", "Mac Mini", Os::Mac),
        machine("office", "Office", Os::Pc),
    ]));
    settle(&f);
    f
}

fn settle(f: &Fx) {
    f.pump();
    f.h.advance(300);
    f.h.render();
}

/// Two tabs here, two on the Mac Mini, one on Office; the last local one in front.
fn grouped() -> (Fx, Vec<String>) {
    let f = sidebar(Opts::default(), |_| {});
    f.start_restore_and_wait();
    let mut ids = f.open_tabs(&["C:\\a", "C:\\b"]);
    for (m, cwd) in [("mac", "/x"), ("mac", "/y"), ("office", "C:\\o")] {
        ids.push(f.ctl.borrow_mut().open_remote(m, cwd, None, false));
    }
    settle(&f);
    (f, ids)
}

fn rows(f: &Fx) -> Vec<TabRow> {
    f.h.comp.get_tab_rows().iter().collect()
}

/// The headers drawn: name, folded, count.
fn heads(f: &Fx) -> Vec<(String, bool, i32)> {
    rows(f)
        .iter()
        .filter(|r| r.head == 1)
        .map(|r| (r.head_name.to_string(), r.head_folded, r.head_count))
        .collect()
}

fn head_centre(f: &Fx, name: &str) -> (f32, f32) {
    let rows = rows(f);
    let i = rows.iter().position(|r| r.head_name == name).expect(name);
    (100.0, group_slots(&rows, 1.0)[i].head as f32 + 15.0)
}

fn card_of(f: &Fx, id: &str) -> (f32, f32, f32, f32) {
    let rows = rows(f);
    let i = rows.iter().position(|r| r.id == id).unwrap();
    card_rect(card_tops(&rows, 1.0)[i], f.h.comp.get_sidebar_width())
}

fn front(f: &Fx) -> String {
    f.ctl.borrow().front_id().unwrap()
}

fn order(f: &Fx) -> Vec<String> {
    rows(f).iter().map(|r| r.id.to_string()).collect()
}

fn here() -> &'static str {
    crate::tab_groups::here().0
}

/// The menu's row whose pick is `path`, picked.
fn pick_path(f: &Fx, path: &str) {
    let at = {
        let c = f.ctl.borrow();
        let rows = &c.menu.as_ref().expect("a menu").rows;
        rows.iter().position(|(_, p)| p == path).expect(path)
    };
    f.h.comp.invoke_menu_picked(at as i32);
    settle(f);
}

fn type_keys(f: &Fx, text: &str) {
    f.h.key_text(text);
    f.pump();
}

fn escape() -> String {
    char::from(Key::Escape).to_string()
}

fn begin(f: &Fx, id: &str) {
    f.ctl.borrow_mut().open_tab_menu(id, 60.0, 200.0);
    settle(f);
    pick_path(f, TAB_RENAME);
    assert_eq!(f.h.comp.get_rename_id(), id);
}

fn label(f: &Fx, id: &str) -> String {
    let r = rows(f).into_iter().find(|r| r.id == id).unwrap();
    r.label.to_string()
}

#[test]
fn headers_come_with_the_second_computer_and_go_with_its_last_tab() {
    let f = sidebar(Opts::default(), |_| {});
    let ids = f.open_tabs(&["C:\\a", "C:\\b"]);
    settle(&f);
    assert!(heads(&f).is_empty());
    let x = f.ctl.borrow_mut().open_remote("mac", "/x", None, false);
    settle(&f);
    assert_eq!(
        heads(&f),
        [(here().into(), false, 2), ("Mac Mini".into(), false, 1)]
    );
    assert_eq!(front(&f), ids[1], "a tab behind stays behind");
    // A click finds each card under the headers.
    for id in [&ids[0], &x, &ids[1]] {
        let (cx, cy, _, h) = card_of(&f, id);
        f.h.click(cx + 60.0, cy + h / 2.0);
        settle(&f);
        assert_eq!(&front(&f), id);
    }
    // The next local tab joins its group.
    let c = f.ctl.borrow_mut().open_folder("C:\\c");
    settle(&f);
    assert_eq!(order(&f), [&ids[0], &ids[1], &c, &x].map(String::clone));
    f.ctl.borrow_mut().close_now(&x);
    settle(&f);
    assert!(heads(&f).is_empty());
    assert!(rows(&f).iter().all(|r| !r.grouped && r.head == 0));
}

#[test]
fn a_click_on_a_header_folds_the_group_and_is_remembered() {
    let (f, ids) = grouped();
    let (x, y) = head_centre(&f, "Mac Mini");
    f.h.click(x, y);
    settle(&f);
    assert_eq!(folded_computers(&f.prefs), ["mac"]);
    assert_eq!(heads(&f)[1], ("Mac Mini".into(), true, 2));
    assert_eq!(front(&f), ids[1], "a fold changes no front tab");
    // Office moved up to stand right under the folded header.
    let (_, office) = head_centre(&f, "Office");
    assert_eq!(office - y, 41.0, "the header, its gap and the line");
    f.h.click(x, office);
    settle(&f);
    assert_eq!(folded_computers(&f.prefs), ["mac", "office"]);
    let (_, y) = head_centre(&f, "Mac Mini");
    f.h.click(x, y);
    settle(&f);
    assert_eq!(folded_computers(&f.prefs), ["office"]);
}

/// Assistive technology folds a group with no press before it: the name typed in it is kept and gives the keys back.
#[test]
fn a_fold_ends_the_typing_of_a_name_in_the_group() {
    let (f, ids) = grouped();
    begin(&f, &ids[0]);
    type_keys(&f, "Logs");
    f.h.comp.invoke_side_head_fold("".into());
    settle(&f);
    assert_eq!(f.h.comp.get_rename_id(), "");
    assert!(!f.h.comp.get_chrome_has_focus());
    assert_eq!(label(&f, &ids[0]), "Logs");
}

#[test]
fn a_folded_header_says_what_its_tabs_say_and_that_the_front_one_is_inside() {
    let (f, ids) = grouped();
    idle_claude(&f, "C:\\a");
    working(&f, "C:\\a");
    f.ctl.borrow_mut().fold_group("");
    settle(&f);
    let head = rows(&f)[0].clone();
    assert!(head.head_folded && head.head_front);
    assert_eq!(head.head_marks, crate::tab_groups::MARK_WORKING);
    // Ctrl+Tab still reaches every tab, the folded ones too.
    let mut seen = vec![front(&f)];
    for _ in 0..4 {
        f.key(ctrl("Tab", "Tab"));
        seen.push(front(&f));
    }
    seen.sort();
    let mut all = ids.clone();
    all.sort();
    assert_eq!(seen, all);
    assert_eq!(folded_computers(&f.prefs), [""], "no key opened a group");
    // A new tab in front opens its group.
    f.ctl.borrow_mut().open_folder("C:\\new");
    settle(&f);
    assert!(folded_computers(&f.prefs).is_empty());
}

#[test]
fn a_header_drag_moves_its_group_and_a_tab_stays_in_its_own() {
    let (f, ids) = grouped();
    let (x, y) = head_centre(&f, "Mac Mini");
    f.h.press(x, y, PointerEventButton::Left);
    for step in 1..=20 {
        f.h.move_to(x, y - step as f32 * 10.0);
        f.pump();
    }
    assert!(f.h.comp.get_carrying());
    f.h.release(x, y - 200.0, PointerEventButton::Left);
    settle(&f);
    let names: Vec<String> = heads(&f).into_iter().map(|h| h.0).collect();
    assert_eq!(names, ["Mac Mini", here(), "Office"]);
    let want = [&ids[2], &ids[3], &ids[0], &ids[1], &ids[4]].map(String::clone);
    assert_eq!(order(&f), want);
    assert!(folded_computers(&f.prefs).is_empty(), "a drag is no click");
    // The first tab of the Mac's, carried far down, ends as the last of its group.
    let (cx, cy, _, h) = card_of(&f, &ids[2]);
    f.h.press(cx + 40.0, cy + h / 2.0, PointerEventButton::Left);
    for step in 1..=40 {
        f.h.move_to(cx + 40.0, cy + h / 2.0 + step as f32 * 10.0);
        f.pump();
    }
    f.h.release(cx + 40.0, cy + h / 2.0 + 400.0, PointerEventButton::Left);
    settle(&f);
    let want = [&ids[3], &ids[2], &ids[0], &ids[1], &ids[4]].map(String::clone);
    assert_eq!(order(&f), want);
}

#[test]
fn a_header_says_offline_while_its_computer_does_not_answer() {
    let (f, ids) = grouped();
    let live = flare_term::remote_pty::RemoteLive::default();
    f.ctl
        .borrow_mut()
        .model_mut()
        .set_remote_live(&ids[2], live.clone());
    live.set_silent(true);
    f.ctl.borrow_mut().on_msg(UiMsg::HostWake);
    settle(&f);
    let offline = |f: &Fx| -> Vec<String> {
        rows(f)
            .iter()
            .filter(|r| r.head_offline)
            .map(|r| r.head_name.to_string())
            .collect()
    };
    assert_eq!(offline(&f), ["Mac Mini"]);
    // The folder menu's flyout says the same.
    f.ctl.borrow_mut().open_folder_menu(212.0, 400.0, 434.0);
    let c = f.h.comp.get_menu_rows();
    let hints: Vec<(String, String)> = c
        .iter()
        .filter(|r| r.parent == 0)
        .map(|r| (r.label.to_string(), r.hint.to_string()))
        .collect();
    assert_eq!(
        hints,
        [
            ("Mac Mini".into(), "Offline".into()),
            ("Office".into(), String::new())
        ]
    );
    f.ctl.borrow_mut().close_menu();
    live.set_silent(false);
    f.ctl.borrow_mut().on_msg(UiMsg::HostWake);
    settle(&f);
    assert!(offline(&f).is_empty());
}

#[test]
fn a_find_shows_the_matches_of_folded_groups() {
    let (f, ids) = grouped();
    set_computer_folded(&f.prefs, "mac", true);
    f.h.comp.invoke_focus_sidebar_find();
    type_keys(&f, "y");
    settle(&f);
    assert_eq!(heads(&f), [("Mac Mini".into(), false, 2)]);
    let (cx, cy, _, h) = card_of(&f, &ids[3]);
    f.h.click(cx + 60.0, cy + h / 2.0);
    settle(&f);
    assert_eq!(front(&f), ids[3]);
}

/// Tabs saved in a mixed order (before the groups) come back grouped, each with its own agent.
#[test]
fn a_mixed_saved_order_comes_back_grouped_with_each_tabs_agent() {
    let f = sidebar(
        Opts {
            saved: vec![
                ("C:\\a", None),
                ("/x", None),
                ("C:\\b", Some(AgentKind::Claude)),
            ],
            saved_remote: vec![1],
            active: 2,
            ..Opts::default()
        },
        |_| {},
    );
    f.start_restore_and_wait();
    settle(&f);
    assert_eq!(f.cwds(), ["C:\\a", "C:\\b", "/x"]);
    assert_eq!(heads(&f).len(), 2);
    let r = rows(&f);
    assert!(r[1].active, "the saved front tab is in front");
    let c = f.ctl.borrow();
    let agents: Vec<bool> = c
        .model()
        .state
        .tabs
        .iter()
        .map(|t| c.model().has_agent(&t.id))
        .collect();
    assert_eq!(agents, [false, true, false]);
}

#[test]
fn a_right_click_on_the_empty_space_opens_its_menu() {
    let f = sidebar(Opts::default(), |_| {});
    f.open_tabs(&["C:\\a"]);
    settle(&f);
    f.h.right_click(100.0, 400.0);
    settle(&f);
    assert!(f.h.comp.get_menu_open() && f.h.comp.get_menu_calm());
    let labels: Vec<String> =
        f.h.comp
            .get_menu_rows()
            .iter()
            .filter(|r| r.parent < 0)
            .map(|r| r.label.to_string())
            .collect();
    assert_eq!(
        labels,
        [
            crate::menus_ui::NEW_TAB,
            CHOOSE_FOLDER,
            REOPEN_TAB,
            SECOND_LINE,
            HIDE_SIDEBAR,
            SETTINGS
        ]
    );
    pick_path(&f, &format!("{ROW_LINE}branch"));
    assert_eq!(
        flare_settings::tab_line::tab_line(&f.prefs),
        flare_settings::tab_line::TabLine::Branch
    );
    f.h.right_click(100.0, 400.0);
    settle(&f);
    pick_path(&f, ROW_SIDEBAR);
    assert_eq!(sidebar_mode(&f.prefs), SidebarMode::Collapsed);
    f.ctl.borrow_mut().open_space_menu(100.0, 400.0);
    let shows = |l: &str| f.h.comp.get_menu_rows().iter().any(|r| r.label == l);
    assert!(shows(crate::menus_ui::SHOW_SIDEBAR));
    pick_path(&f, ROW_SETTINGS);
    assert!(rows(&f).iter().any(|r| r.settings && r.active));
    // The history's row opens the session search.
    f.ctl.borrow_mut().open_folder_menu(212.0, 400.0, 434.0);
    assert!(shows(FIND_SESSION));
    pick_path(&f, ROW_FIND_SESSION);
    assert!(f.h.comp.get_overlay_open());
}

#[test]
fn a_name_is_typed_in_the_row_and_enter_keeps_it() {
    let f = sidebar(Opts::default(), |_| {});
    let ids = f.open_tabs(&["C:\\a", "C:\\b"]);
    settle(&f);
    f.wait_made("C:\\b");
    begin(&f, &ids[1]);
    assert!(f.h.comp.get_chrome_has_focus(), "the keys are the field's");
    assert_eq!(f.h.comp.get_rename_text(), "b");
    // Everything is selected, so the first key replaces the name.
    type_keys(&f, "Server logs");
    assert_eq!(f.h.comp.get_rename_text(), "Server logs");
    type_keys(&f, "\n");
    settle(&f);
    assert_eq!(f.h.comp.get_rename_id(), "");
    assert_eq!(label(&f, &ids[1]), "Server logs");
    assert!(!f.h.comp.get_chrome_has_focus(), "the terminal has them");
    f.drain_writes();
    let shell = f.shell_of_tab(&ids[1]).unwrap();
    let wrote = String::from_utf8_lossy(&shell.written()).to_string();
    assert!(
        !wrote.contains("Server") && !wrote.contains('\r'),
        "{wrote:?}"
    );
    // Saved with the tab.
    let saved = f.ctl.borrow().model().saved();
    assert_eq!(saved.tabs[1].name.as_deref(), Some("Server logs"));
    assert_eq!(saved.tabs[0].name, None);
    // The folder moves on: the name stays.
    f.ctl.borrow_mut().model_mut().set_cwd(&ids[1], "C:\\other");
    f.ctl.borrow_mut().refresh();
    assert_eq!(label(&f, &ids[1]), "Server logs");
    // An empty name gives the automatic one back.
    begin(&f, &ids[1]);
    type_keys(&f, "\u{8}\n");
    settle(&f);
    assert_eq!(label(&f, &ids[1]), "other");
}

#[test]
fn escape_leaves_the_name_and_a_press_elsewhere_keeps_it() {
    let f = sidebar(Opts::default(), |_| {});
    let ids = f.open_tabs(&["C:\\a", "C:\\b"]);
    settle(&f);
    begin(&f, &ids[0]);
    type_keys(&f, "nope");
    type_keys(&f, &escape());
    settle(&f);
    assert_eq!(f.h.comp.get_rename_id(), "");
    assert_eq!(label(&f, &ids[0]), "a");
    assert_eq!(front(&f), ids[1], "renaming brings no tab to the front");

    begin(&f, &ids[0]);
    type_keys(&f, "one");
    f.ctl.borrow_mut().on_cursor(700.0, 400.0);
    f.ctl.borrow_mut().on_pointer_down();
    settle(&f);
    assert_eq!(label(&f, &ids[0]), "one");
    // A press in the field goes on with it; one on another card keeps the name.
    begin(&f, &ids[0]);
    type_keys(&f, "two");
    let (cx, cy, _, _) = card_of(&f, &ids[0]);
    f.ctl.borrow_mut().on_cursor(cx + 50.0, cy + 14.0);
    f.ctl.borrow_mut().on_pointer_down();
    assert_eq!(f.h.comp.get_rename_id(), ids[0]);
    let (cx, cy, _, h) = card_of(&f, &ids[1]);
    f.h.click(cx + 60.0, cy + h / 2.0);
    settle(&f);
    assert_eq!(f.h.comp.get_rename_id(), "");
    assert_eq!(label(&f, &ids[0]), "two");
    // A name left as it was stays automatic.
    begin(&f, &ids[1]);
    type_keys(&f, "\n");
    assert!(f.ctl.borrow().model().name_of(&ids[1]).is_none());
    // Also when the folder moved on while the field was open.
    begin(&f, &ids[1]);
    f.ctl.borrow_mut().model_mut().set_cwd(&ids[1], "C:\\other");
    f.ctl.borrow_mut().refresh();
    type_keys(&f, "\n");
    settle(&f);
    assert!(f.ctl.borrow().model().name_of(&ids[1]).is_none());
    assert_eq!(label(&f, &ids[1]), "other");
}

#[test]
fn a_reopened_tab_has_its_name_and_a_closed_one_ends_the_typing() {
    let f = sidebar(Opts::default(), |_| {});
    let ids = f.open_tabs(&["C:\\a", "C:\\b"]);
    settle(&f);
    begin(&f, &ids[1]);
    type_keys(&f, "Logs\n");
    f.ctl.borrow_mut().close_now(&ids[1]);
    settle(&f);
    f.ctl.borrow_mut().reopen_closed_tab();
    f.pump_until("the tab", |f| f.rows() == 2);
    settle(&f);
    assert_eq!(rows(&f)[1].label, "Logs");
    begin(&f, &ids[0]);
    f.ctl.borrow_mut().close_now(&ids[0]);
    settle(&f);
    assert_eq!(f.h.comp.get_rename_id(), "");
}

/// The whole way by hand: a right-click on the tab, then the row by the pointer or by the keys. The menu that closes
/// takes no key from the field.
#[test]
fn rename_by_the_pointer_and_by_the_keys_leaves_the_field_with_the_keys() {
    let f = sidebar(Opts::default(), |_| {});
    let ids = f.open_tabs(&["C:\\a", "C:\\b"]);
    settle(&f);
    f.wait_made("C:\\b");
    for (by_keys, name) in [(false, "Pointer"), (true, "Keys")] {
        let (cx, cy, _, h) = card_of(&f, &ids[1]);
        f.h.right_click(cx + 60.0, cy + h / 2.0);
        settle(&f);
        assert!(f.h.comp.get_menu_open());
        if by_keys {
            let down = char::from(Key::DownArrow).to_string();
            // New tab here, New worktree tab, Rename tab.
            type_keys(&f, &format!("{down}{down}{down}\n"));
        } else {
            let x = f.h.comp.get_menu_panel_x() + 40.0;
            f.h.click(x, calm_row_top(&f, "Rename tab") + 14.0);
        }
        settle(&f);
        assert!(!f.h.comp.get_menu_open());
        assert_eq!(f.h.comp.get_rename_id(), ids[1], "{name}");
        type_keys(&f, name);
        settle(&f);
        assert_eq!(f.h.comp.get_rename_text(), name);
        type_keys(&f, "\n");
        settle(&f);
        assert_eq!(label(&f, &ids[1]), name);
    }
    f.drain_writes();
    let wrote = f.shell_of_tab(&ids[1]).unwrap().written();
    assert!(wrote.is_empty(), "{wrote:?}");
}

#[test]
fn a_name_alone_is_written_to_the_file_and_found_by_find() {
    let f = sidebar(Opts::default(), |_| {});
    f.start_restore_and_wait();
    let ids = f.open_tabs(&["C:\\a", "C:\\b"]);
    settle(&f);
    let file = f.dir.path().join("tabs.json");
    let read = || std::fs::read_to_string(&file).unwrap_or_default(); // sync-ok: test code only
    f.pump_until("the tabs on the disk", |_| read().contains("C:\\\\b"));
    begin(&f, &ids[0]);
    type_keys(&f, "Server logs\n");
    settle(&f);
    f.pump_until("the name on the disk", |_| read().contains("Server logs"));
    let back = TabsStore::new(file.clone(), Duration::from_millis(30)).load(); // sync-ok: test code only
    let model = flare_tabs::model::TabModel::boot(&back, 0);
    assert_eq!(model.labels(), ["Server logs", "b"]);

    f.h.comp.invoke_focus_sidebar_find();
    type_keys(&f, "logs");
    settle(&f);
    let kept: Vec<bool> = rows(&f).iter().map(|r| r.kept).collect();
    assert_eq!(kept, [true, false]);
}

/// With the quick view on, a press still finds each header and card, and the view keeps its place.
#[test]
fn the_quick_view_keeps_its_place_over_groups_and_folds() {
    let f = sidebar(Opts::default(), |p| set_quickview_on(p, true));
    let ids = f.open_tabs(&["C:\\a", "C:\\b"]);
    settle(&f);
    let place = |f: &Fx| {
        let c = &f.h.comp;
        assert!(c.get_quick_visible());
        (c.get_quick_card_y(), c.get_quick_card_h())
    };
    let alone = place(&f);
    let x = f.ctl.borrow_mut().open_remote("mac", "/x", None, false);
    settle(&f);
    assert_eq!(place(&f), alone);
    let (hx, hy) = head_centre(&f, here());
    f.h.click(hx, hy);
    settle(&f);
    assert_eq!(heads(&f)[0], (here().into(), true, 2));
    assert_eq!(place(&f), alone);
    let (cx, cy, _, h) = card_of(&f, &x);
    f.h.click(cx + 60.0, cy + h / 2.0);
    settle(&f);
    assert_eq!(front(&f), x);
    f.ctl.borrow_mut().close_now(&x);
    settle(&f);
    assert_eq!(front(&f), ids[1]);
    assert_eq!(place(&f), alone);
}

#[test]
fn a_name_still_in_its_field_is_saved_when_the_app_ends() {
    for sign_out in [false, true] {
        let f = sidebar(Opts::default(), |_| {});
        f.start_restore_and_wait();
        let ids = f.open_tabs(&["C:\\a", "C:\\b"]);
        settle(&f);
        begin(&f, &ids[0]);
        type_keys(&f, "Logs");
        if sign_out {
            f.ctl.borrow_mut().hold_for_session_end();
        } else {
            f.ctl.borrow_mut().finish();
        }
        let raw = std::fs::read_to_string(f.dir.path().join("tabs.json")).expect("the file"); // sync-ok: test code only
        let saved = flare_tabs::restore::parse_tabs(&raw);
        assert_eq!(saved.tabs[0].name.as_deref(), Some("Logs"), "{sign_out}");
    }
}

/// Rule 1236: the only tab of its computer goes back to its old place, and its group with it.
#[test]
fn a_reopened_tab_that_was_alone_brings_its_group_back_to_its_place() {
    let (f, ids) = grouped();
    f.ctl.borrow_mut().model_mut().move_group(Some("office"), 0);
    f.ctl.borrow_mut().refresh();
    settle(&f);
    let names = |f: &Fx| -> Vec<String> { heads(f).into_iter().map(|h| h.0).collect() };
    let before = names(&f);
    assert_eq!(before[0], "Office");
    f.ctl.borrow_mut().close_now(&ids[4]);
    settle(&f);
    f.ctl.borrow_mut().reopen_closed_tab();
    f.pump_until("the tab", |f| f.rows() == 5);
    settle(&f);
    assert_eq!(names(&f), before);
}

/// Rule 2000: a folder the app was started with is a new tab in front too.
#[test]
fn a_launch_folder_opens_its_folded_group() {
    let f = sidebar(
        Opts {
            saved: vec![("C:\\a", None), ("/x", None)],
            saved_remote: vec![1],
            launch: vec!["D:\\x".to_string()],
            ..Opts::default()
        },
        |p| {
            set_computer_folded(p, "", true);
            set_computer_folded(p, "mac", true);
        },
    );
    f.start_restore_and_wait();
    settle(&f);
    let folded = folded_computers(&f.prefs);
    assert!(!folded.iter().any(|k| k.is_empty()), "{folded:?}");
    assert_eq!(folded.len(), 1, "the other group stays folded");
}

/// A right-click on the header of `name`, and the pick of `action` in its menu.
fn head_pick(f: &Fx, name: &str, action: &str) {
    let (x, y) = head_centre(f, name);
    f.h.right_click(x, y);
    settle(f);
    assert!(f.h.comp.get_menu_open() && f.h.comp.get_menu_calm());
    pick_path(f, action);
}

fn logo(f: &Fx, name: &str) -> i32 {
    let r = rows(f).into_iter().find(|r| r.head_name == name);
    r.expect(name).head_logo
}

/// `FLARE_SAVE_RECENT_PNG=<dir>` saves the window.
fn save(f: &Fx, what: &str) {
    if let Ok(dir) = std::env::var("FLARE_SAVE_RECENT_PNG") {
        let path = std::path::Path::new(&dir).join(format!("computer-{what}.png"));
        f.h.render().save_png(&path).unwrap();
    }
}

/// Max, 2026-12-26: "I want to be able to rename the device".
#[test]
fn a_computer_is_renamed_in_its_header() {
    let (f, ids) = grouped();
    head_pick(&f, "Mac Mini", COMPUTER_RENAME);
    assert_eq!(f.h.comp.get_rename_id(), "computer:mac");
    assert_eq!(f.h.comp.get_rename_text(), "Mac Mini");
    assert!(f.h.comp.get_chrome_has_focus(), "the keys are the field's");
    save(&f, "rename");
    type_keys(&f, "Studio\n");
    settle(&f);
    let names = |f: &Fx| -> Vec<String> { heads(f).into_iter().map(|h| h.0).collect() };
    assert_eq!(names(&f), [here(), "Studio", "Office"]);
    assert_eq!(f.h.comp.get_rename_id(), "");
    assert!(!f.h.comp.get_chrome_has_focus(), "the terminal has them");
    // Its tabs, and the machine the menus and Settings read, say the same.
    {
        let c = f.ctl.borrow();
        assert_eq!(c.model().remote_of(&ids[2]).unwrap().name, "Studio");
        assert_eq!(c.machines()[0].own_name.as_deref(), Some("Mac Mini"));
    }
    assert_eq!(front(&f), ids[1], "no tab came to the front");
    assert!(folded_computers(&f.prefs).is_empty(), "and nothing folded");
    // Escape leaves it; an emptied name gives its own one back.
    head_pick(&f, "Studio", COMPUTER_RENAME);
    type_keys(&f, "nope");
    type_keys(&f, &escape());
    settle(&f);
    assert_eq!(names(&f)[1], "Studio");
    head_pick(&f, "Studio", COMPUTER_RENAME);
    type_keys(&f, "\u{8}\n");
    settle(&f);
    assert_eq!(names(&f)[1], "Mac Mini");
}

/// This computer too: the name is kept in the preferences. A press elsewhere keeps what was typed, one in the field does
/// not end it.
#[test]
fn this_computer_is_renamed_too() {
    let (f, _) = grouped();
    head_pick(&f, here(), COMPUTER_RENAME);
    type_keys(&f, "Desk");
    let (_, y) = head_centre(&f, here());
    f.ctl.borrow_mut().on_cursor(100.0, y);
    f.ctl.borrow_mut().on_pointer_down();
    assert_eq!(f.h.comp.get_rename_id(), "computer:");
    f.ctl.borrow_mut().on_cursor(700.0, 400.0);
    f.ctl.borrow_mut().on_pointer_down();
    settle(&f);
    assert_eq!(heads(&f)[0].0, "Desk");
    assert_eq!(flare_settings::sidebar::here_name(&f.prefs), "Desk");
    assert_eq!(f.ctl.borrow().here_label().0, "Desk");
    // Its own name typed again is no name of its own.
    head_pick(&f, "Desk", COMPUTER_RENAME);
    type_keys(&f, here());
    type_keys(&f, "\n");
    settle(&f);
    assert_eq!(heads(&f)[0].0, here());
    assert_eq!(flare_settings::sidebar::here_name(&f.prefs), "");
}

#[test]
fn a_computers_icon_is_picked_in_its_headers_menu() {
    use crate::computer_look::ComputerIcon;
    let (f, ids) = grouped();
    let pick = |name: &str, i: Option<ComputerIcon>| {
        let word = i.map_or("", ComputerIcon::word);
        head_pick(&f, name, &format!("{COMPUTER_ICON_PREFIX}{word}"));
    };
    let own = crate::tab_groups::here().1;
    assert_eq!((logo(&f, here()), logo(&f, "Mac Mini")), (own, 1));
    pick("Mac Mini", Some(ComputerIcon::MiniPc));
    pick("Office", Some(ComputerIcon::Server));
    pick(here(), Some(ComputerIcon::Desktop));
    assert_eq!(logo(&f, "Mac Mini"), ComputerIcon::MiniPc.code());
    assert_eq!(logo(&f, "Office"), ComputerIcon::Server.code());
    assert_eq!(logo(&f, here()), ComputerIcon::Desktop.code());
    assert_eq!(f.ctl.borrow().here_label().1, "desktop");
    let row = |f: &Fx| rows(f).into_iter().find(|r| r.id == ids[2]).unwrap();
    assert_eq!(row(&f).machine, ComputerIcon::MiniPc.code());
    // The menu with its list of icons, for the eye.
    let (x, y) = head_centre(&f, "Office");
    f.h.right_click(x, y);
    settle(&f);
    let (mx, my) = (f.h.comp.get_menu_x(), f.h.comp.get_menu_y());
    f.h.move_to(mx + 40.0, my + 45.0);
    settle(&f);
    assert_eq!(f.h.comp.get_menu_open_sub(), 1, "the icons are beside it");
    save(&f, "icons");
    f.ctl.borrow_mut().close_menu();
    // Automatic is the system's logo again.
    pick("Mac Mini", None);
    pick(here(), None);
    assert_eq!((logo(&f, here()), logo(&f, "Mac Mini")), (own, 1));
}

/// A machine taken out of the list keeps its open tabs, and has no menu: there is nothing left to name.
#[test]
fn a_header_of_a_removed_machine_has_no_menu() {
    let (f, _) = grouped();
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Machines(vec![machine("office", "Office", Os::Pc)]));
    settle(&f);
    let (x, y) = head_centre(&f, "Mac Mini");
    f.h.right_click(x, y);
    settle(&f);
    assert!(!f.h.comp.get_menu_open());
}

/// The Settings part, not in front, so a notice can show.
fn with_settings(f: &Fx) {
    let post: Post = {
        let q = f.q.clone();
        Arc::new(move |m| q.lock().unwrap().push_back(m))
    };
    let clock = f.clock.clone();
    let deps = crate::settings_scene::deps(&f.prefs, post, Rc::new(move || clock.get()));
    let settings = crate::settings_ctl::SettingsCtl::new(&f.h.comp, deps);
    f.ctl.borrow_mut().set_settings(settings);
    settle(f);
}

/// A rename that cannot be saved (rule 2033): the computer looks as before both quick changes, the other one stays, and
/// the reason shows with Settings closed.
#[test]
fn a_name_that_cannot_be_saved_goes_back_with_a_notice() {
    let (f, _) = grouped();
    with_settings(&f);
    let b = f.h.comp.global::<crate::SettingsBridge>();
    head_pick(&f, "Mac Mini", COMPUTER_RENAME);
    type_keys(&f, "Studio\n");
    settle(&f);
    head_pick(&f, "Studio", COMPUTER_RENAME);
    type_keys(&f, "Attic\n");
    settle(&f);
    let names = |f: &Fx| -> Vec<String> { heads(f).into_iter().map(|h| h.0).collect() };
    assert_eq!(names(&f), [here(), "Attic", "Office"]);
    let failed = || UiMsg::MachineUnsaved {
        id: "mac".into(),
        line: "machines.json could not be read".into(),
    };
    for _ in 0..2 {
        f.ctl.borrow_mut().on_msg(failed());
        settle(&f);
        assert_eq!(names(&f), [here(), "Mac Mini", "Office"]);
    }
    assert_eq!(f.ctl.borrow().machines().len(), 2);
    assert!(b.get_notice_open(), "Settings is closed and it shows");
    assert_eq!(b.get_notice_text(), "machines.json could not be read");
    // Enter closes it, and the terminal has the keys again.
    type_keys(&f, "\n");
    settle(&f);
    assert!(!b.get_notice_open());
    assert!(!f.h.comp.get_chrome_has_focus());
}
