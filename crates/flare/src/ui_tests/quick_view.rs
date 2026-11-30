//! Component tests for the sidebar quick view (issue #354, rules 1403 to 1406), headless: the card's place between the
//! plugin sections and the foot, its ticks and tones, when it hides, its click and keys, and the popover's keys and
//! presses, and its foot with the account source (rules 1408 to 1411). With `FLARE_QUICKVIEW_SHOTS=<folder>` the
//! screenshot test saves the card (Ticks and Dials) and the open popover at 100 and 150 percent.

use std::cell::RefCell;
use std::rc::Rc;

use slint::platform::{Key, PointerEventButton};
use slint::{ModelRc, SharedString, VecModel};

use crate::quick_items::{self as qi, AccountNote, Facts};
use crate::ui_harness::{Frame, Harness, SCALES};
use crate::usage_api::Failure;
use crate::usage_feed::{Limit, LimitsFrom};
use crate::{
    AppWindow, PluginRow, QuickPick, QuickRow, QuickViewPopoverPreview, TabRow, TabSidebarPreview,
};

const NOW: i64 = 1_796_000_000;
/// The default `Theme.text-soft` (a lit neutral tick) and `Theme.warn`.
const SOFT: [u8; 4] = [194, 191, 181, 255];
const WARN: [u8; 4] = [240, 169, 52, 255];

fn facts() -> Facts {
    Facts {
        now_unix: NOW,
        five_hour: Some(Limit {
            used: 62.0,
            resets_at: NOW + 7800,
        }),
        weekly: Some(Limit {
            used: 84.0,
            resets_at: NOW + 3 * 86_400,
        }),
        context: Some(41.0),
        agents: (2, 5),
        ram: Some((21 << 30, 64 << 30)),
        cpu: Some(0.12),
        limits_at: Some(NOW - 180),
    }
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

const DEFAULTS: [&str; 3] = ["claude.five_hour", "claude.weekly", "claude.context"];

/// The card's rows as the glue makes them, from the mockup's numbers.
fn quick_rows(items: &[&str], dials: bool) -> Vec<QuickRow> {
    qi::card_items(&ids(items), dials, &facts(), &qi::local_fields)
        .iter()
        .map(|i| QuickRow {
            id: i.id.into(),
            label: i.label.into(),
            value: i.value.as_str().into(),
            dial: i.dial.as_str().into(),
            ticks: qi::ticks_on(i.fraction),
            tone: i.tone,
            arc: qi::arc_path(i.fraction).into(),
        })
        .collect()
}

fn tab_rows(n: usize) -> Vec<TabRow> {
    (0..n)
        .map(|i| TabRow {
            id: format!("t{i}").into(),
            label: format!("tab {i}").into(),
            folder: format!("~\\work\\tab{i}").into(),
            active: i == 0,
            kept: true,
            prog: -1.0,
            ..TabRow::default()
        })
        .collect()
}

fn side(scale: f32, tabs: usize, rows: Vec<QuickRow>, look: i32) -> Harness<TabSidebarPreview> {
    let h = Harness::new(scale, 700, 500, move || {
        let c = TabSidebarPreview::new().expect("the preview builds");
        c.set_rows(ModelRc::new(VecModel::from(tab_rows(tabs))));
        c.set_quick_rows(ModelRc::new(VecModel::from(rows)));
        c.set_quick_look(look);
        c.set_quick_shown(true);
        c.set_quick_label("Quick view".into());
        c
    });
    h.advance(0);
    h
}

fn near(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

/// Rule 1403: the card is a fixed-height item right above the foot; the tab list takes the rest.
#[test]
fn the_card_sits_above_the_foot_and_the_tab_list_keeps_the_rest() {
    for s in SCALES {
        let h = side(s, 3, quick_rows(&DEFAULTS, false), 0);
        assert!(h.comp.get_quick_visible(), "scale {s}");
        // 10 padding, three 20 px rows 8 apart, 10 padding.
        let ch = h.comp.get_quick_h();
        assert!(near(ch, 96.0, 1.0), "scale {s}: card {ch}");
        // 8 below the card, then the foot (51).
        let foot = h.comp.get_quick_y() + ch + 8.0;
        assert!(near(foot, 500.0 - 51.0, 1.5), "scale {s}: foot at {foot}");
        // The find box (50) and the list over it.
        let list = h.comp.get_list_h();
        assert!(
            near(list, 500.0 - 50.0 - (ch + 12.0) - 51.0, 2.0),
            "scale {s}: list {list}"
        );
        assert!(near(h.comp.get_quick_x(), 8.0, 0.5));
        assert!(near(h.comp.get_quick_w(), 204.0, 0.5));
    }
    // Dials: one 46 px row.
    let h = side(1.0, 3, quick_rows(&DEFAULTS, true), 1);
    assert!(near(h.comp.get_quick_h(), 66.0, 1.0));
}

/// Rule 1404: hidden while collapsed, switched off (the glue says not shown) or with nothing ticked; then it takes no
/// room.
#[test]
fn the_card_hides_collapsed_switched_off_or_empty() {
    let h = side(1.0, 3, quick_rows(&DEFAULTS, false), 0);
    let with = h.comp.get_list_h();
    h.comp.set_collapsed(true);
    h.advance(0);
    assert!(!h.comp.get_quick_visible(), "collapsed");
    h.comp.set_collapsed(false);
    h.comp.set_quick_shown(false);
    h.advance(0);
    assert!(!h.comp.get_quick_visible(), "switched off");
    assert!(
        near(h.comp.get_list_h(), with + 108.0, 1.0),
        "the list gets the room back"
    );
    h.comp.set_quick_shown(true);
    h.comp
        .set_quick_rows(ModelRc::new(VecModel::from(Vec::<QuickRow>::new())));
    h.advance(0);
    assert!(!h.comp.get_quick_visible(), "nothing ticked");
}

/// Rule 1403: with 30 tabs and the card shown, the list still scrolls to its last row.
#[test]
fn the_tab_list_still_scrolls_with_30_tabs_and_the_card_shown() {
    let h = side(1.0, 30, quick_rows(&DEFAULTS, false), 0);
    let list = h.comp.get_list_h();
    assert!(list > 150.0, "the list keeps the stretch: {list}");
    let content = h.comp.get_list_content_h();
    assert!(
        content > list + 1000.0,
        "30 rows overflow the list: {content}"
    );
    for _ in 0..80 {
        h.wheel(110.0, 200.0, 0.0, -120.0);
        h.advance(16);
    }
    h.advance(500);
    let scroll = h.comp.get_list_scroll();
    assert!(
        near(scroll, -(content - list), 2.0),
        "the list scrolls to its end: {scroll} of {}",
        content - list
    );
    // The card did not move.
    assert!(near(
        h.comp.get_quick_y() + h.comp.get_quick_h() + 8.0,
        449.0,
        1.5
    ));
}

/// Rule 1403: the plugin sections keep their 45 percent with the card shown, and the list keeps a share.
#[test]
fn the_plugin_sections_keep_their_45_percent_with_the_card() {
    let mut plugin = Vec::new();
    for s in 0..6 {
        let sid: SharedString = format!("p{s}/k").into();
        plugin.push(PluginRow {
            kind: 0,
            sid: sid.clone(),
            text: "P".into(),
            check: -1,
            ..PluginRow::default()
        });
        for i in 0..50 {
            plugin.push(PluginRow {
                kind: 1,
                sid: sid.clone(),
                id: format!("i{i}").into(),
                text: "x".into(),
                check: -1,
                ..PluginRow::default()
            });
        }
    }
    let rows = quick_rows(&DEFAULTS, false);
    let h = Harness::new(1.0, 700, 500, move || {
        let c = TabSidebarPreview::new().expect("the preview builds");
        c.set_rows(ModelRc::new(VecModel::from(tab_rows(3))));
        c.set_plugin_rows(ModelRc::new(VecModel::from(plugin)));
        c.set_quick_rows(ModelRc::new(VecModel::from(rows)));
        c.set_quick_shown(true);
        c
    });
    h.advance(0);
    assert!(h.comp.get_sections_h() <= 500.0 * 0.45 + 1.0);
    assert!(h.comp.get_sections_h() > 200.0);
    let list = h.comp.get_list_h();
    let total = 50.0 + list + h.comp.get_sections_h() + h.comp.get_quick_h() + 12.0 + 51.0;
    assert!(near(total, 500.0, 2.0), "{total}");
    assert!(list > 40.0, "the list keeps a share: {list}");
}

/// Rule 1406: 62 % lights 12 neutral ticks; 84 % lights 16 in the warn tone.
#[test]
fn the_ticks_light_in_5_percent_steps_and_turn_warn_at_80() {
    for s in [1.0_f32, 1.5, 2.25] {
        let h = side(s, 3, quick_rows(&DEFAULTS, false), 0);
        let f = h.render();
        // The span: card x 8, padding 10, label 46 and 6 gap; value 32 and 6 gap.
        let x0 = 8.0 + 10.0 + 52.0;
        let w = 204.0 - 20.0 - 52.0 - 38.0;
        let pitch = (w + 2.0) / 20.0;
        let mid = |k: f32| h.phys(x0 + k * pitch + (pitch - 2.0) / 2.0);
        let y_of = |row: f32| h.phys(h.comp.get_quick_y() + 10.0 + row * 28.0 + 10.0);
        let at = |k: f32, row: f32| f.px(mid(k), y_of(row));
        assert!(
            Frame::near(at(11.0, 0.0), SOFT, 8),
            "scale {s}: tick 12 of 62 % {:?}",
            at(11.0, 0.0)
        );
        assert!(
            !Frame::near(at(12.0, 0.0), SOFT, 40),
            "scale {s}: tick 13 of 62 % is unlit"
        );
        assert!(
            Frame::near(at(15.0, 1.0), WARN, 8),
            "scale {s}: tick 16 of 84 % {:?}",
            at(15.0, 1.0)
        );
        assert!(
            !Frame::near(at(16.0, 1.0), WARN, 40),
            "scale {s}: tick 17 of 84 % is unlit"
        );
    }
}

/// Rule 1405: a click, Enter and Space each ask once; the card has no button of its own.
#[test]
fn a_click_enter_or_space_on_the_card_asks_for_the_popover() {
    let h = side(1.0, 3, quick_rows(&DEFAULTS, false), 0);
    let n = Rc::new(RefCell::new(0));
    let k = Rc::clone(&n);
    h.comp.on_quick_clicked(move || *k.borrow_mut() += 1);
    let (x, y) = (110.0, h.comp.get_quick_y() + 30.0);
    h.click(x, y);
    assert_eq!(*n.borrow(), 1);
    h.comp.invoke_focus_quick();
    h.advance(0);
    assert!(h.comp.get_quick_has_focus());
    h.key_text(&char::from(Key::Return).to_string());
    h.key_text(" ");
    assert_eq!(*n.borrow(), 3);
}

/// A narrow sidebar (150 px) draws the ticks as one bar and the dials smaller; nothing overflows the card.
#[test]
fn a_narrow_sidebar_keeps_the_card_inside() {
    for look in [0, 1] {
        let h = side(1.0, 3, quick_rows(&DEFAULTS, look == 1), look);
        h.comp.set_side_width(150.0);
        h.advance(0);
        assert!(near(h.comp.get_quick_w(), 134.0, 0.5));
        let f = h.render();
        // Nothing of the card is drawn past its right edge (css 142) into the panel's margin.
        let panel = f.px(h.phys(146.0), h.phys(h.comp.get_quick_y() + 20.0));
        for y in [20.0, 40.0] {
            let p = f.px(h.phys(146.0), h.phys(h.comp.get_quick_y() + y));
            assert_eq!(p, panel, "look {look}: drawn past the card at y {y}");
        }
    }
}

// ---- the popover ----

struct Pop {
    h: Harness<QuickViewPopoverPreview>,
    said: Rc<RefCell<Vec<String>>>,
}

fn pop(scale: f32, items: &[&str], look: i32, limits: bool) -> Pop {
    pop_from(
        scale,
        items,
        look,
        limits,
        LimitsFrom::StatusLine,
        AccountNote::Off,
    )
}

/// The popover with its foot as the window would set it for this source and account note.
fn pop_from(
    scale: f32,
    items: &[&str],
    look: i32,
    limits: bool,
    from: LimitsFrom,
    account: AccountNote,
) -> Pop {
    let mut f = facts();
    if !limits {
        f.five_hour = None;
        f.weekly = None;
        f.limits_at = None;
    }
    let raw = ids(items);
    let picks = qi::picks(&qi::list_order(&raw), &raw, &f, &qi::local_fields);
    let (tops, list_h) = qi::pick_tops(&picks);
    let models: Vec<QuickPick> = picks
        .iter()
        .zip(tops)
        .map(|(p, y)| QuickPick {
            id: p.item.id.into(),
            heading: p.heading.into(),
            name: p.item.name.into(),
            value: p.item.detail.as_str().into(),
            ticked: p.ticked,
            locked: p.locked,
            tone: p.item.tone,
            y,
        })
        .collect();
    let note = if look == 1 && qi::ticked(&ids(items)).len() > qi::DIALS_MAX {
        "Dials show 3 items"
    } else {
        ""
    };
    let source = qi::source_line(f.limits_at, from, account, NOW);
    let problem = qi::account_problem(account, &qi::local_fields);
    let h = Harness::new(scale, 600, 480, move || {
        let c = QuickViewPopoverPreview::new().expect("the preview builds");
        c.set_picks(ModelRc::new(VecModel::from(models)));
        c.set_list_h(list_h);
        c.set_look(look);
        c.set_note(note.into());
        c.set_source(source.as_str().into());
        c.set_link(!limits);
        c.set_problem(problem.as_str().into());
        c.set_account_link(account == AccountNote::Off);
        c
    });
    let said = Rc::new(RefCell::new(Vec::new()));
    let s = Rc::clone(&said);
    h.comp
        .on_dismissed(move || s.borrow_mut().push("dismissed".into()));
    let s = Rc::clone(&said);
    h.comp
        .on_toggle(move |id| s.borrow_mut().push(format!("toggle {id}")));
    let s = Rc::clone(&said);
    h.comp
        .on_shift(move |id, d| s.borrow_mut().push(format!("shift {id} {d}")));
    let s = Rc::clone(&said);
    h.comp
        .on_look_picked(move |i| s.borrow_mut().push(format!("look {i}")));
    let s = Rc::clone(&said);
    h.comp
        .on_link_clicked(move || s.borrow_mut().push("link".into()));
    let s = Rc::clone(&said);
    h.comp
        .on_account_clicked(move || s.borrow_mut().push("account".into()));
    let s = Rc::clone(&said);
    h.comp
        .on_dropped(move |id, y| s.borrow_mut().push(format!("drop {id} {}", y.round())));
    h.comp.invoke_focus_list();
    h.advance(0);
    Pop { h, said }
}

impl Pop {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.said.borrow_mut())
    }
}

/// Rule 1405: the popover's foot is on the card's, right of the sidebar, 330 wide.
#[test]
fn the_popover_opens_right_of_the_sidebar_on_the_cards_foot() {
    for s in SCALES {
        let p = pop(s, &DEFAULTS, 0, true);
        let c = &p.h.comp;
        assert!(near(c.get_card_x(), 234.0, 0.5), "scale {s}");
        assert!(near(c.get_card_w(), 330.0, 0.5));
        assert!(
            near(c.get_card_y() + c.get_card_h(), 420.0, 1.0),
            "scale {s}"
        );
    }
}

#[test]
fn escape_and_a_press_outside_close_the_popover() {
    let p = pop(1.0, &DEFAULTS, 0, true);
    p.h.key_text(&char::from(Key::Escape).to_string());
    assert_eq!(p.take(), vec!["dismissed"]);
    p.h.comp.invoke_focus_list();
    p.h.press(50.0, 50.0, PointerEventButton::Left);
    p.h.release(50.0, 50.0, PointerEventButton::Left);
    assert_eq!(p.take(), vec!["dismissed"]);
    // A press inside the card is the card's.
    let c = &p.h.comp;
    p.h.click(c.get_card_x() + 20.0, c.get_card_y() + 24.0);
    assert!(p.take().is_empty());
}

/// Up, Down and Space walk and tick; Alt+Down and Alt+Up move the row, never past either end.
#[test]
fn the_keys_walk_tick_and_move_the_items() {
    let p = pop(1.0, &DEFAULTS, 0, true);
    let down = char::from(Key::DownArrow).to_string();
    let up = char::from(Key::UpArrow).to_string();
    p.h.key_text(&down);
    p.h.key_text(" ");
    assert_eq!(p.take(), vec!["toggle claude.five_hour"]);
    p.h.key_alt(&down);
    assert_eq!(p.take(), vec!["shift claude.five_hour 1"]);
    assert_eq!(p.h.comp.get_hi(), 1, "the highlight follows the item");
    p.h.key_alt(&up);
    // The preview's list does not change: the highlight is on Weekly now.
    assert_eq!(p.take(), vec!["shift claude.weekly -1"]);
    // Down to Context: Alt+Down moves it past Agents working (an unticked row moves and is passed like any other).
    p.h.key_text(&down);
    p.h.key_text(&down);
    p.h.key_alt(&down);
    assert_eq!(p.take(), vec!["shift claude.context 1"]);
    // Alt+Up on the first row: nothing.
    for _ in 0..6 {
        p.h.key_text(&up);
    }
    p.h.key_alt(&up);
    assert!(p.take().is_empty());
    // Down past the end stays on the last row.
    for _ in 0..10 {
        p.h.key_text(&down);
    }
    assert_eq!(p.h.comp.get_hi(), 5);
}

#[test]
fn a_press_on_a_row_ticks_it_and_the_switch_picks_the_look() {
    let p = pop(1.0, &DEFAULTS, 0, true);
    let c = &p.h.comp;
    // Agents working: the fourth row (one heading above).
    let y = c.get_list_y() + 22.0 + 3.0 * 28.0 + 14.0;
    p.h.click(c.get_card_x() + 12.0 + 120.0, y);
    assert_eq!(p.take(), vec!["toggle claude.agents"]);
    // Dials: the right half of the switch at the top right.
    let seg_x = c.get_card_x() + 330.0 - 12.0 - 108.0;
    p.h.click(seg_x + 2.0 + 54.0 + 26.0, c.get_card_y() + 12.0 + 12.0);
    assert_eq!(p.take(), vec!["look 1"]);
}

#[test]
fn a_grip_drag_drops_a_ticked_row_where_it_was_let_go() {
    let p = pop(1.0, &DEFAULTS, 0, true);
    let c = &p.h.comp;
    let x = c.get_card_x() + 12.0 + 3.0;
    let y0 = c.get_list_y() + 22.0 + 14.0;
    p.h.drag((x, y0), (x, y0 + 56.0), 8);
    assert_eq!(
        p.take(),
        vec![format!("drop claude.five_hour {}", 22 + 14 + 56)]
    );
}

#[test]
fn with_no_reading_the_foot_offers_the_setup_link() {
    let p = pop(1.0, &DEFAULTS, 0, false);
    let c = &p.h.comp;
    let foot_y = c.get_card_y() + c.get_card_h() - 12.0 - 8.0;
    p.h.click(c.get_card_x() + 330.0 - 12.0 - 30.0, foot_y);
    assert_eq!(p.take(), vec!["link"]);
}

/// Rule 1408: with the account source off the foot offers "Read from your account", left of the setup link when that
/// shows too; a press on it asks for the account.
#[test]
fn the_account_link_asks_for_the_account_source() {
    for s in SCALES {
        for limits in [true, false] {
            let p = pop(s, &DEFAULTS, 0, limits);
            let c = &p.h.comp;
            let foot_y = c.get_card_y() + c.get_card_h() - 12.0 - 8.0;
            let right = c.get_card_x() + 330.0 - 12.0 - if limits { 0.0 } else { 96.0 + 16.0 };
            p.h.click(right - 40.0, foot_y);
            assert_eq!(p.take(), vec!["account"], "scale {s}, limits {limits}");
            if !limits {
                p.h.click(c.get_card_x() + 330.0 - 12.0 - 30.0, foot_y);
                assert_eq!(p.take(), vec!["link"], "scale {s}");
            }
        }
    }
}

/// Rule 1411: the foot is one line when the account source is on and fine, and grows a line for the problem and one
/// for the links.
#[test]
fn the_foot_grows_with_the_problem_and_the_links() {
    let h = |from, account, limits| {
        let p = pop_from(1.0, &DEFAULTS, 0, limits, from, account);
        p.h.comp.get_card_h()
    };
    let fine = h(LimitsFrom::Account, AccountNote::Fine, true);
    let busy = h(
        LimitsFrom::Account,
        AccountNote::Failed(Failure::Busy, NOW + 600),
        true,
    );
    let off = h(LimitsFrom::StatusLine, AccountNote::Off, true);
    let off_none = h(LimitsFrom::StatusLine, AccountNote::Off, false);
    assert!(near(busy - fine, 20.0, 0.6), "{fine} {busy}");
    assert!(near(off - fine, 20.0, 0.6), "{fine} {off}");
    assert!(near(off_none, off, 0.6), "both links share one row");
}

// ---- the window: a second click on the card closes the popover ----

#[test]
fn a_second_press_on_the_card_closes_the_popover_and_does_not_open_it_again() {
    let h = Harness::new(1.0, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    let c = &h.comp;
    c.set_layout_vertical(true);
    c.set_has_tabs(true);
    c.set_tab_rows(ModelRc::new(VecModel::from(tab_rows(2))));
    c.set_quick_rows(ModelRc::new(VecModel::from(quick_rows(&DEFAULTS, false))));
    c.set_quick_shown(true);
    h.advance(0);
    assert!(c.get_quick_visible());
    let said = Rc::new(RefCell::new(Vec::<&str>::new()));
    let s = Rc::clone(&said);
    c.on_quick_clicked(move || s.borrow_mut().push("clicked"));
    let s = Rc::clone(&said);
    c.on_quick_dismissed(move || s.borrow_mut().push("dismissed"));
    let (x, y) = (
        c.get_quick_card_x() + 40.0,
        c.get_quick_card_y() + c.get_quick_card_h() / 2.0,
    );
    h.click(x, y);
    assert_eq!(*said.borrow(), vec!["clicked"]);
    c.set_quick_open(true);
    h.advance(0);
    assert!(c.get_quick_popover_open());
    assert!(c.get_overlay_open(), "the popover joins overlay-open");
    // The popover's foot is on the card's.
    assert!(near(
        c.get_quick_pop_y() + c.get_quick_pop_h(),
        c.get_quick_card_y() + c.get_quick_card_h(),
        1.0
    ));
    h.click(x, y);
    assert_eq!(*said.borrow(), vec!["clicked", "dismissed"]);
    // Horizontal tabs: the card and the popover go, and overlay-open with them.
    c.set_layout_vertical(false);
    h.advance(0);
    assert!(!c.get_quick_visible() && !c.get_quick_popover_open());
    assert!(!c.get_overlay_open());
}

// ---- screenshots (FLARE_QUICKVIEW_SHOTS) ----

#[test]
fn screenshots_of_the_card_and_the_popover() {
    let Ok(dir) = std::env::var("FLARE_QUICKVIEW_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the folder");
    for s in [1.0_f32, 1.5] {
        let pct = (s * 100.0) as u32;
        let h = side(s, 1, quick_rows(&DEFAULTS, false), 0);
        h.render()
            .save_png(&dir.join(format!("card-ticks-{pct}.png")))
            .unwrap();
        let h = side(s, 1, quick_rows(&DEFAULTS, true), 1);
        h.render()
            .save_png(&dir.join(format!("card-dials-{pct}.png")))
            .unwrap();
        let p = pop(s, &DEFAULTS, 0, true);
        p.h.render()
            .save_png(&dir.join(format!("popover-{pct}.png")))
            .unwrap();
        let p = pop(s, &DEFAULTS, 0, false);
        p.h.render()
            .save_png(&dir.join(format!("popover-no-feed-{pct}.png")))
            .unwrap();
        // The account source on: a reading from the account, then its last try turned away as busy.
        let p = pop_from(
            s,
            &DEFAULTS,
            0,
            true,
            LimitsFrom::Account,
            AccountNote::Fine,
        );
        p.h.render()
            .save_png(&dir.join(format!("popover-account-{pct}.png")))
            .unwrap();
        let busy = AccountNote::Failed(Failure::Busy, NOW + 600);
        let p = pop_from(s, &DEFAULTS, 0, true, LimitsFrom::Account, busy);
        p.h.render()
            .save_png(&dir.join(format!("popover-account-busy-{pct}.png")))
            .unwrap();
        // The whole window in the default theme (its own warn and danger): the sidebar with the card, the popover
        // open beside it. The component shots above wear the Slint defaults.
        let h = Harness::new(s, 900, 560, || AppWindow::new().expect("the window builds"));
        let look = flare_theme::look::apply_look(&flare_theme::look::LookInput {
            theme_id: flare_theme::preset::DEFAULT_TERM_THEME,
            custom: None,
            draft: None,
            background: None,
            accent: None,
            secondary: None,
            edges: flare_theme::edges::DEFAULT_WINDOW_EDGES,
        });
        crate::chrome_apply::apply_chrome(&h.comp, &look);
        eprintln!(
            "default theme {}: warn {} danger {}",
            flare_theme::preset::DEFAULT_TERM_THEME,
            look.chrome.extra["--f-warn"],
            look.chrome.extra["--f-danger"]
        );
        let c = &h.comp;
        c.set_layout_vertical(true);
        c.set_has_tabs(true);
        c.set_tab_rows(ModelRc::new(VecModel::from(tab_rows(2))));
        c.set_quick_rows(ModelRc::new(VecModel::from(quick_rows(&DEFAULTS, false))));
        c.set_quick_shown(true);
        let raw = ids(&DEFAULTS);
        let picks = qi::picks(&qi::list_order(&raw), &raw, &facts(), &qi::local_fields);
        let (tops, list_h) = qi::pick_tops(&picks);
        let models: Vec<QuickPick> = picks
            .iter()
            .zip(tops)
            .map(|(p, y)| QuickPick {
                id: p.item.id.into(),
                heading: p.heading.into(),
                name: p.item.name.into(),
                value: p.item.detail.as_str().into(),
                ticked: p.ticked,
                locked: p.locked,
                tone: p.item.tone,
                y,
            })
            .collect();
        c.set_quick_picks(ModelRc::new(VecModel::from(models)));
        c.set_quick_list_h(list_h);
        c.set_quick_source(
            qi::source_line(Some(NOW - 60), LimitsFrom::Account, AccountNote::Fine, NOW).into(),
        );
        c.set_quick_open(true);
        h.advance(0);
        h.render()
            .save_png(&dir.join(format!("window-popover-{pct}.png")))
            .unwrap();
    }
}

// ---- the stroked paths draw at full size (the scan in `icons_misc.rs`) ----

/// The dial's arc spans its 54 by 30 box (left 5, top 5, foot 27, the 84 % end at 44.5 plus the stroke), and the checklist's
/// tick spans 6 by 4.5 of its 14 px box plus the stroke, at every scale.
#[test]
fn the_dials_and_the_box_tick_draw_at_full_size_at_every_scale() {
    for s in SCALES {
        let h = side(s, 1, quick_rows(&DEFAULTS, true), 1);
        let f = h.render();
        // The second dial (84 %, warn): its cell is a third of the card's inside, the dial centred in it.
        let cell = (204.0 - 20.0) / 3.0;
        let bx = 8.0 + 10.0 + cell + (cell - 54.0) / 2.0;
        let by = h.comp.get_quick_y() + 10.0;
        let warn = |p: [u8; 4]| Frame::near(p, WARN, 40);
        let px = |v: f32| h.phys(v);
        let tol = 1.5;
        // The left end, clear of the value: its foot is the arc's start (27), plus the round cap where the renderer
        // draws one (the software renderer ends it square).
        let (left, _, _, foot) = f
            .bbox_where(px(bx), px(by), px(bx + 12.0), px(by + 32.0), warn)
            .expect("the arc's left end");
        let foot = (foot + 1) as f32 / s - by;
        assert!(
            (27.0 - tol..=29.0 + tol).contains(&foot),
            "scale {s}: foot {foot}"
        );
        let left = left as f32 / s - bx;
        assert!(near(left, 5.0, tol), "scale {s}: left {left}");
        // The top, above the value.
        let (_, top, _, _) = f
            .bbox_where(px(bx), px(by), px(bx + 54.0), px(by + 12.0), warn)
            .expect("the arc's top");
        let top = top as f32 / s - by;
        assert!(near(top, 5.0, tol), "scale {s}: top {top}");
        // The 84 % end.
        let (_, _, right, _) = f
            .bbox_where(px(bx + 38.0), px(by), px(bx + 54.0), px(by + 30.0), warn)
            .expect("the arc's end");
        let right = (right + 1) as f32 / s - bx;
        assert!(near(right, 44.5 + 2.0, tol + 0.5), "scale {s}: end {right}");

        // The tick of the first row's box.
        let p = pop(s, &DEFAULTS, 0, true);
        let c = &p.h.comp;
        let x0 = c.get_card_x() + 12.0 + 15.0;
        let y0 = c.get_list_y() + qi::HEADING_H + 7.0;
        let f = p.h.render();
        let dark = |q: [u8; 4]| u32::from(q[0]) + u32::from(q[1]) + u32::from(q[2]) < 3 * 128;
        let (l, t, r, b) = f
            .bbox_where(
                p.h.phys(x0 + 1.5),
                p.h.phys(y0 + 1.5),
                p.h.phys(x0 + 12.5),
                p.h.phys(y0 + 12.5),
                dark,
            )
            .expect("the tick is drawn");
        let w = (r + 1 - l) as f32 / s;
        let hh = (b + 1 - t) as f32 / s;
        assert!(near(w, 6.0 + 1.8, 1.6), "scale {s}: tick width {w}");
        assert!(near(hh, 4.5 + 1.8, 1.6), "scale {s}: tick height {hh}");
    }
}
