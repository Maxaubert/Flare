//! component and flow tests for the menus (Tasks 23 and 31).

use slint::{Model, ModelRc, VecModel};

use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{MenuRow, MenusPreview, OverflowRow};

const SIDE_FLAT: [u8; 4] = [0x1f, 0x1f, 0x1e, 0xff];

fn row(label: &str) -> MenuRow {
    MenuRow {
        label: label.into(),
        hint: "".into(),
        icon: "".into(),
        filled_icon: false,
        logo_icon: false,
        disabled: false,
        trailing_icon: "".into(),
        trailing_filled: false,
        trailing_tip: "".into(),
        keep_open: false,
        danger: false,
        group: false,
        flyout: false,
        flyout_pick: false,
        parent: -1,
        ..Default::default()
    }
}

fn menu_rows(rows: Vec<MenuRow>) -> ModelRc<MenuRow> {
    ModelRc::new(VecModel::from(rows))
}

fn orow(id: &str, needs: bool) -> OverflowRow {
    OverflowRow {
        id: id.into(),
        label: format!("tab {id}").into(),
        folder: "C:\\work".into(),
        needs,
        loading: false,
        settings: false,
        mark_state: 0,
        mark_color: slint::Color::from_argb_u8(0, 0, 0, 0),
        agent: 0,
    }
}

fn harness(scale: f32) -> Harness<MenusPreview> {
    Harness::new(scale, 400, 300, || MenusPreview::new().unwrap())
}

fn open_menu(h: &Harness<MenusPreview>, rows: Vec<MenuRow>, x: f32, y: f32) {
    let mut rows = rows;
    crate::appctl::link_menu_rows(&mut rows);
    h.comp.set_menu_rows(menu_rows(rows));
    h.comp.set_menu_x(x);
    h.comp.set_menu_y(y);
    h.comp.set_menu_open(true);
    h.advance(0);
}

fn open_list(h: &Harness<MenusPreview>, rows: Vec<OverflowRow>) {
    h.comp.set_ov_rows(ModelRc::new(VecModel::from(rows)));
    h.comp.set_ov_right(900.0 / 2.0 + 0.0);
    h.comp.set_ov_bottom(36.0);
    h.comp.set_ov_open(true);
    h.advance(0);
}

/// A dropdown from a button whose right edge is `right`, top `top` and foot `foot` (the New tab arrow).
fn open_drop(h: &Harness<MenusPreview>, rows: Vec<MenuRow>, right: f32, top: f32, foot: f32) {
    h.comp.set_menu_drop(true);
    h.comp.set_menu_foot(foot);
    open_menu(h, rows, right, top);
    // The rows are built on the first frame; the panel is placed by its height.
    h.render();
    h.advance(0);
}

#[test]
fn a_dropdown_hangs_from_its_buttons_right_edge_and_opens_upward_4_px_clear() {
    for scale in SCALES {
        let h = harness(scale);
        // A button from 250 to 292 css x, 240 to 274 css y: room above, none below.
        open_drop(
            &h,
            vec![row("One"), row("Two"), row("Three")],
            292.0,
            240.0,
            274.0,
        );
        let (px, py) = (h.comp.get_panel_x(), h.comp.get_panel_y());
        let (pw, ph) = (h.comp.get_panel_w(), h.comp.get_panel_h());
        let px1 = 1.0 / scale;
        assert!(
            (px + pw - 292.0).abs() <= px1,
            "right edge {} at {scale}",
            px + pw
        );
        assert!(px < 250.0, "it opens toward the left, from {px} at {scale}");
        assert!(
            (py + ph - 236.0).abs() <= px1,
            "foot {} at {scale}",
            py + ph
        );
        // The pixels agree: no panel right of the button's edge, nor between it and the button.
        let f = h.render();
        let right = h.phys(292.5);
        assert_eq!(
            f.count_where(right, 0, f.w, f.h, |p| Frame::near(p, SIDE_FLAT, 2)),
            0,
            "nothing right of the button at {scale}"
        );
        let below = h.phys(236.5);
        assert_eq!(
            f.count_where(0, below, f.w, f.h, |p| Frame::near(p, SIDE_FLAT, 2)),
            0,
            "nothing under its foot at {scale}"
        );
    }
}

#[test]
fn a_dropdown_drops_below_when_there_is_no_room_above_and_stays_in_the_window() {
    for scale in SCALES {
        let h = harness(scale);
        // A button near the top: three rows do not fit above it, so the panel hangs under its foot.
        open_drop(
            &h,
            vec![row("One"), row("Two"), row("Three")],
            292.0,
            30.0,
            64.0,
        );
        let (px, py) = (h.comp.get_panel_x(), h.comp.get_panel_y());
        let pw = h.comp.get_panel_w();
        let px1 = 1.0 / scale;
        assert!((py - 68.0).abs() <= px1, "top {py} at {scale}");
        assert!((px + pw - 292.0).abs() <= px1, "right edge at {scale}");

        // A button at the window's left edge: the panel is held 8 px inside rather than leaving it.
        let h = harness(scale);
        open_drop(&h, vec![row("One")], 40.0, 240.0, 274.0);
        assert!(
            (h.comp.get_panel_x() - 8.0).abs() <= px1,
            "left edge {} at {scale}",
            h.comp.get_panel_x()
        );

        // Neither side has room (a very short window): the panel starts 8 px from the top.
        let h = harness(scale);
        let many: Vec<MenuRow> = (0..12).map(|i| row(&format!("Row {i}"))).collect();
        open_drop(&h, many, 292.0, 120.0, 154.0);
        assert!(
            (h.comp.get_panel_y() - 8.0).abs() <= px1,
            "top {} at {scale}",
            h.comp.get_panel_y()
        );
    }
}

/// Rule 1281: a dropdown that opens downward first (Settings > Machines' ⋯ menu) hangs 4 px under its button's foot,
/// its right edge on the button's, and goes above the button only when the rows do not fit below.
#[test]
fn a_below_first_dropdown_hangs_under_its_button_and_goes_above_only_without_room() {
    for scale in SCALES {
        let px1 = 1.0 / scale;
        let h = harness(scale);
        h.comp.set_menu_below(true);
        open_drop(&h, vec![row("Test"), row("Remove")], 292.0, 120.0, 150.0);
        let (px, py, pw) = (
            h.comp.get_panel_x(),
            h.comp.get_panel_y(),
            h.comp.get_panel_w(),
        );
        assert!((py - 154.0).abs() <= px1, "top {py} at {scale}");
        assert!((px + pw - 292.0).abs() <= px1, "right edge at {scale}");
        // Near the window's foot: no room below, so it opens upward, 4 px clear of the button.
        let h = harness(scale);
        h.comp.set_menu_below(true);
        open_drop(&h, vec![row("Test"), row("Remove")], 292.0, 240.0, 270.0);
        let (py, ph) = (h.comp.get_panel_y(), h.comp.get_panel_h());
        assert!(
            (py + ph - 236.0).abs() <= px1,
            "bottom {} at {scale}",
            py + ph
        );
    }
}

#[test]
fn the_menu_clamps_inside_the_window() {
    for scale in SCALES {
        let h = harness(scale);
        open_menu(&h, vec![row("One"), row("Two"), row("Three")], 390.0, 290.0);
        let (px, py) = (h.comp.get_panel_x(), h.comp.get_panel_y());
        let (pw, ph) = (h.comp.get_panel_w(), h.comp.get_panel_h());
        assert!(px + pw <= 400.0 - 8.0 + 0.01, "right edge at {scale}");
        assert!(py + ph <= 300.0 - 8.0 + 0.01, "bottom edge at {scale}");
        // and the pixels agree: nothing of the panel is drawn past 392 css px
        let f = h.render();
        let from = h.phys(392.5);
        assert_eq!(
            f.count_where(from, 0, f.w, f.h, |p| Frame::near(p, SIDE_FLAT, 2)),
            0
        );
    }
}

#[test]
fn rows_are_28_tall_with_hairlines_between() {
    for scale in [1.0_f32, 2.25] {
        let h = harness(scale);
        open_menu(&h, vec![row("One"), row("Two"), row("Three")], 20.0, 20.0);
        let px = h.comp.get_panel_x();
        let py = h.comp.get_panel_y();
        let hair = (scale.floor().max(1.0)) / scale;
        // hover the first row, away from the label
        let hx = px + 3.0;
        let hy = py + hair + 14.0;
        h.move_to(hx, hy);
        h.advance(0);
        let f = h.render();
        let x = h.phys(hx);
        let y_top = h.phys(py + hair);
        let hover = f.px(x, y_top + 2);
        assert!(
            !Frame::near(hover, SIDE_FLAT, 1),
            "the hovered row differs from the plain panel"
        );
        let run = f.run_len_v(x, y_top, |p| Frame::near(p, hover, 1));
        assert_eq!(run, h.phys(28.0), "hover is 28 css px tall at {scale}");
        // two dividers: lines in the faint divider colour, hairline thick, inside the panel
        let divider = f.px(x, y_top + h.phys(28.0));
        assert!(
            !Frame::near(divider, SIDE_FLAT, 0),
            "a divider line below row one"
        );
        let dev_hair = scale.floor().max(1.0) as u32;
        let thick = f.run_len_v(x, y_top + h.phys(28.0), |p| Frame::near(p, divider, 1));
        assert_eq!(
            thick, dev_hair,
            "a hairline is {dev_hair} device px at {scale}"
        );
        let second = y_top + h.phys(28.0) + dev_hair + h.phys(28.0);
        assert!(
            !Frame::near(f.px(x, second), SIDE_FLAT, 0),
            "a divider below row two"
        );
    }
}

/// Task 27 (M5 screenshots): the last row was 2 css px taller than the others (the panel added
/// the border on top of a layout that already carries it as padding).
#[test]
fn every_row_is_28_tall_including_the_last_and_the_border_closes_it() {
    for scale in SCALES {
        let h = harness(scale);
        open_menu(&h, vec![row("One"), row("Two"), row("Three")], 20.0, 20.0);
        let px = h.comp.get_panel_x();
        let py = h.comp.get_panel_y();
        let f = h.render();
        let x = h.phys(px + 3.0);
        let dev_hair = scale.floor().max(1.0) as u32;
        let mut y = h.phys(py) + dev_hair;
        for i in 0..3 {
            let run = f.run_len_v(x, y, |p| Frame::near(p, SIDE_FLAT, 1));
            assert_eq!(run, h.phys(28.0), "row {i} at {scale}");
            y += run;
            let line = f.run_len_v(x, y, |p| !Frame::near(p, SIDE_FLAT, 1));
            assert!(line >= dev_hair, "a line below row {i} at {scale}");
            y += dev_hair;
        }
        let want_h = 3.0 * 28.0 + 4.0 * dev_hair as f32 / scale;
        assert!(
            (h.comp.get_panel_h() - want_h).abs() < 0.01,
            "panel {} tall, want {want_h} at {scale}",
            h.comp.get_panel_h()
        );
    }
}

/// Parity line 43: the panel is at least 156 wide and ends on a whole device pixel, and its
/// metrics are the ones PT's ContextMenu sets (1 px divider border, 2 px radius, the shadow
/// 0 10px 28px rgba(0,0,0,.5)). The metrics are read from menus.slint, the source they live in.
#[test]
fn the_menu_panel_has_156_min_width_1px_border_2px_radius_and_the_shadow() {
    for scale in SCALES {
        let h = harness(scale);
        open_menu(&h, vec![row("A")], 20.0, 20.0);
        let _ = h.render();
        let w = h.comp.get_panel_w();
        assert!(
            w >= 156.0 - 0.01,
            "a short menu is {w} css px wide at {scale}"
        );
        let dev = w * scale;
        assert!(
            (dev - dev.round()).abs() < 0.01,
            "the panel is {dev} device px wide at {scale}"
        );
    }
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/ui/menus.slint");
    let src = std::fs::read_to_string(path).expect("menus.slint"); // sync-ok: test code only
    for want in [
        "min(max(156px",
        "border-radius: 2px;",
        "border-width: Px.hair();",
        "drop-shadow-offset-y: 10px;",
        "drop-shadow-blur: 28px;",
        "drop-shadow-color: #00000080;",
    ] {
        assert!(src.contains(want), "menus.slint lost `{want}`");
    }
}

#[test]
fn a_pick_reports_the_row_and_asks_to_close() {
    let h = harness(1.0);
    let mut rows = vec![row("One"), row("Two"), row("Three")];
    rows[2].disabled = true;
    open_menu(&h, rows, 20.0, 20.0);
    let px = h.comp.get_panel_x();
    let py = h.comp.get_panel_y();
    // the second row: 1 border + 28 + 1 divider + 14
    h.click(px + 20.0, py + 1.0 + 28.0 + 1.0 + 14.0);
    assert_eq!(h.comp.get_picked_index(), 1);
    assert_eq!(h.comp.get_menu_dismissed(), 1);
    // a disabled row reports nothing
    h.comp.set_picked_index(-1);
    open_menu(
        &h,
        vec![row("One"), row("Two"), {
            let mut r = row("Three");
            r.disabled = true;
            r
        }],
        20.0,
        20.0,
    );
    h.comp.set_menu_dismissed(0);
    h.click(px + 20.0, py + 1.0 + 2.0 * 29.0 + 14.0);
    assert_eq!(h.comp.get_picked_index(), -1);
    assert_eq!(h.comp.get_menu_dismissed(), 0);
}

#[test]
fn a_trailing_click_toggles_without_picking_or_closing() {
    let h = harness(1.0);
    let mut rows = vec![row("One"), row("Two")];
    rows[0].trailing_icon = "M15 3l6 6-3 1-4 4 .5 4.5L10 14l-6 6-1-1 6-6-4.5-4.5L9 8l4-4z".into();
    rows[0].trailing_filled = false;
    open_menu(&h, rows.clone(), 20.0, 20.0);
    let plain = h.render();
    let px = h.comp.get_panel_x();
    let py = h.comp.get_panel_y();
    let pw = h.comp.get_panel_w();
    // the 20 x 20 button sits 11 px (padding) minus 4 (margin) from the panel's right inner edge
    let bx = px + pw - 1.0 - 11.0 + 4.0 - 10.0 + 0.0;
    let by = py + 1.0 + 14.0;
    h.click(bx, by);
    assert_eq!(h.comp.get_trailing_index(), 0);
    assert_eq!(h.comp.get_picked_index(), -1);
    assert_eq!(h.comp.get_menu_dismissed(), 0);
    // the glue flips the filled flag; the pin is drawn filled
    let mut filled = rows;
    filled[0].trailing_filled = true;
    h.comp.set_menu_rows(menu_rows(filled));
    h.move_to(390.0, 10.0);
    h.advance(0);
    let after = h.render();
    let (x0, y0) = (h.phys(bx - 8.0), h.phys(by - 8.0));
    let (x1, y1) = (h.phys(bx + 8.0), h.phys(by + 8.0));
    let ink = |p: [u8; 4]| p[0] > 0x60;
    assert!(
        after.count_where(x0, y0, x1, y1, ink) > plain.count_where(x0, y0, x1, y1, ink),
        "the filled pin has more ink than the outline"
    );
}

#[test]
fn a_press_outside_or_escape_dismisses() {
    let h = harness(1.0);
    open_menu(&h, vec![row("One"), row("Two")], 100.0, 100.0);
    h.click(5.0, 5.0);
    assert_eq!(h.comp.get_menu_dismissed(), 1);
    assert!(!h.comp.get_menu_open());
    open_menu(&h, vec![row("One"), row("Two")], 100.0, 100.0);
    h.key_text(slint::SharedString::from(slint::platform::Key::Escape).as_str());
    assert_eq!(h.comp.get_menu_dismissed(), 2);
}

#[test]
fn a_right_click_outside_reports_its_point_and_a_left_press_only_closes() {
    for scale in SCALES {
        let h = harness(scale);
        open_menu(&h, vec![row("One"), row("Two")], 100.0, 100.0);
        // A right click outside: its point goes out, and the scrim itself closes nothing (the app does).
        h.right_click(300.0, 50.0);
        assert_eq!(h.comp.get_menu_outside_rights(), 1, "scale {scale}");
        assert!(
            (h.comp.get_menu_outside_x() - 300.0).abs() < 0.01,
            "scale {scale}"
        );
        assert!(
            (h.comp.get_menu_outside_y() - 50.0).abs() < 0.01,
            "scale {scale}"
        );
        assert_eq!(h.comp.get_menu_dismissed(), 0, "scale {scale}");
        // The same spot again reports again: it is never a toggle.
        h.right_click(300.0, 50.0);
        assert_eq!(h.comp.get_menu_outside_rights(), 2, "scale {scale}");
        // A right click inside the panel is unchanged: nothing reported, nothing closed.
        let (px, py) = (h.comp.get_panel_x(), h.comp.get_panel_y());
        h.right_click(px + 20.0, py + 14.0);
        assert_eq!(h.comp.get_menu_outside_rights(), 2, "scale {scale}");
        assert_eq!(h.comp.get_menu_dismissed(), 0, "scale {scale}");
        assert!(h.comp.get_menu_open(), "scale {scale}");
        assert_eq!(h.comp.get_picked_index(), -1, "scale {scale}");
        // The spot the menu hangs from is the panel's corner: a right click there is the same click again.
        h.right_click(px + 1.0, py + 1.0);
        assert_eq!(h.comp.get_menu_outside_rights(), 3, "scale {scale}");
        // A left press outside only closes.
        h.click(300.0, 50.0);
        assert_eq!(h.comp.get_menu_dismissed(), 1, "scale {scale}");
        assert_eq!(h.comp.get_menu_outside_rights(), 3, "scale {scale}");
    }
}

#[test]
fn the_overflow_list_hands_on_a_right_click_outside_too() {
    for scale in SCALES {
        let h = harness(scale);
        open_list(&h, vec![orow("a", false), orow("b", false)]);
        h.right_click(5.0, 250.0);
        assert_eq!(h.comp.get_ov_outside_rights(), 1, "scale {scale}");
        assert!(
            (h.comp.get_ov_outside_x() - 5.0).abs() < 0.01,
            "scale {scale}"
        );
        assert!(
            (h.comp.get_ov_outside_y() - 250.0).abs() < 0.01,
            "scale {scale}"
        );
        assert_eq!(h.comp.get_ov_dismissed(), 0, "scale {scale}");
        h.click(5.0, 250.0);
        assert_eq!(h.comp.get_ov_dismissed(), 1, "scale {scale}");
        assert_eq!(h.comp.get_ov_outside_rights(), 1, "scale {scale}");
    }
}

#[test]
fn a_left_press_on_the_anchor_fringe_outside_the_panel_closes() {
    for scale in SCALES {
        let h = harness(scale);
        open_menu(&h, vec![row("One"), row("Two")], 100.0, 100.0);
        // The anchor square reaches 2 px past the panel's corner: that is outside, so a left press closes.
        h.click(h.comp.get_panel_x() - 1.0, h.comp.get_panel_y() - 1.0);
        assert_eq!(h.comp.get_menu_dismissed(), 1, "scale {scale}");
        assert_eq!(h.comp.get_menu_outside_rights(), 0, "scale {scale}");
    }
}

#[test]
fn a_menu_replaced_in_one_turn_starts_without_a_flyout_and_escape_still_closes() {
    let scale = 1.0;
    let h = harness(scale);
    open_menu(&h, flyout_rows(), 20.0, 20.0);
    hover_row(&h, scale, 0);
    assert!(h.comp.get_fly_open());
    // The reopen: the rows change and `open` never goes false in between, as in a hand-over.
    h.comp.set_menu_rows(menu_rows(flyout_rows()));
    h.comp.set_menu_x(60.0);
    h.comp.set_menu_y(60.0);
    h.comp.invoke_menu_shown();
    h.advance(0);
    assert!(!h.comp.get_fly_open(), "the old flyout index is gone");
    // The menu holds the keys: a real Escape reaches its FocusScope.
    h.key_text(slint::SharedString::from(slint::platform::Key::Escape).as_str());
    assert_eq!(h.comp.get_menu_dismissed(), 1);
}

#[test]
fn the_overflow_list_opens_under_the_anchor_and_focuses_the_field() {
    let h = harness(1.0);
    // a wider window so the clamp does not hide the rule: anchor-right 900 needs 900 css px
    drop(h);
    let h = Harness::new(1.0, 1000, 300, || MenusPreview::new().unwrap());
    h.comp
        .set_ov_rows(ModelRc::new(VecModel::from(vec![orow("t1", false)])));
    h.comp.set_ov_right(900.0);
    h.comp.set_ov_bottom(36.0);
    h.comp.set_ov_open(true);
    h.advance(0);
    assert_eq!(h.comp.get_ov_box_x(), 560.0);
    assert_eq!(h.comp.get_ov_box_y(), 40.0);
    assert_eq!(h.comp.get_ov_box_w(), 340.0);
    h.key_text("ap");
    assert_eq!(h.comp.get_ov_edited().as_str(), "ap");
    assert_eq!(h.comp.get_ov_query().as_str(), "ap");
}

#[test]
fn the_overflow_list_orders_needs_first_and_has_headings() {
    let h = harness(1.0);
    let rows = vec![
        orow("t1", true),
        orow("t2", true),
        orow("t3", false),
        orow("t4", false),
        orow("t5", false),
    ];
    open_list(&h, rows);
    let heads: Vec<String> = (0..5)
        .map(|i| h.comp.invoke_ov_heading_for(i).to_string())
        .collect();
    assert_eq!(heads, ["Needs you", "", "Other tabs", "", ""]);
    // without needs rows the heading is Tabs
    h.comp.set_ov_rows(ModelRc::new(VecModel::from(vec![
        orow("a", false),
        orow("b", false),
    ])));
    h.advance(0);
    assert_eq!(h.comp.invoke_ov_heading_for(0).as_str(), "Tabs");
    assert_eq!(h.comp.invoke_ov_heading_for(1).as_str(), "");
}

#[test]
fn enter_accepts_and_a_row_click_picks() {
    let h = Harness::new(1.0, 1000, 300, || MenusPreview::new().unwrap());
    let rows: Vec<OverflowRow> = ["t1", "t2", "t3", "t4"]
        .iter()
        .map(|i| orow(i, false))
        .collect();
    h.comp.set_ov_rows(ModelRc::new(VecModel::from(rows)));
    h.comp.set_ov_right(900.0);
    h.comp.set_ov_bottom(36.0);
    h.comp.set_ov_open(true);
    h.advance(0);
    h.key_text("\n");
    assert_eq!(h.comp.get_ov_accepted(), 1);
    // the third row: head, 4 padding, one heading, two rows, half a row
    let x = h.comp.get_ov_box_x() + 100.0;
    let y = h.comp.get_ov_box_y()
        + h.comp.get_ov_head_h()
        + h.comp.get_ov_body_pad()
        + h.comp.get_ov_heading_h()
        + 2.0 * h.comp.get_ov_row_h()
        + 17.0;
    h.click(x, y);
    assert_eq!(h.comp.get_ov_picked().as_str(), "t3");
}

/// Up and Down in the +N list's field ask for a step and leave the text and its caret alone.
#[test]
fn up_and_down_in_the_plus_n_field_ask_for_a_step_and_type_nothing() {
    use slint::platform::Key;
    let h = harness(1.0);
    open_list(&h, vec![orow("t1", false), orow("t2", false)]);
    h.key_text("ap");
    key(&h, Key::DownArrow);
    key(&h, Key::UpArrow);
    assert_eq!(h.comp.get_ov_steps(), "down,up,");
    h.key_text("i");
    assert_eq!(h.comp.get_ov_query(), "api", "the caret stayed at the end");
    h.key_with(true, false, &slint::SharedString::from(Key::UpArrow));
    assert_eq!(h.comp.get_ov_steps(), "down,up,", "bare arrows only");
}

/// The marked row of the +N list is lit as under the pointer and scrolls into view, the first one with its heading.
#[test]
fn the_marked_row_of_the_plus_n_list_is_lit_and_scrolls_into_view() {
    let h = harness(1.0);
    let rows = |needs: i32| -> Vec<OverflowRow> {
        (0..30).map(|i| orow(&format!("t{i}"), i < needs)).collect()
    };
    open_list(&h, rows(0));
    let _ = h.render();
    let mark = |i: i32| {
        h.comp.set_ov_mark(i);
        h.advance(0);
    };
    let scroll = || h.comp.get_ov_list_scroll();
    // Row i is 26 (the heading) and 34 i down the list, under 4 px of padding.
    let top =
        |i: f32| h.comp.get_ov_box_y() + h.comp.get_ov_head_h() + 4.0 + 26.0 + 34.0 * i + scroll();
    // 8 px into the panel: past the row's edge, before its icon.
    let x = h.comp.get_ov_box_x() + 8.0;
    let ground = |i: f32| h.render().px(h.phys(x), h.phys(top(i) + 17.0));
    let rest = ground(1.0);
    mark(1);
    let lit = ground(1.0);
    assert_ne!(lit, rest);
    assert_eq!(ground(2.0), rest);
    assert_eq!(scroll(), 0.0, "in view already");
    h.move_to(x, top(2.0) + 17.0);
    h.advance(0);
    assert_eq!(ground(2.0), lit, "the hover look");
    h.leave();

    mark(10);
    let foot = 4.0 + 26.0 + 34.0 * 11.0 + 4.0;
    assert!((foot + scroll() - h.comp.get_ov_list_h()).abs() < 0.6);
    assert_eq!(ground(10.0), lit);
    mark(0);
    assert_eq!(scroll(), 0.0, "the first row shows its heading");
    // The marked tab closed: new rows come with the mark on the first. Here two of them need you, so "Other tabs" is a
    // second heading, over row 2.
    mark(10);
    assert!(scroll() < 0.0);
    h.comp.set_ov_rows(ModelRc::new(VecModel::from(rows(2))));
    mark(0);
    assert_eq!(scroll(), 0.0);
    let _ = h.render();
    mark(10);
    assert!((foot + 26.0 + scroll() - h.comp.get_ov_list_h()).abs() < 0.6);
    mark(2);
    let heading = 26.0 + 34.0 * 2.0;
    assert!((heading + scroll()).abs() < 0.6, "row 2 with its heading");
    mark(1);
    assert!((heading - 34.0 + scroll()).abs() < 0.6);
    // Typing goes back to the top.
    mark(10);
    assert!(scroll() < 0.0);
    h.key_text("t");
    assert_eq!(scroll(), 0.0);
    // A list opened again starts at its top.
    mark(1);
    mark(10);
    assert!(scroll() < 0.0);
    h.comp.set_ov_open(false);
    mark(-1);
    h.comp.set_ov_open(true);
    h.advance(0);
    assert_eq!(scroll(), 0.0);
}

#[test]
fn an_empty_list_says_so() {
    let h = harness(1.0);
    open_list(&h, vec![]);
    let f = h.render();
    let x0 = h.phys(h.comp.get_ov_box_x());
    let y0 = h.phys(h.comp.get_ov_box_y() + h.comp.get_ov_head_h() + 2.0);
    let ink = f.count_where(x0, y0, x0 + h.phys(300.0), y0 + h.phys(40.0), |p| {
        !Frame::near(p, SIDE_FLAT, 8)
    });
    assert!(ink > 20, "the message is drawn ({ink} ink pixels)");
    assert_eq!(h.comp.get_ov_rows().row_count(), 0);
}

#[test]
fn the_tip_reports_its_size_and_wraps_at_320() {
    let h = harness(1.0);
    h.comp.set_tip_text("word ".repeat(60).trim().into());
    h.comp.set_tip_visible(true);
    h.advance(200);
    assert!(
        h.comp.get_tip_w() <= 320.0 + 16.0,
        "w {}",
        h.comp.get_tip_w()
    );
    assert!(h.comp.get_tip_h() > 32.0, "h {}", h.comp.get_tip_h());
    h.comp.set_tip_text("Short".into());
    h.advance(200);
    assert!(
        (h.comp.get_tip_h() - 26.0).abs() < 6.0,
        "h {}",
        h.comp.get_tip_h()
    );
}

#[test]
fn the_tip_is_pointer_transparent_and_hidden_when_empty() {
    let h = harness(1.0);
    h.comp.set_tip_text("Hello".into());
    h.comp.set_tip_visible(false);
    h.advance(300);
    let f = h.render();
    let bg = f.px(f.w - 1, f.h - 1);
    assert_eq!(
        f.count_where(0, 0, f.w, f.h, |p| !Frame::near(p, bg, 0)),
        0,
        "nothing is drawn while hidden"
    );
    // visible: a click on the bubble still reaches the touch area behind
    h.comp.set_tip_visible(true);
    h.advance(300);
    h.click(30.0, 30.0);
    assert_eq!(h.comp.get_back_clicks(), 1);
}

#[test]
fn a_label_is_never_cut_for_its_key_hint() {
    // Visual review (Task 33): the tab menu read "Clo..." beside Ctrl+W. PT's panel is at
    // least 156 wide and grows to its rows; the label never gives way to the hint.
    let labelled = |hint: &str| MenuRow {
        icon: "M7 7l10 10M17 7L7 17".into(),
        hint: hint.into(),
        ..row("Copy folder path")
    };
    for scale in [1.0_f32, 1.5, 2.25] {
        let h = harness(scale);
        // Widths are read after a paint: the rows' repeater is laid out by it.
        open_menu(&h, vec![labelled("")], 20.0, 20.0);
        let bare = h.render();
        let bare_w = h.comp.get_panel_w();
        open_menu(&h, vec![labelled("Ctrl+Shift+C")], 20.0, 20.0);
        let hinted = h.render();
        let hinted_w = h.comp.get_panel_w();
        assert!(
            bare_w > 160.0,
            "scale {scale}: the label alone fits in {bare_w}"
        );
        // A panel that grows to its text still ends on a whole device pixel (crisp border).
        for (what, w) in [("bare", bare_w), ("hinted", hinted_w)] {
            let dev = w * scale;
            assert!(
                (dev - dev.round()).abs() < 0.01,
                "scale {scale}: the {what} panel is {dev} device px wide"
            );
        }
        assert!(
            hinted_w >= bare_w + 40.0,
            "scale {scale}: the hint did not widen the panel ({bare_w} to {hinted_w})"
        );
        // The label is drawn the same, pixel for pixel, with the hint beside it.
        let (px, py) = (h.comp.get_panel_x(), h.comp.get_panel_y());
        let (x0, x1) = (h.phys(px + 2.0), h.phys(px + bare_w - 34.0));
        let (y0, y1) = (h.phys(py + 2.0), h.phys(py + 28.0));
        for y in y0..y1 {
            for x in x0..x1 {
                assert_eq!(
                    bare.px(x, y),
                    hinted.px(x, y),
                    "scale {scale}: the label differs at ({x}, {y})"
                );
            }
        }
    }
}

#[test]
fn a_menu_opens_on_the_pointers_device_pixel_at_every_scale() {
    // Audit visual review (V10): the tab menu was drawn one device pixel below PT's frame. The
    // pointer is a whole device pixel; the panel's top lands on that same row (Px.snap rounds to
    // the device grid), so a pointer on device row N draws the border on row N at every scale.
    for scale in SCALES {
        let h = harness(scale);
        for dev in [100.0_f32, 101.0, 102.0] {
            open_menu(&h, vec![row("Close tab")], 20.0, dev / scale);
            let top = h.comp.get_panel_y() * scale;
            assert!(
                (top - dev).abs() < 0.01,
                "scale {scale}: a pointer on device row {dev} drew the panel at {top}"
            );
        }
    }
}

// ---- Parity line 44: one flyout level, keepOpen rows (PT ContextMenu.tsx) ----

/// Row 0 "Open with" carries two children (flat rows 3 and 4, `parent: 0`); rows 1 and 2 are plain.
fn flyout_rows() -> Vec<MenuRow> {
    let mut a = row("Open with");
    a.flyout = true;
    let mut x = row("Notepad");
    x.parent = 0;
    let mut y = row("Paint");
    y.parent = 0;
    vec![a, row("Two"), row("Three"), x, y]
}

/// One css hairline at this scale (the divider and border thickness the menu draws).
fn hair(scale: f32) -> f32 {
    scale.floor().max(1.0) / scale
}

/// The middle of top-level row `i` of the open panel.
fn top_row(h: &Harness<MenusPreview>, scale: f32, i: usize) -> (f32, f32) {
    let hr = hair(scale);
    (
        h.comp.get_panel_x() + 20.0,
        h.comp.get_panel_y() + hr + i as f32 * (28.0 + hr) + 14.0,
    )
}

/// The middle of flyout row `i`.
fn fly_row(h: &Harness<MenusPreview>, scale: f32, i: usize) -> (f32, f32) {
    let hr = hair(scale);
    (
        h.comp.get_fly_x() + 20.0,
        h.comp.get_fly_y() + hr + i as f32 * (28.0 + hr) + 14.0,
    )
}

fn hover_row(h: &Harness<MenusPreview>, scale: f32, i: usize) {
    let (x, y) = top_row(h, scale, i);
    h.move_to(x, y);
    h.advance(0);
}

#[test]
fn a_flyout_row_opens_one_panel_beside_it_overlapping_6_px_and_level_with_the_row() {
    for scale in SCALES {
        let h = harness(scale);
        open_menu(&h, flyout_rows(), 20.0, 20.0);
        let _ = h.render();
        assert!(
            !h.comp.get_fly_open(),
            "no flyout before a hover at {scale}"
        );
        hover_row(&h, scale, 0);
        let f = h.render();
        assert!(
            h.comp.get_fly_open(),
            "hovering the row opens it at {scale}"
        );
        let tol = 1.0 / scale + 0.01;
        let (px, pw) = (h.comp.get_panel_x(), h.comp.get_panel_w());
        assert!(
            (h.comp.get_fly_x() - (px + pw - 6.0)).abs() <= tol,
            "the flyout overlaps the panel by 6 px at {scale}: fly {} panel right {}",
            h.comp.get_fly_x(),
            px + pw
        );
        // Its first row meets the parent row's top (the parent row starts one hairline in).
        let row_top = h.comp.get_panel_y() + hair(scale);
        assert!(
            (h.comp.get_fly_y() + hair(scale) - row_top).abs() <= tol,
            "the flyout is level with its row at {scale}"
        );
        let fw = h.comp.get_fly_w();
        assert!(
            (176.0 - 0.01..=260.0 + 0.01).contains(&fw),
            "flyout {fw} wide"
        );
        assert!(
            ((fw * scale) - (fw * scale).round()).abs() < 0.01,
            "flyout ends on a whole device pixel at {scale}"
        );
        // Two children, 28 tall each, hairlines between and around.
        let want_h = 2.0 * 28.0 + 3.0 * hair(scale);
        assert!(
            (h.comp.get_fly_h() - want_h).abs() < 0.01,
            "flyout {} tall, want {want_h} at {scale}",
            h.comp.get_fly_h()
        );
        // It is drawn: a point inside it, past the parent panel, is the panel's flat colour.
        let (ix, iy) = (
            h.phys(h.comp.get_fly_x() + fw - 10.0),
            h.phys(h.comp.get_fly_y() + 20.0),
        );
        assert!(
            Frame::near(f.px(ix, iy), SIDE_FLAT, 2),
            "flyout drawn at {scale}"
        );
    }
}

#[test]
fn the_flyout_flips_left_at_the_right_edge() {
    for scale in SCALES {
        let h = harness(scale);
        // Asked far right: the panel clamps to the window, so the flyout has no room on the right.
        open_menu(&h, flyout_rows(), 390.0, 20.0);
        hover_row(&h, scale, 0);
        let _ = h.render();
        assert!(h.comp.get_fly_open());
        let tol = 1.0 / scale + 0.01;
        let want = h.comp.get_panel_x() - h.comp.get_fly_w() + 6.0;
        assert!(
            (h.comp.get_fly_x() - want).abs() <= tol,
            "flipped left at {scale}: fly {} want {want}",
            h.comp.get_fly_x()
        );
        assert!(
            h.comp.get_fly_x() >= 8.0 - 0.01,
            "and still inside the window"
        );
    }
}

#[test]
fn the_flyout_never_runs_off_the_bottom_or_top() {
    for scale in SCALES {
        let h = harness(scale);
        let mut rows = flyout_rows();
        for n in 0..4 {
            let mut c = row(&format!("Child {n}"));
            c.parent = 0;
            rows.push(c);
        }
        open_menu(&h, rows, 20.0, 150.0);
        hover_row(&h, scale, 0);
        let _ = h.render();
        assert!(h.comp.get_fly_open());
        assert!(
            h.comp.get_fly_y() + h.comp.get_fly_h() <= 300.0 - 8.0 + 0.01,
            "bottom at {scale}: {} + {}",
            h.comp.get_fly_y(),
            h.comp.get_fly_h()
        );
        assert!(h.comp.get_fly_y() >= 8.0 - 0.01, "top at {scale}");
    }
}

#[test]
fn leaving_a_flyout_row_gives_a_grace_period_and_reaching_the_flyout_cancels_the_close() {
    let scale = 1.0;
    let h = harness(scale);
    open_menu(&h, flyout_rows(), 20.0, 20.0);
    hover_row(&h, scale, 0);
    assert!(h.comp.get_fly_open());
    // The diagonal path to the flyout crosses the rows below: row 1 does not close it at once.
    hover_row(&h, scale, 1);
    h.advance(150);
    assert!(
        h.comp.get_fly_open(),
        "still open 150 ms after leaving the row"
    );
    // Reaching the flyout inside the grace period cancels the close for good.
    let (fx, fy) = fly_row(&h, scale, 0);
    h.move_to(fx, fy);
    h.advance(0);
    h.advance(600);
    assert!(
        h.comp.get_fly_open(),
        "the pointer in the flyout keeps it up"
    );
    // Back to a plain row and staying there closes it once the grace period is over.
    hover_row(&h, scale, 2);
    h.advance(200);
    assert!(h.comp.get_fly_open(), "200 ms is inside the 300 ms grace");
    h.advance(150);
    assert!(!h.comp.get_fly_open(), "closed after the grace period");
    // The parent row again opens it, and coming back to the parent cancels a pending close.
    hover_row(&h, scale, 0);
    assert!(h.comp.get_fly_open());
    hover_row(&h, scale, 1);
    h.advance(100);
    hover_row(&h, scale, 0);
    h.advance(600);
    assert!(
        h.comp.get_fly_open(),
        "back on the parent cancels the close"
    );
}

#[test]
fn a_keep_open_row_acts_and_leaves_the_menu_and_the_flyout_up() {
    for scale in [1.0_f32, 2.25] {
        let h = harness(scale);
        let mut rows = flyout_rows();
        rows[3].keep_open = true; // Notepad, in the flyout
        rows[1].keep_open = true; // Two, on the panel
        open_menu(&h, rows, 20.0, 20.0);
        hover_row(&h, scale, 0);
        let (fx, fy) = fly_row(&h, scale, 0);
        h.click(fx, fy);
        assert_eq!(
            h.comp.get_picked_index(),
            3,
            "the flyout row reports its flat index"
        );
        assert_eq!(
            h.comp.get_menu_dismissed(),
            0,
            "keepOpen: not dismissed at {scale}"
        );
        assert!(h.comp.get_menu_open() && h.comp.get_fly_open());
        // A second pick (undoing a tick) still works while it stands.
        h.comp.set_picked_index(-1);
        h.click(fx, fy);
        assert_eq!(h.comp.get_picked_index(), 3);
        // A plain flyout row picks and closes the whole menu.
        let (fx2, fy2) = fly_row(&h, scale, 1);
        h.click(fx2, fy2);
        assert_eq!(h.comp.get_picked_index(), 4);
        assert_eq!(
            h.comp.get_menu_dismissed(),
            1,
            "an ordinary row closes at {scale}"
        );
        // A keepOpen row on the panel itself also keeps it up.
        open_menu(
            &h,
            {
                let mut r = flyout_rows();
                r[1].keep_open = true;
                r
            },
            20.0,
            20.0,
        );
        h.comp.set_menu_dismissed(0);
        let (x, y) = top_row(&h, scale, 1);
        h.click(x, y);
        assert_eq!(h.comp.get_picked_index(), 1);
        assert_eq!(h.comp.get_menu_dismissed(), 0);
        assert!(h.comp.get_menu_open());
    }
}

#[test]
fn a_flyout_row_is_flyout_only_unless_it_brings_its_own_pick() {
    let scale = 1.0;
    let h = harness(scale);
    open_menu(&h, flyout_rows(), 20.0, 20.0);
    let (x, y) = top_row(&h, scale, 0);
    h.click(x, y);
    assert_eq!(
        h.comp.get_picked_index(),
        -1,
        "no pick from a flyout-only parent"
    );
    assert_eq!(h.comp.get_menu_dismissed(), 0);
    assert!(
        h.comp.get_menu_open() && h.comp.get_fly_open(),
        "the click leaves the flyout up"
    );
    let mut rows = flyout_rows();
    rows[0].flyout_pick = true;
    open_menu(&h, rows, 20.0, 20.0);
    h.click(x, y);
    assert_eq!(
        h.comp.get_picked_index(),
        0,
        "the parent picks when it brings its own"
    );
    assert_eq!(h.comp.get_menu_dismissed(), 1);
}

/// Two levels (rule 1526): row 0 "Open with" opens Notepad (3) and "Remote Control" (4); row 4 opens "All sessions"
/// (5), "Tab a" (6) and "Deep" (7), a flyout row at level 2 whose child (8) must never show.
fn nested_rows() -> Vec<MenuRow> {
    let mut rows = flyout_rows();
    rows.truncate(4); // Open with, Two, Three, Notepad
    let mut rc = row("Remote Control");
    rc.parent = 0;
    rc.flyout = true;
    rc.hint = "1 of 2".into();
    let mut all = row("All sessions");
    all.parent = 4;
    all.keep_open = true;
    all.check = 3;
    let mut a = row("Tab a");
    a.parent = 4;
    a.keep_open = true;
    a.check = 2;
    let mut deep = row("Deep");
    deep.parent = 4;
    deep.flyout = true;
    let mut deeper = row("Deeper");
    deeper.parent = 7;
    rows.extend([rc, all, a, deep, deeper]);
    rows
}

/// The middle of second-flyout row `i`.
fn fly2_row(h: &Harness<MenusPreview>, scale: f32, i: usize) -> (f32, f32) {
    let hr = hair(scale);
    (
        h.comp.get_fly2_x() + 20.0,
        h.comp.get_fly2_y() + hr + i as f32 * (28.0 + hr) + 14.0,
    )
}

fn hover_at(h: &Harness<MenusPreview>, (x, y): (f32, f32)) {
    h.move_to(x, y);
    h.advance(0);
}

/// Opens `nested_rows` at (x, y) and walks to the second flyout.
fn open_nested(h: &Harness<MenusPreview>, scale: f32, x: f32, y: f32) {
    open_menu(h, nested_rows(), x, y);
    let _ = h.render();
    hover_row(h, scale, 0);
    let _ = h.render();
    hover_at(h, fly_row(h, scale, 1));
    let _ = h.render();
}

#[test]
fn there_are_two_flyout_levels_and_never_three() {
    let scale = 1.0;
    let h = harness(scale);
    open_nested(&h, scale, 20.0, 20.0);
    assert!(h.comp.get_fly_open() && h.comp.get_fly2_open());
    assert_eq!((h.comp.get_open_sub(), h.comp.get_open_sub2()), (0, 4));
    // "Deep" claims a flyout of its own: nothing opens, and nothing replaces the second level.
    hover_at(&h, fly2_row(&h, scale, 2));
    h.advance(600);
    assert_eq!((h.comp.get_open_sub(), h.comp.get_open_sub2()), (0, 4));
    // A flyout row at level 1 opens only its flyout: a click there picks nothing.
    let (fx, fy) = fly_row(&h, scale, 1);
    h.click(fx, fy);
    assert_eq!(h.comp.get_picked_index(), -1);
    assert!(h.comp.get_fly2_open());
}

#[test]
fn the_second_flyout_sits_beside_the_first_overlapping_6_px() {
    for scale in [1.0_f32, 2.25] {
        let h = Harness::new(scale, 700, 300, || MenusPreview::new().unwrap());
        open_nested(&h, scale, 20.0, 20.0);
        assert!(h.comp.get_fly2_open(), "open at {scale}");
        let tol = 1.0 / scale + 0.01;
        let (fx, fw) = (h.comp.get_fly_x(), h.comp.get_fly_w());
        assert!(
            (h.comp.get_fly2_x() - (fx + fw - 6.0)).abs() <= tol,
            "6 px over the first at {scale}: {} vs {}",
            h.comp.get_fly2_x(),
            fx + fw - 6.0
        );
        // Its first row meets its parent row's top (row 1 of the first flyout).
        let parent_top = h.comp.get_fly_y() + hair(scale) + 28.0 + hair(scale);
        assert!(
            (h.comp.get_fly2_y() + hair(scale) - parent_top).abs() <= tol,
            "level with its row at {scale}"
        );
        // Three rows (the level-2 "Deeper" never shows), hairlines between and around.
        let want_h = 3.0 * 28.0 + 4.0 * hair(scale);
        assert!(
            (h.comp.get_fly2_h() - want_h).abs() < 0.01,
            "{}",
            h.comp.get_fly2_h()
        );
    }
}

#[test]
fn the_second_flyout_flips_left_at_the_right_edge() {
    for scale in [1.0_f32, 2.25] {
        let h = Harness::new(scale, 700, 300, || MenusPreview::new().unwrap());
        open_nested(&h, scale, 330.0, 20.0);
        assert!(h.comp.get_fly2_open());
        let (fx, fw) = (h.comp.get_fly_x(), h.comp.get_fly_w());
        let w2 = h.comp.get_fly2_w();
        assert!(fx + fw - 6.0 + w2 > 700.0 - 8.0, "no room on the right");
        let tol = 1.0 / scale + 0.01;
        assert!(
            (h.comp.get_fly2_x() - (fx - w2 + 6.0)).abs() <= tol,
            "flipped left at {scale}"
        );
        assert!(h.comp.get_fly2_x() >= 8.0 - 0.01);
    }
}

#[test]
fn the_second_flyout_stacks_when_no_side_fits() {
    let scale = 1.0;
    let h = harness(scale);
    open_nested(&h, scale, 8.0, 20.0);
    assert!(h.comp.get_fly2_open());
    // Its parent row, row 1 of the first flyout.
    let row_top = h.comp.get_fly_y() + hair(scale) + 28.0 + hair(scale);
    let row_foot = row_top + 28.0;
    let (y2, h2) = (h.comp.get_fly2_y(), h.comp.get_fly2_h());
    assert!(
        y2 >= row_foot - 0.01 || y2 + h2 <= row_top + 0.01,
        "it never lies on its row: {y2}..{} vs {row_top}..{row_foot}",
        y2 + h2
    );
    assert!(h.comp.get_fly2_x() >= 8.0 - 0.01);
    assert!(h.comp.get_fly2_x() + h.comp.get_fly2_w() <= 400.0 - 8.0 + 0.01);
}

#[test]
fn the_second_flyout_caps_and_scrolls() {
    let scale = 1.0;
    let h = harness(scale);
    let mut rows = nested_rows();
    for n in 0..20 {
        let mut c = row(&format!("Session {n}"));
        c.parent = 4;
        rows.push(c);
    }
    open_menu(&h, rows, 20.0, 20.0);
    hover_row(&h, scale, 0);
    hover_at(&h, fly_row(&h, scale, 1));
    let _ = h.render();
    assert!(h.comp.get_fly2_open());
    assert!(h.comp.get_fly2_h() <= 300.0 - 16.0 + 0.01);
    assert!(h.comp.get_fly2_y() >= 8.0 - 0.01);
    assert!(h.comp.get_fly2_y() + h.comp.get_fly2_h() <= 300.0 - 8.0 + 0.01);
}

#[test]
fn leaving_a_level_one_row_closes_level_two_after_the_grace_period() {
    let scale = 1.0;
    let h = Harness::new(scale, 700, 300, || MenusPreview::new().unwrap());
    open_nested(&h, scale, 20.0, 20.0);
    assert!(h.comp.get_fly2_open());
    // Notepad, a plain row of the first flyout.
    hover_at(&h, fly_row(&h, scale, 0));
    h.advance(150);
    assert!(h.comp.get_fly2_open(), "inside the grace period");
    // Reaching the second flyout cancels the close.
    hover_at(&h, fly2_row(&h, scale, 0));
    h.advance(600);
    assert!(h.comp.get_fly2_open(), "the pointer in it keeps it up");
    hover_at(&h, fly_row(&h, scale, 0));
    h.advance(350);
    assert!(!h.comp.get_fly2_open(), "closed after the grace period");
    assert!(h.comp.get_fly_open(), "the first level stays");
    // A plain row of the panel closes both after the grace period.
    hover_at(&h, fly_row(&h, scale, 1));
    assert!(h.comp.get_fly2_open());
    hover_row(&h, scale, 1);
    h.advance(350);
    assert!(!h.comp.get_fly_open() && !h.comp.get_fly2_open());
}

#[test]
fn a_keep_open_row_in_the_second_flyout_leaves_all_three_panels_up() {
    for scale in [1.0_f32, 2.25] {
        let h = Harness::new(scale, 700, 300, || MenusPreview::new().unwrap());
        open_nested(&h, scale, 20.0, 20.0);
        let (x, y) = fly2_row(&h, scale, 1);
        h.click(x, y);
        assert_eq!(h.comp.get_picked_index(), 6, "Tab a by its flat index");
        assert_eq!(h.comp.get_menu_dismissed(), 0);
        assert!(h.comp.get_menu_open() && h.comp.get_fly_open() && h.comp.get_fly2_open());
        // A second click works at once.
        h.comp.set_picked_index(-1);
        h.click(x, y);
        assert_eq!(h.comp.get_picked_index(), 6);
        assert!(h.comp.get_fly2_open());
    }
}

#[test]
fn escape_closes_both_levels() {
    let scale = 1.0;
    let h = Harness::new(scale, 700, 300, || MenusPreview::new().unwrap());
    open_nested(&h, scale, 20.0, 20.0);
    assert!(h.comp.get_fly2_open());
    h.key_text(slint::SharedString::from(slint::platform::Key::Escape).as_str());
    assert_eq!(h.comp.get_menu_dismissed(), 1);
    assert!(!h.comp.get_menu_open());
    open_menu(&h, nested_rows(), 20.0, 20.0);
    assert!(!h.comp.get_fly_open() && !h.comp.get_fly2_open());
    assert_eq!(h.comp.get_open_sub2(), -1);
}

#[test]
fn rows_set_in_place_keep_both_flyouts_open() {
    let scale = 1.0;
    let h = Harness::new(scale, 700, 300, || MenusPreview::new().unwrap());
    open_nested(&h, scale, 20.0, 20.0);
    let model = h.comp.get_menu_rows();
    let mut a = model.row_data(6).expect("row 6");
    a.check = 4;
    a.hint = "Turning on".into();
    a.hint_tone = 1;
    a.disabled = true;
    model.set_row_data(6, a);
    let mut rc = model.row_data(4).expect("row 4");
    rc.hint = "2 of 2".into();
    model.set_row_data(4, rc);
    h.advance(0);
    let _ = h.render();
    assert!(h.comp.get_fly_open() && h.comp.get_fly2_open());
    assert_eq!((h.comp.get_open_sub(), h.comp.get_open_sub2()), (0, 4));
}

#[test]
fn a_nested_flyout_row_shows_its_hint_and_chevron() {
    let scale = 2.0;
    let h = Harness::new(scale, 700, 300, || MenusPreview::new().unwrap());
    open_nested(&h, scale, 20.0, 20.0);
    let f = h.render();
    // A headless picture of both flyouts for a PR, only when asked (software renderer, no window).
    if let Ok(dir) = std::env::var("FLARE_SAVE_MENU_PNG") {
        f.save_png(&std::path::Path::new(&dir).join("menu-two-flyouts-200.png"))
            .unwrap();
    }
    let (fx, fw) = (h.comp.get_fly_x(), h.comp.get_fly_w());
    // Against the row's own ground (a lit row is not the panel's colour), read in its right padding.
    let band = |i: usize, from: f32, to: f32| {
        let (_, cy) = fly_row(&h, scale, i);
        let bg = f.px(h.phys(fx + fw - 4.0), h.phys(cy));
        f.count_where(
            h.phys(fx + fw - from),
            h.phys(cy - 6.0),
            h.phys(fx + fw - to),
            h.phys(cy + 6.0),
            |p| !Frame::near(p, bg, 24),
        )
    };
    // The chevron sits in the last 22 px; the hint before it.
    assert!(
        band(1, 24.0, 8.0) > 0,
        "the Remote Control row has its chevron"
    );
    assert_eq!(band(0, 24.0, 8.0), 0, "Notepad has none");
    assert!(band(1, 80.0, 26.0) > 0, "and its hint");
    // A flyout row of the second level draws no chevron.
    let (x2, w2) = (h.comp.get_fly2_x(), h.comp.get_fly2_w());
    let (_, cy) = fly2_row(&h, scale, 2);
    let bg = f.px(h.phys(x2 + w2 - 4.0), h.phys(cy));
    let n = f.count_where(
        h.phys(x2 + w2 - 24.0),
        h.phys(cy - 6.0),
        h.phys(x2 + w2 - 8.0),
        h.phys(cy + 6.0),
        |p| !Frame::near(p, bg, 24),
    );
    assert_eq!(n, 0, "Deep has no chevron");
}

#[test]
fn escape_closes_the_whole_menu_and_a_fresh_open_starts_without_a_flyout() {
    let scale = 1.0;
    let h = harness(scale);
    open_menu(&h, flyout_rows(), 20.0, 20.0);
    hover_row(&h, scale, 0);
    assert!(h.comp.get_fly_open());
    h.key_text(slint::SharedString::from(slint::platform::Key::Escape).as_str());
    assert_eq!(h.comp.get_menu_dismissed(), 1);
    assert!(!h.comp.get_menu_open());
    open_menu(&h, flyout_rows(), 20.0, 20.0);
    assert!(!h.comp.get_fly_open(), "a reopened menu has no flyout up");
}

#[test]
fn a_press_on_the_flyout_does_not_dismiss_and_one_outside_both_does() {
    let scale = 1.0;
    let h = harness(scale);
    open_menu(&h, flyout_rows(), 20.0, 20.0);
    hover_row(&h, scale, 0);
    // The hairline between the two flyout rows is panel, not a row: still not "outside".
    let hr = hair(scale);
    h.click(
        h.comp.get_fly_x() + 20.0,
        h.comp.get_fly_y() + hr + 28.0 + hr / 2.0,
    );
    assert_eq!(h.comp.get_menu_dismissed(), 0);
    h.click(390.0, 290.0);
    assert_eq!(h.comp.get_menu_dismissed(), 1);
}

// ---- Audit 2026-11-18 (issue #273), findings 20 and 22: a flyout with no room on either side, and tall menus ----

#[test]
fn a_flyout_with_no_room_on_either_side_drops_below_its_row_and_never_covers_it() {
    // Finding 20: in a 300 px window a 156 px panel and a 176 px flyout never fit side by side. The flyout used to
    // clamp to x 8 and lie on its own parent row, under the pointer.
    for scale in SCALES {
        let h = Harness::new(scale, 300, 300, || MenusPreview::new().unwrap());
        open_menu(&h, flyout_rows(), 60.0, 40.0);
        let _ = h.render();
        let (px, py) = (h.comp.get_panel_x(), h.comp.get_panel_y());
        let (rx, ry) = top_row(&h, scale, 0);
        h.move_to(rx, ry);
        h.advance(0);
        let _ = h.render();
        assert!(h.comp.get_fly_open(), "the flyout opens at {scale}");
        let (fx, fy) = (h.comp.get_fly_x(), h.comp.get_fly_y());
        let (fw, fh) = (h.comp.get_fly_w(), h.comp.get_fly_h());
        assert_eq!(
            (h.comp.get_panel_x(), h.comp.get_panel_y()),
            (px, py),
            "the panel stays put at {scale}"
        );
        let hr = hair(scale);
        let row_foot = py + hr + 28.0;
        assert!(
            fy >= row_foot - 0.01,
            "the flyout starts under its row at {scale}: {fy} for {row_foot}"
        );
        assert!(
            !(rx >= fx && rx < fx + fw && ry >= fy && ry < fy + fh),
            "the pointer on the parent row is not under the flyout at {scale}"
        );
        assert!(
            fx >= 8.0 - 0.01 && fx + fw <= 300.0 - 8.0 + 0.01,
            "inside the window at {scale}: {fx} + {fw}"
        );
        assert!(fy + fh <= 300.0 - 8.0 + 0.01, "above the foot at {scale}");
        // Straight down from the row is the flyout's first row: it stays up and does not move.
        let (cx, cy) = fly_row(&h, scale, 0);
        h.move_to(cx, cy);
        h.advance(0);
        h.advance(600);
        assert!(h.comp.get_fly_open(), "still up at {scale}");
        assert_eq!(
            (h.comp.get_fly_x(), h.comp.get_fly_y()),
            (fx, fy),
            "the flyout does not jump at {scale}"
        );
    }
}

#[test]
fn a_flyout_with_no_room_on_either_side_goes_above_its_row_near_the_foot() {
    let scale = 1.0;
    let h = Harness::new(scale, 300, 300, || MenusPreview::new().unwrap());
    // Near the foot with four children: the flyout has no room under row 0, so it hangs above it.
    let mut rows = flyout_rows();
    for n in 0..2 {
        let mut c = row(&format!("More {n}"));
        c.parent = 0;
        rows.push(c);
    }
    open_menu(&h, rows, 60.0, 220.0);
    let _ = h.render();
    let py = h.comp.get_panel_y();
    hover_row(&h, scale, 0);
    let _ = h.render();
    assert!(h.comp.get_fly_open());
    let (fy, fh) = (h.comp.get_fly_y(), h.comp.get_fly_h());
    assert!(
        fy + fh <= py + hair(scale) + 0.01,
        "it ends above the row: {fy} + {fh} for {py}"
    );
    assert!(fy >= 8.0 - 0.01);
}

/// `n` plain rows: a menu taller than the 300 px window.
fn tall_rows(n: usize) -> Vec<MenuRow> {
    (0..n).map(|i| row(&format!("Pin {i}"))).collect()
}

#[test]
fn a_menu_taller_than_the_window_is_capped_and_scrolls_to_its_last_row() {
    // Finding 22: the panel was as tall as its rows, so y went negative and the rows left the window.
    for scale in SCALES {
        let h = harness(scale);
        open_menu(&h, tall_rows(40), 20.0, 20.0);
        let _ = h.render();
        let (py, ph) = (h.comp.get_panel_y(), h.comp.get_panel_h());
        assert!(py >= 8.0 - 0.01, "top {py} at {scale}");
        assert!(py + ph <= 300.0 - 8.0 + 0.01, "foot {} at {scale}", py + ph);
        // The wheel brings the last row into view, and a click picks it.
        let x = h.comp.get_panel_x() + 40.0;
        h.wheel(x, py + 40.0, 0.0, -5000.0);
        h.advance(0);
        let _ = h.render();
        h.click(x, py + ph - hair(scale) - 14.0);
        assert_eq!(h.comp.get_picked_index(), 39, "the last row at {scale}");
    }
}

#[test]
fn a_tall_dropdown_stays_in_the_window() {
    for scale in SCALES {
        let h = harness(scale);
        open_drop(&h, tall_rows(40), 292.0, 140.0, 174.0);
        let (py, ph) = (h.comp.get_panel_y(), h.comp.get_panel_h());
        assert!(
            py >= 8.0 - 0.01 && py + ph <= 300.0 - 8.0 + 0.01,
            "{py} + {ph} at {scale}"
        );
    }
}

#[test]
fn a_flyout_taller_than_the_window_is_capped_and_scrolls() {
    for scale in SCALES {
        let h = harness(scale);
        let mut rows = flyout_rows();
        for n in 0..40 {
            let mut c = row(&format!("Child {n}"));
            c.parent = 0;
            rows.push(c);
        }
        open_menu(&h, rows, 20.0, 20.0);
        hover_row(&h, scale, 0);
        let _ = h.render();
        assert!(h.comp.get_fly_open());
        let (fy, fh) = (h.comp.get_fly_y(), h.comp.get_fly_h());
        assert!(
            fy >= 8.0 - 0.01 && fy + fh <= 300.0 - 8.0 + 0.01,
            "{fy} + {fh} at {scale}"
        );
        // Into the flyout, then the wheel: the last child (flat row 44) is picked.
        let (cx, cy) = fly_row(&h, scale, 0);
        h.move_to(cx, cy);
        h.advance(0);
        h.wheel(cx, cy, 0.0, -5000.0);
        h.advance(0);
        let _ = h.render();
        h.click(cx, fy + fh - hair(scale) - 14.0);
        assert_eq!(h.comp.get_picked_index(), 44, "the last child at {scale}");
    }
}

// ---- Rule 1724: the keys walk the menu and open a flyout ----

fn key(h: &Harness<MenusPreview>, k: slint::platform::Key) {
    h.key_text(slint::SharedString::from(k).as_str());
    h.advance(0);
}

/// Row 0 "Open with" holds Notepad (4), Paint (5, greyed) and Photos (6); row 1 is plain, row 2 greyed, row 3 plain.
fn keyed_rows() -> Vec<MenuRow> {
    let mut a = row("Open with");
    a.flyout = true;
    let mut grey = row("Three");
    grey.disabled = true;
    let mut x = row("Notepad");
    x.parent = 0;
    let mut y = row("Paint");
    y.parent = 0;
    y.disabled = true;
    let mut z = row("Photos");
    z.parent = 0;
    vec![a, row("Two"), grey, row("Four"), x, y, z]
}

/// Rule 1724: the links skip greyed rows, stay in their level and wrap; a flyout row points at its first live child.
#[test]
fn the_links_skip_greyed_rows_and_wrap_in_their_level() {
    let mut rows = keyed_rows();
    crate::appctl::link_menu_rows(&mut rows);
    let down: Vec<i32> = rows.iter().map(|r| r.nav_down - 1).collect();
    let up: Vec<i32> = rows.iter().map(|r| r.nav_up - 1).collect();
    assert_eq!(down, [1, 3, 3, 0, 6, 6, 4]);
    assert_eq!(up, [3, 0, 1, 1, 6, 4, 4]);
    assert_eq!(rows[0].nav_in - 1, 4);
    assert!(rows[1..].iter().all(|r| r.nav_in == 0));
    // Every row greyed: nowhere to go.
    let mut all_grey = vec![row("a"), row("b")];
    all_grey.iter_mut().for_each(|r| r.disabled = true);
    crate::appctl::link_menu_rows(&mut all_grey);
    assert!(all_grey.iter().all(|r| r.nav_down == 0 && r.nav_up == 0));
}

/// Rule 1724: Down and Up walk the menu's live rows and wrap, Right opens the flyout beside its row with its first
/// live row keyed, Left goes back, Enter picks and the menu closes.
#[test]
fn the_keys_walk_the_rows_open_the_flyout_and_pick() {
    use slint::platform::Key;
    for scale in SCALES {
        let h = harness(scale);
        open_menu(&h, keyed_rows(), 20.0, 20.0);
        let _ = h.render();
        assert_eq!(h.comp.get_menu_kb(), -1, "nothing keyed at first");
        key(&h, Key::DownArrow);
        assert_eq!(h.comp.get_menu_kb(), 0);
        assert!(h.comp.get_menu_kb_shown());
        key(&h, Key::DownArrow);
        key(&h, Key::DownArrow);
        assert_eq!(h.comp.get_menu_kb(), 3, "the greyed row is skipped");
        key(&h, Key::DownArrow);
        assert_eq!(h.comp.get_menu_kb(), 0, "wraps");
        key(&h, Key::UpArrow);
        assert_eq!(h.comp.get_menu_kb(), 3, "wraps back");
        key(&h, Key::UpArrow);
        key(&h, Key::UpArrow);
        assert_eq!(h.comp.get_menu_kb(), 0);
        let _ = h.render();
        key(&h, Key::RightArrow);
        let f = h.render();
        assert!(h.comp.get_fly_open(), "Right opens the flyout at {scale}");
        assert_eq!(h.comp.get_menu_kb(), 4, "its first row keyed");
        // Beside its row, level with it, as a hover opens it.
        let tol = 1.0 / scale + 0.01;
        let (px, pw) = (h.comp.get_panel_x(), h.comp.get_panel_w());
        assert!(
            (h.comp.get_fly_x() - (px + pw - 6.0)).abs() <= tol,
            "at {scale}"
        );
        let row_top = h.comp.get_panel_y() + hair(scale);
        assert!(
            (h.comp.get_fly_y() + hair(scale) - row_top).abs() <= tol,
            "level with its row at {scale}"
        );
        // The keyed row is lit.
        let (lx, ly) = fly_row(&h, scale, 0);
        assert!(
            !Frame::near(f.px(h.phys(lx + 100.0), h.phys(ly)), SIDE_FLAT, 2),
            "the keyed row is lit at {scale}"
        );
        key(&h, Key::DownArrow);
        assert_eq!(h.comp.get_menu_kb(), 6, "the greyed child is skipped");
        key(&h, Key::LeftArrow);
        assert!(!h.comp.get_fly_open(), "Left closes the flyout");
        assert_eq!(h.comp.get_menu_kb(), 0, "back on its row");
        key(&h, Key::Return);
        assert!(h.comp.get_fly_open(), "Enter on a flyout row opens it");
        key(&h, Key::DownArrow);
        key(&h, Key::Return);
        assert_eq!(h.comp.get_picked_index(), 6, "Enter picks the keyed row");
        assert!(!h.comp.get_menu_open(), "and the menu closes");
    }
}

/// Rule 1724: Escape in a keyed flyout goes back to its row, then closes the menu; a flyout the keys open flips left
/// at the window's right edge as a hovered one does.
#[test]
fn escape_steps_back_and_a_keyed_flyout_flips_at_the_edge() {
    use slint::platform::Key;
    let h = harness(1.0);
    open_menu(&h, keyed_rows(), 330.0, 20.0);
    let _ = h.render();
    key(&h, Key::DownArrow);
    let _ = h.render();
    key(&h, Key::RightArrow);
    let _ = h.render();
    assert!(h.comp.get_fly_open());
    assert!(
        h.comp.get_fly_x() < h.comp.get_panel_x(),
        "flipped left: fly {} panel {}",
        h.comp.get_fly_x(),
        h.comp.get_panel_x()
    );
    assert!(h.comp.get_fly_x() >= 8.0);
    key(&h, Key::Escape);
    assert!(!h.comp.get_fly_open());
    assert!(h.comp.get_menu_open(), "one step back only");
    assert_eq!(h.comp.get_menu_kb(), 0);
    key(&h, Key::Escape);
    assert!(!h.comp.get_menu_open());
}

/// Rule 1724: the pointer takes the keys' row over: a hover moves the keys there and its light is the hover's.
#[test]
fn a_hover_takes_the_keys_row_over() {
    use slint::platform::Key;
    let scale = 1.0;
    let h = harness(scale);
    open_menu(&h, keyed_rows(), 20.0, 20.0);
    let _ = h.render();
    key(&h, Key::DownArrow);
    hover_row(&h, scale, 3);
    assert_eq!(h.comp.get_menu_kb(), 3);
    assert!(!h.comp.get_menu_kb_shown());
    key(&h, Key::UpArrow);
    assert_eq!(
        h.comp.get_menu_kb(),
        1,
        "the keys go on from the hovered row"
    );
}
