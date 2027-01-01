//! Component and flow tests of the Milestone 5 terminal (Tasks 17 to 25); headless only.

// badge
// The Copied badge (Task 18): drawn at the bottom centre, 24 px up, at every display scaling.

use crate::BadgePreview;
use crate::ui_harness::{Frame, Harness, SCALES};

/// `Theme.ground`, `Theme.control` and `Theme.divider` over the ground (the hairline blends).
const GROUND: [u8; 4] = [23, 23, 23, 255];
const CONTROL: [u8; 4] = [30, 30, 29, 255];
const DIVIDER: [u8; 4] = [39, 39, 39, 255];

fn badge(scale: f32) -> Harness<BadgePreview> {
    Harness::new(scale, 400, 300, || BadgePreview::new().unwrap())
}

fn is_ink(p: [u8; 4]) -> bool {
    !Frame::near(p, GROUND, 2)
}

#[test]
fn the_badge_is_not_drawn_while_gone() {
    let h = badge(1.0);
    h.comp.set_phase(0);
    h.advance(0);
    let f = h.render();
    assert_eq!(f.count_where(0, 0, f.w, f.h, is_ink), 0);
}

#[test]
fn the_pill_is_centred_and_24_px_from_the_bottom_at_every_scale() {
    for s in SCALES {
        let h = badge(s);
        h.comp.set_phase(1);
        h.advance(500);
        let f = h.render();
        let (x0, _, x1, y1) = f
            .bbox_where(0, 0, f.w, f.h, is_ink)
            .unwrap_or_else(|| panic!("scale {s}: no pill drawn"));
        let centre = (x0 + x1 + 1) as f32 / 2.0;
        assert!(
            (centre - f.w as f32 / 2.0).abs() <= 1.0,
            "scale {s}: centre {centre} of width {}",
            f.w
        );
        let bottom = y1 + 1;
        let want = f.h - (24.0 * s).round() as u32;
        assert!(
            bottom.abs_diff(want) <= 1,
            "scale {s}: bottom {bottom}, want {want}"
        );
    }
}

#[test]
fn the_pill_has_a_hairline_border_and_a_fill() {
    for s in [1.0_f32, 2.25] {
        let h = badge(s);
        h.comp.set_phase(1);
        h.advance(500);
        let f = h.render();
        let (x0, y0, x1, y1) = f
            .bbox_where(0, 0, f.w, f.h, is_ink)
            .unwrap_or_else(|| panic!("scale {s}: no pill drawn"));
        let mid = (y0 + y1) / 2;
        let hair = (s.floor().max(1.0)) as u32;
        let border = f.run_len_h(mid, x0, |p| Frame::near(p, DIVIDER, 4));
        assert!(
            border.abs_diff(hair) <= 1,
            "scale {s}: border run {border}, want {hair}"
        );
        let interior = f.px(x0 + hair + 3, mid);
        assert!(
            Frame::near(interior, CONTROL, 2),
            "scale {s}: interior {interior:?}"
        );
        assert!(x1 > x0 && y1 > y0);
    }
}

/// Parity line 48: the badge is neutral and flat, with no shadow (PT CopiedBadge.tsx).
#[test]
fn the_pill_casts_no_shadow() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/ui/badge.slint");
    let src = std::fs::read_to_string(path).expect("badge.slint"); // sync-ok: test code only
    assert!(!src.contains("drop-shadow"), "the Copied badge is flat");
}

#[test]
fn leaving_fades_out() {
    let h = badge(1.0);
    h.comp.set_phase(1);
    h.advance(500);
    h.comp.set_phase(2);
    h.advance(200);
    let f = h.render();
    assert_eq!(f.count_where(0, 0, f.w, f.h, is_ink), 0);
}

// find bar
// The find bar (Task 17): 332 x 28 plus two hairlines, 12 px from the top right, no shadow.

use crate::FindBarPreview;

/// `Theme.side-flat`, and `Theme.hover` blended over it.
const SIDE_FLAT: [u8; 4] = [31, 31, 30, 255];
const HOVER_OVER_SIDE: [u8; 4] = [44, 44, 43, 255];
const BORDER_OVER_SIDE: [u8; 4] = [46, 46, 45, 255];

fn find(scale: f32) -> Harness<FindBarPreview> {
    let h = Harness::new(scale, 800, 400, || FindBarPreview::new().unwrap());
    h.comp.set_open(true);
    h.advance(0);
    h
}

fn not_ground(p: [u8; 4]) -> bool {
    !Frame::near(p, GROUND, 2)
}

fn bar_box(f: &Frame, s: f32) -> (u32, u32, u32, u32) {
    f.bbox_where(0, 0, f.w, f.h, not_ground)
        .unwrap_or_else(|| panic!("scale {s}: no bar drawn"))
}

fn hair_of(s: f32) -> u32 {
    s.floor().max(1.0) as u32
}

#[test]
fn the_bar_sits_12_px_from_the_top_right_at_every_scale() {
    for s in SCALES {
        let h = find(s);
        let f = h.render();
        let (_, y0, x1, _) = bar_box(&f, s);
        let right_gap = f.w - (x1 + 1);
        let want = (12.0 * s).round() as u32;
        assert!(
            right_gap.abs_diff(want) <= 1,
            "scale {s}: right gap {right_gap}, want {want}"
        );
        assert!(
            y0.abs_diff(want) <= 1,
            "scale {s}: top gap {y0}, want {want}"
        );
    }
}

#[test]
fn the_bar_is_332_by_28_plus_two_hairlines() {
    for s in SCALES {
        let h = find(s);
        let f = h.render();
        let (x0, y0, x1, y1) = bar_box(&f, s);
        let hair = hair_of(s);
        let w = x1 + 1 - x0;
        let ht = y1 + 1 - y0;
        let want_w = (332.0 * s).round() as u32 + 2 * hair;
        let want_h = (28.0 * s).round() as u32 + 2 * hair;
        assert!(
            w.abs_diff(want_w) <= 1,
            "scale {s}: width {w}, want {want_w}"
        );
        assert!(
            ht.abs_diff(want_h) <= 1,
            "scale {s}: height {ht}, want {want_h}"
        );
    }
}

/// Rule 1347: in the narrowest terminal (MIN_GRID, 320 px) the bar stays whole: it starts at least 4 px in from the
/// left, it ends 12 px from the right, and the input shrinks to make room (the readout and buttons keep their size).
#[test]
fn the_bar_fits_the_narrowest_terminal() {
    for s in SCALES {
        let h = Harness::new(s, 320, 200, || FindBarPreview::new().unwrap());
        h.comp.set_open(true);
        h.advance(0);
        let f = h.render();
        let (x0, _, x1, _) = bar_box(&f, s);
        let floor = (4.0 * s).round() as u32;
        assert!(
            x0 + 1 >= floor,
            "scale {s}: the bar starts at {x0}, under {floor}"
        );
        let right_gap = f.w - (x1 + 1);
        let want = (12.0 * s).round() as u32;
        assert!(
            right_gap.abs_diff(want) <= 1,
            "scale {s}: right gap {right_gap}, want {want}"
        );
        // Typing still reaches the input, and the close button at the right still answers.
        h.comp.invoke_focus_input();
        h.key_text("abc");
        h.advance(0);
        assert_eq!(h.comp.get_last_query().as_str(), "abc", "scale {s}");
        h.click(320.0 - 12.0 - 8.0 - 10.0, 12.0 + 14.0);
        assert_eq!(h.comp.get_close_count(), 1, "scale {s}");
    }
}

#[test]
fn the_border_is_a_hairline_and_the_fill_is_side_flat() {
    for s in [1.0_f32, 1.5, 2.25] {
        let h = find(s);
        let f = h.render();
        let (x0, y0, _, y1) = bar_box(&f, s);
        let mid = (y0 + y1) / 2;
        let hair = hair_of(s);
        let border = f.run_len_h(mid, x0, |p| Frame::near(p, BORDER_OVER_SIDE, 4));
        assert!(
            border.abs_diff(hair) <= 1,
            "scale {s}: border run {border}, want {hair}"
        );
        let interior = f.px(x0 + hair + 2, mid);
        assert!(
            Frame::near(interior, SIDE_FLAT, 2),
            "scale {s}: interior {interior:?}"
        );
    }
}

#[test]
fn there_is_no_shadow() {
    for s in [1.0_f32, 2.0] {
        let h = find(s);
        let f = h.render();
        let (x0, y0, x1, y1) = bar_box(&f, s);
        let mid_y = (y0 + y1) / 2;
        let mid_x = (x0 + x1) / 2;
        for d in [1u32, 3, 6] {
            let samples = [
                f.px(x0 - d, mid_y),
                f.px(mid_x, y1 + d),
                f.px(mid_x, y0 - d),
            ];
            for p in samples {
                assert!(Frame::near(p, GROUND, 1), "scale {s}, {d} px out: {p:?}");
            }
        }
    }
}

#[test]
fn typing_reports_the_query_and_enter_steps() {
    let h = find(1.0);
    h.comp.invoke_focus_input();
    h.key_text("abc");
    assert_eq!(h.comp.get_last_query().as_str(), "abc");
    h.key_text("\n");
    assert_eq!(h.comp.get_next_count(), 1);
    h.key_with(true, false, "\n");
    assert_eq!(h.comp.get_previous_count(), 1);
    assert_eq!(h.comp.get_next_count(), 1);
    h.key_text("\u{1b}");
    assert_eq!(h.comp.get_close_count(), 1);
    assert_eq!(h.comp.get_query().as_str(), "abc");
}

#[test]
fn the_placeholder_is_drawn_only_while_empty() {
    let h = find(1.0);
    let f = h.render();
    let (x0, y0, _, y1) = bar_box(&f, 1.0);
    let in_x0 = x0 + 1 + 8;
    let in_x1 = in_x0 + 180;
    let ink = |p: [u8; 4]| !Frame::near(p, SIDE_FLAT, 8);
    let empty = f
        .bbox_where(in_x0, y0 + 2, in_x1, y1, ink)
        .expect("the placeholder is drawn while empty");
    assert!(empty.2 - empty.0 > 40, "placeholder spans {empty:?}");
    h.comp.set_query("x".into());
    h.advance(0);
    let f = h.render();
    let typed = f.bbox_where(in_x0, y0 + 2, in_x1, y1, ink);
    let width = typed.map_or(0, |b| b.2 - b.0);
    assert!(width < 20, "only the typed letter remains: {typed:?}");
}

#[test]
fn opening_focuses_the_input() {
    let h = find(1.0);
    h.comp.set_open(false);
    h.advance(0);
    h.comp.set_open(true);
    h.advance(0);
    h.key_text("z");
    assert_eq!(h.comp.get_query().as_str(), "z");
}

#[test]
fn the_readout_is_right_aligned_with_a_52_px_minimum() {
    for s in [1.0_f32, 2.0] {
        let h = find(s);
        h.comp.set_readout("3 of 12".into());
        h.advance(0);
        let f = h.render();
        let (x0, y0, _, y1) = bar_box(&f, s);
        let hair = hair_of(s);
        let box_x0 = x0 + hair + ((8.0 + 180.0 + 6.0) * s).round() as u32;
        let box_x1 = box_x0 + (52.0 * s).round() as u32;
        let ink = |p: [u8; 4]| !Frame::near(p, SIDE_FLAT, 8);
        let b = f
            .bbox_where(box_x0, y0 + hair, box_x1, y1 + 1 - hair, ink)
            .unwrap_or_else(|| panic!("scale {s}: no readout ink"));
        let gap = (box_x1 - 1).abs_diff(b.2);
        assert!(
            gap <= s.ceil() as u32 + 1,
            "scale {s}: ink right {} box right {}",
            b.2,
            box_x1 - 1
        );
        h.comp.set_readout("".into());
        h.advance(0);
        let f2 = h.render();
        assert!(
            f2.bbox_where(box_x0, y0 + hair, box_x1, y1 + 1 - hair, ink)
                .is_none(),
            "scale {s}: ink with no readout"
        );
        let (a, _, c, _) = bar_box(&f2, s);
        let want = (332.0 * s).round() as u32 + 2 * hair;
        assert!((c + 1 - a).abs_diff(want) <= 1, "scale {s}: width changed");
    }
}

#[test]
fn previous_and_next_do_nothing_without_hits() {
    let h = find(1.0);
    h.comp.set_can_step(false);
    h.advance(0);
    h.click(718.0, 26.0);
    h.click(744.0, 26.0);
    assert_eq!(
        (h.comp.get_previous_count(), h.comp.get_next_count()),
        (0, 0)
    );
    h.click(770.0, 26.0);
    assert_eq!(h.comp.get_close_count(), 1);
    h.comp.set_can_step(true);
    h.advance(0);
    h.click(718.0, 26.0);
    h.click(744.0, 26.0);
    assert_eq!(
        (h.comp.get_previous_count(), h.comp.get_next_count()),
        (1, 1)
    );
}

#[test]
fn a_hovered_button_lights_a_20_px_square() {
    for s in SCALES {
        let h = find(s);
        h.comp.set_can_step(true);
        h.advance(0);
        h.move_to(744.0, 26.0);
        h.advance(0);
        let f = h.render();
        let (bx0, by0, bx1, by1) = bar_box(&f, s);
        let hair = hair_of(s);
        let b = f
            .bbox_where(
                h.phys(744.0 - 14.0).max(bx0 + hair),
                by0 + hair,
                h.phys(744.0 + 14.0).min(bx1 + 1 - hair),
                by1 + 1 - hair,
                |p| Frame::near(p, HOVER_OVER_SIDE, 2),
            )
            .unwrap_or_else(|| panic!("scale {s}: no hover fill"));
        let want = (20.0 * s).round() as u32;
        assert!(
            (b.2 + 1 - b.0).abs_diff(want) <= 1,
            "scale {s}: width {}",
            b.2 + 1 - b.0
        );
        assert!(
            (b.3 + 1 - b.1).abs_diff(want) <= 1,
            "scale {s}: height {}",
            b.3 + 1 - b.1
        );
    }
}

#[test]
fn no_hex_colour_literal_in_find_slint() {
    let text = include_str!("../../ui/find.slint");
    for (i, _) in text.match_indices('#') {
        let run: String = text[i + 1..]
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .collect();
        let lower = run.to_ascii_lowercase();
        assert!(
            run.is_empty() || lower.starts_with("ffffff") || lower.starts_with("000000"),
            "find.slint holds the colour #{run}"
        );
    }
}

// grid area
// The grid pointer area, the find bar and the badge in the assembled window (Task 19).

mod grid_area {
    use std::cell::RefCell;
    use std::rc::Rc;

    use slint::platform::PointerEventButton;

    use crate::AppWindow;
    use crate::ui_harness::{Frame, Harness, SCALES};

    type Call = (i32, i32, f32, f32, bool, bool, bool);

    fn window(scale: f32) -> (Harness<AppWindow>, Rc<RefCell<Vec<Call>>>) {
        let h = Harness::new(scale, 1000, 640, || {
            AppWindow::new().expect("the window builds")
        });
        let calls: Rc<RefCell<Vec<Call>>> = Rc::default();
        let sink = calls.clone();
        h.comp.on_grid_pointer(move |k, b, x, y, c, s, a| {
            sink.borrow_mut().push((k, b, x, y, c, s, a));
        });
        h.advance(0);
        (h, calls)
    }

    #[test]
    fn down_up_and_move_are_reported_with_button_and_modifiers() {
        let (h, calls) = window(1.0);
        h.move_to(300.0, 200.0);
        h.press(300.0, 200.0, PointerEventButton::Left);
        h.move_to(320.0, 210.0);
        h.release(320.0, 210.0, PointerEventButton::Left);
        let c = calls.borrow().clone();
        assert!(c.iter().any(|x| x.0 == 0 && x.1 == 0), "{c:?}");
        assert!(c.iter().any(|x| x.0 == 2), "{c:?}");
        assert!(c.iter().any(|x| x.0 == 1 && x.1 == 0), "{c:?}");
        calls.borrow_mut().clear();
        h.press(300.0, 200.0, PointerEventButton::Right);
        h.release(300.0, 200.0, PointerEventButton::Right);
        assert!(calls.borrow().iter().any(|x| x.0 == 0 && x.1 == 2));
        calls.borrow_mut().clear();
        h.press(300.0, 200.0, PointerEventButton::Middle);
        h.release(300.0, 200.0, PointerEventButton::Middle);
        assert!(calls.borrow().iter().any(|x| x.0 == 0 && x.1 == 1));
    }

    #[test]
    fn positions_are_relative_to_the_grid_area() {
        for s in [1.0_f32, 1.5, 2.25] {
            let (h, calls) = window(s);
            h.press(100.0, 36.0 + 50.0, PointerEventButton::Left);
            let c = calls.borrow().clone();
            let d = c.iter().find(|x| x.0 == 0).expect("a press");
            assert!(
                (d.2 - (100.0 - h.comp.get_grid_left())).abs() <= 0.5,
                "scale {s}: {d:?}"
            );
            assert!((d.3 - 50.0).abs() <= 0.5, "scale {s}: {d:?}");
        }
    }

    #[test]
    fn a_drag_keeps_reporting_outside_the_area() {
        let (h, calls) = window(1.0);
        h.press(300.0, 200.0, PointerEventButton::Left);
        h.move_to(300.0, 6.0);
        h.release(300.0, 6.0, PointerEventButton::Left);
        let c = calls.borrow().clone();
        assert!(c.iter().any(|x| x.0 == 2 && x.3 < 0.0), "{c:?}");
        assert!(c.iter().any(|x| x.0 == 1), "{c:?}");
    }

    #[test]
    fn the_find_bar_is_inside_the_grid_area() {
        for s in SCALES {
            let (h, _) = window(s);
            h.comp.set_find_open(true);
            h.advance(0);
            let f = h.render();
            let red = [255, 0, 0, 255];
            let top = h.phys(h.comp.get_grid_top());
            let ink = |p: [u8; 4]| !Frame::near(p, [23, 23, 23, 255], 2) && !Frame::near(p, red, 2);
            let (_, y0, x1, _) = f
                .bbox_where(h.phys(500.0), top + 1, f.w, top + h.phys(60.0), ink)
                .unwrap_or_else(|| panic!("scale {s}: no bar"));
            let want = h.phys(12.0);
            assert!((f.w - (x1 + 1)).abs_diff(want) <= 1, "scale {s}: right gap");
            assert!((y0 - top).abs_diff(want) <= 1, "scale {s}: top gap");
        }
    }

    #[test]
    fn a_click_on_the_bar_does_not_reach_the_grid() {
        let (h, calls) = window(1.0);
        h.comp.set_find_open(true);
        h.advance(0);
        // Inside the bar (334 wide, 12 px from the right and from the grid top), off the controls.
        let x = 988.0 - 334.0 + 1.0;
        let y = 36.0 + 12.0 + 14.0;
        h.press(x, y, PointerEventButton::Left);
        h.release(x, y, PointerEventButton::Left);
        assert!(
            calls.borrow().iter().all(|c| c.0 != 0),
            "{:?}",
            calls.borrow()
        );
    }

    #[test]
    fn a_closed_bar_takes_no_pointer() {
        let (h, calls) = window(1.0);
        h.press(900.0, 36.0 + 26.0, PointerEventButton::Left);
        assert!(calls.borrow().iter().any(|c| c.0 == 0));
    }

    #[test]
    fn typing_in_the_bar_reaches_find_edited() {
        let (h, _) = window(1.0);
        let got: Rc<RefCell<String>> = Rc::default();
        let sink = got.clone();
        h.comp
            .on_find_edited(move |q| *sink.borrow_mut() = q.to_string());
        h.comp.set_find_open(true);
        h.advance(0);
        h.comp.invoke_focus_find();
        h.key_text("ab");
        assert_eq!(got.borrow().as_str(), "ab");
        assert!(h.comp.get_find_input_focused());
    }

    #[test]
    fn focus_terminal_takes_the_keys_back() {
        let (h, _) = window(1.0);
        h.comp.set_find_open(true);
        h.advance(0);
        h.comp.invoke_focus_find();
        h.comp.invoke_focus_terminal();
        h.key_text(&String::from(char::from(slint::platform::Key::F12)));
        assert!(h.comp.get_overlay_visible());
        assert!(!h.comp.get_find_input_focused());
    }

    #[test]
    fn the_badge_draws_over_the_grid() {
        let (h, _) = window(1.0);
        let before = h.render();
        h.comp.set_copied_phase(1);
        h.advance(500);
        let with = h.render();
        let (w, hh) = (with.w, with.h);
        let diff = |a: &Frame, b: &Frame| {
            let mut n = 0;
            for y in hh - 80..hh {
                for x in w / 2 - 100..w / 2 + 100 {
                    if a.px(x, y) != b.px(x, y) {
                        n += 1;
                    }
                }
            }
            n
        };
        assert!(diff(&before, &with) > 50);
        h.comp.set_copied_phase(0);
        h.advance(500);
        assert_eq!(diff(&before, &h.render()), 0);
    }

    #[test]
    fn grid_origin_is_the_title_row_height() {
        for s in SCALES {
            let (h, _) = window(s);
            assert_eq!(h.comp.get_grid_top(), 36.0, "scale {s}");
            assert_eq!(h.comp.get_grid_left(), 0.0, "scale {s}");
        }
    }
}

// flows
// The input flows through the real window (Task 25): a `Harness<AppWindow>` plus an `AppCtl` over the
// fakes (fake pty, in-memory clipboard, recording openers, a settable clock), with the real grid host
// painting the live tab so a test reads pixels. Keys go through `AppCtl::on_key` first, the way the
// winit filter does; what the shell would get is read whole from the fake pty. Each test names the
// Prism Terminal e2e scenario it ports.

mod flow {
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, VecDeque};
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use flare_agent::keys::AgentView;
    use flare_agent::kinds::AgentKind;
    use flare_ctl::Method;
    use flare_render::glyph::{FakeGlyphs, GlyphBitmap, GlyphKey, GlyphKind, GlyphSource};
    use flare_render::metrics::{BASE_FONT_PX, CellMetrics, FontUnits, cell_metrics_at};
    use flare_settings::kv::PrefStore;
    use flare_shells::list::ShellDef;
    use flare_tabs::restore::{NoSessions, SavedTab, SavedTabs, tabs_json};
    use flare_tabs::tabs_store::TabsStore;
    use flare_term::fake::{FakeShells, FakeSpawner, FakeState};
    use flare_term::handle::TermHandle;
    use flare_term::keys::KeyEvent;
    use flare_win::clipboard_port::{ClipboardPort, MemoryClipboard};
    use flare_win::pick::PickWhat;
    use flare_win::window_state::WindowStateStore;
    use slint::platform::PointerEventButton;
    use slint::{ComponentHandle, Model};

    use crate::AppWindow;
    use crate::appctl::{AppCtl, Deps, KeyOutcome, Post, TermPorts, UiMsg};
    use crate::host::{GridHost, GridPainter};
    use crate::live::LiveSource;
    use crate::openers::{OpenedRecord, RecordingOpeners};
    use crate::tab_host::TabHost;
    use crate::term_menu::{ATTACH_FILES, ATTACH_FOLDER};
    use crate::ui_harness::{Frame, Harness, SCALES};

    type Queue = Arc<Mutex<VecDeque<UiMsg>>>;

    /// `Palette::pt_default().bg`, the link ink, the find fills and the selection blend over it.
    const GROUND: [u8; 4] = [23, 23, 23, 255];
    const LINK: [u8; 4] = [0x79, 0xa7, 0xd8, 255];
    const FIND_FILL: [u8; 4] = [0x4a, 0x51, 0x60, 255];
    const ACTIVE_FILL: [u8; 4] = [0xf6, 0xa2, 0x5b, 255];
    const SELECTION: [u8; 4] = [78, 78, 78, 255];

    /// Where the sidebar's New tab arrow opens the folder menu in a 1000 x 640 window: the button's right edge, its
    /// top (42 px above the window's foot) and its foot.
    const FOLDER_MENU: (f32, f32, f32) = (212.0, 598.0, 632.0);

    struct TestAgent(Cell<Option<AgentKind>>);
    impl AgentView for TestAgent {
        fn armed(&self, _tab: &str) -> Option<AgentKind> {
            self.0.get()
        }
    }

    /// A glyph source whose glyphs are solid boxes INSIDE their cell, so the fills and underlines the
    /// decoration paints around the text stay visible (`FakeGlyphs` fills the whole cell).
    struct BoxGlyphs {
        units: FontUnits,
        scale: f32,
        cache: HashMap<GlyphKey, GlyphBitmap>,
    }

    impl BoxGlyphs {
        fn new() -> Self {
            Self {
                units: FakeGlyphs::new(8, 16).font_units(),
                scale: 1.0,
                cache: HashMap::new(),
            }
        }
    }

    impl GlyphSource for BoxGlyphs {
        fn glyph(&mut self, key: &GlyphKey) -> Option<&GlyphBitmap> {
            if key.text.chars().all(|c| c == ' ') {
                return None;
            }
            if !self.cache.contains_key(key) {
                let m = cell_metrics_at(&self.units, BASE_FONT_PX, self.scale);
                let inset = (2.0 * self.scale).round().max(2.0) as u32;
                let width = m.cell_w.saturating_sub(2 * inset).max(1);
                let height = m.cell_h.saturating_sub(2 * inset).max(1);
                let bitmap = GlyphBitmap {
                    left: inset as i32,
                    top: m.baseline as i32 - inset as i32,
                    width,
                    height,
                    kind: GlyphKind::Mask,
                    data: vec![255u8; (width * height) as usize],
                };
                self.cache.insert(key.clone(), bitmap);
            }
            self.cache.get(key)
        }

        fn font_units(&self) -> FontUnits {
            self.units
        }

        fn set_scale(&mut self, scale: f32) {
            self.scale = scale;
            self.cache.clear();
        }
    }

    #[derive(Default, Clone)]
    struct Opts {
        /// The only shell the fake list offers (its id); `None`: the default PowerShell.
        shell: Option<&'static str>,
        /// Files made in the tab's folder; a trailing `/` makes a folder.
        files: Vec<&'static str>,
    }

    struct Wx {
        h: Harness<AppWindow>,
        ctl: Rc<RefCell<AppCtl>>,
        q: Queue,
        clock: Rc<Cell<u64>>,
        clip: Arc<MemoryClipboard>,
        openers: Arc<RecordingOpeners>,
        urls: Rc<RefCell<Vec<String>>>,
        agent: Rc<TestAgent>,
        host: Rc<RefCell<GridHost>>,
        handle: Arc<TermHandle>,
        fake: Arc<FakeState>,
        sp: Arc<FakeSpawner>,
        dir: tempfile::TempDir,
        prefs: PrefStore,
        scale: f32,
        /// The remote side of the spawner (remote sessions PR 3): a remote tab's link end.
        remote: Arc<flare_term::fake::FakeRemote>,
        /// The handle the grid shows now (the window's set_grid_source).
        slot: Rc<RefCell<Option<Arc<TermHandle>>>>,
        sessions: Arc<flare_term::session::SessionManager>,
    }

    fn ctrl(key: &str, code: &str) -> KeyEvent {
        KeyEvent::new(key, code).ctrl()
    }

    fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(10) {
            if cond() {
                return;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        panic!("timed out waiting for {what}");
    }

    fn drain(q: &Queue, ctl: &Rc<RefCell<AppCtl>>) {
        loop {
            let m = q.lock().unwrap().pop_front();
            let Some(m) = m else { break };
            ctl.borrow_mut().on_msg(m);
        }
    }

    impl Wx {
        fn new(scale: f32) -> Wx {
            Self::with(scale, Opts::default())
        }

        fn with(scale: f32, opts: Opts) -> Wx {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().to_string_lossy().into_owned();
            // The tab's folder is a sub folder, so its spawn is told apart from any default tab in the home folder.
            let work = dir.path().join("work");
            std::fs::create_dir_all(&work).unwrap(); // sync-ok: test code only, never the app
            let work_s = work.to_string_lossy().into_owned();
            for f in &opts.files {
                let p = work.join(f.trim_end_matches('/'));
                if f.ends_with('/') {
                    std::fs::create_dir_all(&p).unwrap(); // sync-ok: test code only, never the app
                } else {
                    std::fs::write(&p, "x").unwrap(); // sync-ok: test code only, never the app
                }
            }
            let saved = SavedTabs {
                tabs: vec![SavedTab {
                    chat: false,
                    name: None,
                    accounts: Vec::new(),
                    cwd: work_s.clone(),
                    agent: None,
                    remote: None,
                    session: None,
                }],
                active: 0,
                hidden: Vec::new(),
            };
            std::fs::write(dir.path().join("tabs.json"), tabs_json(&saved)).unwrap(); // sync-ok: test code only, never the app
            let prefs = PrefStore::memory();
            let q: Queue = Arc::default();
            let post: Post = {
                let q = q.clone();
                Arc::new(move |m| q.lock().unwrap().push_back(m))
            };
            let sp = FakeSpawner::new();
            let waker: Arc<dyn Fn() + Send + Sync> = {
                let post = post.clone();
                Arc::new(move || post(UiMsg::HostWake))
            };
            let shells = match opts.shell {
                Some(id) => FakeShells::with(vec![ShellDef {
                    id: id.to_string(),
                    name: id.to_string(),
                    exe: format!("{id}.exe"),
                    args: Vec::new(),
                }]),
                None => FakeShells::new(),
            };
            let remote = flare_term::fake::FakeRemote::new();
            let tab_host = TabHost::new(
                Arc::new(flare_term::pty::RoutingSpawner {
                    local: sp.clone(),
                    remote: remote.clone(),
                }),
                shells,
                prefs.clone(),
                waker,
                None,
            );
            let sessions = tab_host.manager();
            let clip = Arc::new(MemoryClipboard::new());
            let openers = Arc::new(RecordingOpeners::new());
            let agent = Rc::new(TestAgent(Cell::new(None)));
            let clock = Rc::new(Cell::new(0u64));
            let urls: Rc<RefCell<Vec<String>>> = Rc::default();
            let host = Rc::new(RefCell::new(GridHost::new(
                Box::new(BoxGlyphs::new()),
                GridPainter::Cpu,
            )));
            let slot: Rc<RefCell<Option<Arc<TermHandle>>>> = Rc::default();
            let inputs_cell: Rc<RefCell<Option<Rc<RefCell<crate::term_ui::DecorInputs>>>>> =
                Rc::default();
            let deps = Deps {
                prefs: prefs.clone(),
                tabs_store: Arc::new(TabsStore::new(
                    dir.path().join("tabs.json"),
                    Duration::from_millis(30),
                )),
                window_store: Arc::new(WindowStateStore::new(
                    dir.path().join("window.json"),
                    Duration::from_millis(30),
                )),
                host: tab_host,
                lookup: Arc::new(NoSessions),
                is_dir: Arc::new(|p| std::path::Path::new(p).is_dir()),
                home: home.clone(),
                clock: {
                    let c = clock.clone();
                    Rc::new(move || c.get())
                },
                post,
                clipboard: {
                    let c = clip.clone();
                    Rc::new(move |s| {
                        let _ = c.write_text(s, 4000);
                    })
                },
                open_url: {
                    let u = urls.clone();
                    Rc::new(move |s| u.borrow_mut().push(s.to_string()))
                },
                set_grid_source: {
                    let host = host.clone();
                    let slot = slot.clone();
                    let inputs_cell = inputs_cell.clone();
                    Rc::new(move |handle: Option<Arc<TermHandle>>| {
                        *slot.borrow_mut() = handle.clone();
                        match handle {
                            Some(h) => {
                                let source = match inputs_cell.borrow().clone() {
                                    Some(i) => LiveSource::with_inputs(h, i),
                                    None => LiveSource::new(h),
                                };
                                host.borrow_mut().set_source(Box::new(source));
                            }
                            None => host
                                .borrow_mut()
                                .set_source(Box::new(crate::host::SampleSource::new())),
                        }
                    })
                },
                raise: Rc::new(|| {}),
                quit: Rc::new(|| {}),
                hide: Rc::new(|| {}),
                starter_folders: Rc::new(|_| {}),
                launch_folders: Vec::new(),
                e2e: true,
                term: TermPorts {
                    clip_port: clip.clone(),
                    openers: openers.clone(),
                    agent: Some(agent.clone()),
                    dbl: flare_win::dblclick::FALLBACK,
                    metrics: {
                        let host = host.clone();
                        Rc::new(move || host.borrow().metrics())
                    },
                    mark_grid_dirty: {
                        let host = host.clone();
                        Rc::new(move || {
                            if let Ok(mut h) = host.try_borrow_mut() {
                                h.mark_dirty();
                            }
                        })
                    },
                },
            };
            let h = Harness::new(scale, 1000, 640, || AppWindow::new().unwrap());
            let ctl = AppCtl::new(&h.comp, deps);
            // Pinned: the runner's Windows "show animations" switch must not decide the clock or the marks (the help panel and chrome motion still read the OS).
            ctl.borrow_mut().set_animations_source(Rc::new(|| true));
            *inputs_cell.borrow_mut() = Some(ctl.borrow().decor_inputs());
            // The window glue in miniature: the grid host sizes itself, paints, and tells the controller.
            {
                let host = host.clone();
                let weak = Rc::downgrade(&ctl);
                let app = h.comp.as_weak();
                h.comp.on_grid_resized(move |w, hgt, scale| {
                    host.borrow_mut()
                        .resize(w.max(0) as u32, hgt.max(0) as u32, scale);
                    let image = host.borrow_mut().render();
                    if let (Some(app), Some(img)) = (app.upgrade(), image) {
                        app.set_grid_image(img);
                    }
                    let (cols, rows) = host.borrow().dims();
                    if cols == 0 || rows == 0 {
                        return;
                    }
                    if let Some(rc) = weak.upgrade()
                        && let Ok(mut c) = rc.try_borrow_mut()
                    {
                        c.on_grid_dims(cols, rows);
                    }
                });
            }
            h.advance(0);
            // A change handler fires on a CHANGE after the first evaluation, so the first size is told by hand.
            h.comp.invoke_grid_resized(
                h.comp.get_grid_phys_width(),
                h.comp.get_grid_phys_height(),
                h.comp.get_scale(),
            );
            AppCtl::start_restore(&ctl);
            wait_for("the restore", || {
                drain(&q, &ctl);
                ctl.borrow().model().restore_done()
            });
            wait_for("the spawn", || {
                drain(&q, &ctl);
                sp.made().iter().any(|m| m.spec().cwd == work_s)
            });
            let handle = slot.borrow().clone().expect("a live tab in front");
            wait_for("the shell", || {
                drain(&q, &ctl);
                handle.shell_id().is_some()
            });
            let fake = sp
                .made()
                .into_iter()
                .find(|m| m.spec().cwd == work_s)
                .expect("the tab's pty");
            h.advance(0);
            let wx = Wx {
                h,
                ctl,
                q,
                clock,
                clip,
                openers,
                urls,
                agent,
                host,
                handle,
                fake,
                sp,
                dir,
                prefs: prefs.clone(),
                scale,
                remote,
                slot,
                sessions,
            };
            // The first render lays the window out, which tells the grid its size.
            let _ = wx.h.render();
            wx.pump();
            let _ = wx.frame();
            wx
        }

        // ---- plumbing -------------------------------------------------------------------------

        fn pump(&self) {
            drain(&self.q, &self.ctl);
            self.h.advance(0);
        }

        fn pump_until(&self, what: &str, mut cond: impl FnMut(&Wx) -> bool) {
            wait_for(what, || {
                self.pump();
                cond(self)
            });
        }

        /// The window clock and the Slint animation clock move together; the controller ticks.
        fn step(&self, ms: u64) {
            self.clock.set(self.clock.get() + ms);
            self.h.advance(ms);
            self.ctl.borrow_mut().tick();
            self.pump();
        }

        /// Ticks in 50 ms steps for `ms` (the timer's period).
        fn run(&self, ms: u64) {
            let mut left = ms;
            while left > 0 {
                let d = left.min(50);
                self.step(d);
                left -= d;
            }
        }

        /// The program prints (synchronously, no events).
        fn feed(&self, s: &str) {
            self.handle.with_emu(|e| {
                e.feed(s.as_bytes());
            });
            self.pump();
        }

        /// The program prints through the pty reader, so its events (OSC 52, cwd reports) arrive too;
        /// returns once `cond` holds.
        fn print(&self, s: &str, mut cond: impl FnMut(&Wx) -> bool) {
            self.fake.feed(s.as_bytes());
            self.pump_until("the output", |w| cond(w));
        }

        fn written(&self) -> Vec<u8> {
            self.fake.written()
        }

        fn wait_written(&self, want: &[u8]) {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(5) && self.fake.written().len() < want.len() {
                self.pump();
                std::thread::sleep(Duration::from_millis(3));
            }
            let all: Vec<_> = self.sp.made().iter().map(|m| m.written()).collect();
            assert_eq!(self.fake.written(), want, "all ptys: {all:?}");
        }

        /// Nothing more reaches the pty in the next 80 ms.
        fn quiet(&self) -> Vec<u8> {
            std::thread::sleep(Duration::from_millis(80));
            self.pump();
            self.fake.written()
        }

        fn text(&self) -> String {
            self.handle.with_emu_quiet(|e| e.sel_text())
        }

        fn has_sel(&self) -> bool {
            self.handle.with_emu_quiet(|e| e.has_selection())
        }

        // ---- geometry, from the live layout -----------------------------------------------------

        fn metrics(&self) -> CellMetrics {
            self.host.borrow().metrics()
        }

        fn grid_origin_css(&self) -> (f32, f32) {
            (self.h.comp.get_grid_left(), self.h.comp.get_grid_top())
        }

        /// The window css position `frac` (0..1) across cell (`col`, `row`), half way down it.
        fn cell_at(&self, col: usize, row: usize, frac: f32) -> (f32, f32) {
            let m = self.metrics();
            let (gl, gt) = self.grid_origin_css();
            let s = self.scale;
            let x = gl + (m.padding as f32 + (col as f32 + frac) * m.cell_w as f32) / s;
            let y =
                gt + (m.padding as f32 + row as f32 * m.cell_h as f32 + m.cell_h as f32 / 2.0) / s;
            (x, y)
        }

        /// The css centre of a cell: `grid_left + (pad + col * cell_w + cell_w / 2) / scale`.
        fn cell_center_css(&self, col: usize, row: usize) -> (f32, f32) {
            self.cell_at(col, row, 0.5)
        }

        /// The cell's rectangle in the rendered frame (device px): x, y, w, h.
        fn cell_rect(&self, col: usize, row: usize) -> (u32, u32, u32, u32) {
            let m = self.metrics();
            let (gl, gt) = self.grid_origin_css();
            let x = self.h.phys(gl) + m.padding + col as u32 * m.cell_w;
            let y = self.h.phys(gt) + m.padding + row as u32 * m.cell_h;
            (x, y, m.cell_w, m.cell_h)
        }

        /// Cell (`col`, `row`)'s pixel at an offset inside it.
        fn cell_px(&self, f: &Frame, col: usize, row: usize, dx: u32, dy: u32) -> [u8; 4] {
            let (x, y, _, _) = self.cell_rect(col, row);
            f.px(x + dx, y + dy)
        }

        /// Pixels of exactly `want` inside the cells `cols` of `row`.
        fn count_in(
            &self,
            f: &Frame,
            row: usize,
            cols: std::ops::Range<usize>,
            want: [u8; 4],
        ) -> usize {
            let mut n = 0;
            for c in cols {
                let (x, y, w, h) = self.cell_rect(c, row);
                n += f.count_where(x, y, x + w, y + h, |p| p == want);
            }
            n
        }

        /// Paints the grid when it changed, then the window.
        fn frame(&self) -> Frame {
            self.pump();
            self.paint_grid();
            self.h.advance(0);
            self.h.render()
        }

        /// The grid host's own paint (layout, link scan, decoration, cells) when it changed: how long it took.
        fn paint_grid(&self) -> Duration {
            let t = Instant::now();
            if self.host.borrow().is_dirty() {
                let image = self.host.borrow_mut().render();
                if let Some(img) = image {
                    self.h.comp.set_grid_image(img);
                }
            }
            t.elapsed()
        }

        // ---- the pointer ----------------------------------------------------------------------

        fn to(&self, at: (f32, f32)) {
            self.h.move_to(at.0, at.1);
        }

        fn down(&self, at: (f32, f32), b: PointerEventButton) {
            self.h.move_to(at.0, at.1);
            self.h.press(at.0, at.1, b);
        }

        fn up(&self, at: (f32, f32), b: PointerEventButton) {
            self.h.release(at.0, at.1, b);
            self.pump();
        }

        /// A press and release of the left button inside the cell's left half (a click on the exact middle is
        /// on the boundary the caret rule rounds).
        fn click(&self, col: usize, row: usize) {
            let p = self.cell_at(col, row, 0.25);
            self.down(p, PointerEventButton::Left);
            self.up(p, PointerEventButton::Left);
        }

        fn right_click(&self, col: usize, row: usize) {
            let p = self.cell_at(col, row, 0.25);
            self.down(p, PointerEventButton::Right);
            self.up(p, PointerEventButton::Right);
        }

        /// A drag over the boundaries `a..b` of `row` (the left quarter of each cell).
        fn drag(&self, row: usize, a: usize, b: usize) {
            let from = self.cell_at(a, row, 0.25);
            let to = self.cell_at(b, row, 0.25);
            self.down(from, PointerEventButton::Left);
            self.to(to);
            self.up(to, PointerEventButton::Left);
        }

        /// A raw grid-pointer event (kind 0 down, 1 up, 2 move) with modifiers: the harness has none.
        fn raw(&self, kind: i32, button: i32, at: (f32, f32), ctrl: bool, shift: bool, alt: bool) {
            let (gl, gt) = self.grid_origin_css();
            self.h
                .comp
                .invoke_grid_pointer(kind, button, at.0 - gl, at.1 - gt, ctrl, shift, alt);
            self.pump();
        }

        fn raw_drag(&self, row: usize, a: usize, b: usize, shift: bool, alt: bool) {
            let from = self.cell_at(a, row, 0.25);
            let to = self.cell_at(b, row, 0.25);
            self.raw(0, 0, from, false, shift, alt);
            self.raw(2, 0, to, false, shift, alt);
            self.raw(1, 0, to, false, shift, alt);
        }

        // ---- keys -----------------------------------------------------------------------------

        /// A key the way the window filter treats it: the controller first; what it leaves for the
        /// shell is typed, what it leaves for a Slint control is dispatched to the window.
        fn key(&self, ev: KeyEvent) -> KeyOutcome {
            let out = self.ctl.borrow_mut().on_key(&ev);
            match out {
                KeyOutcome::Pty => {
                    self.handle.send_key(&ev);
                }
                KeyOutcome::Slint => {
                    if let Some(t) = &ev.text {
                        if ev.shift || ev.ctrl {
                            self.h.key_with(ev.shift, ev.ctrl, t);
                        } else {
                            self.h.key_text(t);
                        }
                    }
                }
                KeyOutcome::Consumed => {}
            }
            self.pump();
            out
        }

        /// Types plain text one character at a time through the controller.
        fn type_text(&self, text: &str) {
            for ch in text.chars() {
                let s = ch.to_string();
                self.key(KeyEvent::new(&s, "").text(&s));
            }
        }

        fn ctrl_c(&self) -> KeyOutcome {
            self.key(ctrl("c", "KeyC"))
        }

        /// A key typed into the tab the grid shows now (the window glue's way), not the first tab's.
        /// A key for the tab in front, typed as the window types it (`AppCtl::front_pty_key`, rule 1391).
        fn key_front(&self, ev: KeyEvent) {
            if self.ctl.borrow_mut().on_key(&ev) == KeyOutcome::Pty {
                let front = self.slot.borrow().clone().expect("a tab in front");
                let key = self.ctl.borrow().front_pty_key(&ev, &front);
                match key {
                    flare_term::mac_keys::PtyKey::Event(e) => {
                        front.send_key(&e);
                    }
                    flare_term::mac_keys::PtyKey::Text(t) => front.send_text(&t),
                    flare_term::mac_keys::PtyKey::Nothing => {}
                }
            }
            self.pump();
        }

        // ---- reads ----------------------------------------------------------------------------

        fn records(&self) -> Vec<OpenedRecord> {
            self.openers.records()
        }

        fn clip_text(&self) -> Option<String> {
            self.clip.read_text()
        }

        /// The rows of the terminal menu except the last, Command help (M7 Task 43): that row is
        /// pinned by the help tests (`help_ctl`, `appctl`), these assert the M5 rows around it.
        fn menu_labels(&self) -> Vec<String> {
            self.h
                .comp
                .get_menu_rows()
                .iter()
                .map(|r| r.label.to_string())
                .filter(|l| l != "Command help")
                .collect()
        }
    }

    // ---- selection ----------------------------------------------------------------------------

    /// Rule 1806: the painted selection is the look's: Flare's grey unpicked, the picked Cursor's colour after a pick,
    /// at once on a selection that is already there.
    #[test]
    fn the_painted_selection_follows_a_picked_cursor() {
        use flare_theme::look::{LookInput, apply_look};
        let w = Wx::new(1.0);
        let wear = |cursor: Option<&str>| {
            let mut i = LookInput::default();
            i.overrides.cursor = cursor.map(str::to_string);
            let look = apply_look(&i);
            crate::chrome_apply::apply_to_host(&mut w.host.borrow_mut(), &look);
        };
        wear(None);
        w.feed("hello world");
        w.drag(0, 0, 5);
        assert!(w.count_in(&w.frame(), 0, 0..5, SELECTION) > 100);
        // The terminal's own blue: it shows on the ground, so the selection is that colour at 0x55.
        let pal = flare_render::color::Palette::pt_default();
        let (bg, pick) = (pal.bg, pal.ansi[4]);
        wear(Some(&format!(
            "#{:02x}{:02x}{:02x}",
            pick.r, pick.g, pick.b
        )));
        let blue = flare_render::blend::blend_mask([bg.r, bg.g, bg.b, 255], pick, 0x55);
        let f = w.frame();
        assert!(w.count_in(&f, 0, 0..5, [blue[0], blue[1], blue[2], 255]) > 100);
        assert_eq!(w.count_in(&f, 0, 0..5, SELECTION), 0);
    }

    /// PT selectionEdit: a drag selects, Ctrl+C copies and the pill says Copied, then fades.
    #[test]
    fn a_drag_then_ctrl_c_copies_and_says_copied() {
        let w = Wx::new(1.0);
        w.feed("hello world");
        let before = w.frame();
        w.drag(0, 0, 5);
        assert_eq!(w.text(), "hello");
        let f = w.frame();
        // The selection blend shows around the glyph boxes of the five cells.
        assert!(w.count_in(&f, 0, 0..5, SELECTION) > 100);
        assert_eq!(w.count_in(&f, 0, 5..11, SELECTION), 0);
        assert_eq!(w.ctrl_c(), KeyOutcome::Consumed);
        w.pump_until("the copy", |w| w.clip_text().as_deref() == Some("hello"));
        assert!(!w.has_sel());
        w.pump_until("the badge", |w| w.h.comp.get_copied_phase() == 1);
        w.step(50);
        let pill = w.frame();
        let diff = |a: &Frame, b: &Frame| {
            let (x0, x1) = (a.w / 2 - 100, a.w / 2 + 100);
            let mut n = 0;
            for y in a.h - 80..a.h {
                for x in x0..x1 {
                    if a.px(x, y) != b.px(x, y) {
                        n += 1;
                    }
                }
            }
            n
        };
        assert!(
            diff(&before, &pill) > 50,
            "the pill is drawn at the bottom centre"
        );
        w.run(1200);
        assert_eq!(w.h.comp.get_copied_phase(), 2);
        w.run(200);
        w.step(50);
        assert_eq!(w.h.comp.get_copied_phase(), 0);
        let gone = w.frame();
        assert_eq!(diff(&before, &gone), 0, "no pill pixels remain");
    }

    impl Wx {
        fn hair_phys(&self) -> u32 {
            self.scale.floor().max(1.0) as u32
        }

        /// The hairline in css px, as `Px.hair()` yields it.
        fn hair_css(&self) -> f32 {
            self.hair_phys() as f32 / self.scale
        }

        /// Clicks the open menu's row with this label, the way a person does.
        fn pick(&self, label: &str) {
            let labels = self.menu_labels();
            let i = labels
                .iter()
                .position(|l| l == label)
                .unwrap_or_else(|| panic!("no menu row {label:?} in {labels:?}"));
            let hair = self.hair_css();
            let x = self.h.comp.get_menu_x() + 40.0;
            let y = self.h.comp.get_menu_y() + hair + i as f32 * (28.0 + hair) + 14.0;
            self.h.click(x, y);
            self.pump();
        }

        fn escape(&self) -> KeyOutcome {
            self.key(KeyEvent::new("Escape", "Escape").text("\u{1b}"))
        }

        fn backspace(&self) -> KeyOutcome {
            self.key(KeyEvent::new("Backspace", "Backspace"))
        }

        /// Frames and ticks until the link marks of the viewport have settled.
        fn settle(&self) -> Frame {
            let mut f = self.frame();
            for _ in 0..4 {
                self.step(50);
                f = self.frame();
            }
            f
        }
    }

    /// The terminal menu's rows over plain text (Command help left out, as `menu_labels` does).
    const PLAIN_ROWS: [&str; 5] = [
        "Paste",
        ATTACH_FILES,
        ATTACH_FOLDER,
        "Find in scrollback",
        "Show changes in this folder",
    ];

    const MOUSE_ON: &str = "\x1b[?1002h\x1b[?1006h";

    /// PT scenario selectionEdit.
    #[test]
    fn double_and_triple_click_select_word_and_line() {
        let w = Wx::new(1.0);
        w.feed("hello world foo");
        w.click(2, 0);
        w.step(100);
        w.click(2, 0);
        assert_eq!(w.text(), "hello");
        assert_eq!(w.ctrl_c(), KeyOutcome::Consumed);
        w.pump_until("the word", |w| w.clip_text().as_deref() == Some("hello"));
        w.step(1000);
        w.click(2, 0);
        w.step(100);
        w.click(2, 0);
        w.step(100);
        w.click(2, 0);
        assert_eq!(w.text(), "hello world foo");
        assert_eq!(w.ctrl_c(), KeyOutcome::Consumed);
        w.pump_until("the line", |w| {
            w.clip_text().as_deref() == Some("hello world foo")
        });
    }

    /// PT scenario selectionEdit.
    #[test]
    fn shift_click_extends_and_alt_drag_is_a_block() {
        let w = Wx::new(1.0);
        w.feed("abcdefghij\r\nklmnopqrst\r\nuvwxyz");
        w.drag(0, 2, 4);
        assert_eq!(w.text(), "cd");
        let at = w.cell_at(7, 0, 0.25);
        w.raw(0, 0, at, false, true, false);
        w.raw(1, 0, at, false, true, false);
        assert_eq!(w.text(), "cdefg", "shift extends the end");
        // A fresh block with Alt: the same columns of three rows.
        w.click(15, 8);
        assert!(!w.has_sel());
        let from = w.cell_at(1, 0, 0.25);
        let to = w.cell_at(4, 2, 0.25);
        w.raw(0, 0, from, false, false, true);
        w.raw(2, 0, to, false, false, true);
        w.raw(1, 0, to, false, false, true);
        assert_eq!(w.text().replace("\r\n", "\n"), "bcd\nlmn\nvwx");
        let f = w.frame();
        assert!(
            w.count_in(&f, 1, 1..4, SELECTION) > 50,
            "the block covers the middle row"
        );
        assert_eq!(
            w.count_in(&f, 1, 4..8, SELECTION),
            0,
            "and stops at its right edge"
        );
    }

    /// PT scenario selectionEdit.
    #[test]
    fn backspace_deletes_the_selection_on_the_edited_line() {
        let w = Wx::new(1.0);
        w.feed("echo hello");
        w.drag(0, 7, 10);
        assert_eq!(w.text(), "llo");
        assert_eq!(w.backspace(), KeyOutcome::Consumed);
        w.wait_written(b"\x7f\x7f\x7f");
        assert!(!w.has_sel());
        assert!(w.handle.last_typed().is_some());
        // A selection on older output is not the edited line: Backspace is one plain key.
        let w = Wx::new(1.0);
        w.feed("older line\r\nPS> abc");
        w.drag(0, 0, 5);
        assert_eq!(w.backspace(), KeyOutcome::Pty);
        w.wait_written(b"\x7f");
        assert_eq!(w.quiet(), b"\x7f", "once");
        assert!(w.has_sel());
    }

    /// PT scenario selectionEdit.
    #[test]
    fn the_menu_fits_what_was_clicked_and_copies_exactly() {
        let w = Wx::new(1.0);
        let url = format!("https://example.com/{}", "a".repeat(150));
        w.feed(&format!("plain text here\r\nsee marked words\r\n{url} end"));
        w.settle();
        // Plain text: Paste, the two Attach rows and Find, no Close tab.
        w.right_click(3, 0);
        assert!(w.h.comp.get_menu_open());
        assert_eq!(w.menu_labels(), PLAIN_ROWS);
        // Every row wears a glyph: ink inside the 13 px icon box left of the label.
        let f = w.frame();
        let hair = w.hair_phys();
        let (mx, my) = (
            w.h.phys(w.h.comp.get_menu_x()),
            w.h.phys(w.h.comp.get_menu_y()),
        );
        for i in 0..PLAIN_ROWS.len() as u32 {
            let x0 = mx + hair + w.h.phys(11.0);
            let y0 = my + hair + i * (w.h.phys(28.0) + hair) + w.h.phys(7.0);
            let side_flat = [31, 31, 30, 255];
            let ink = f.count_where(x0, y0, x0 + w.h.phys(13.0), y0 + w.h.phys(14.0), |p| {
                !Frame::near(p, side_flat, 6)
            });
            assert!(ink > 5, "row {i} shows no glyph");
        }
        w.escape();
        assert!(!w.h.comp.get_menu_open());
        // Marked text: Copy comes first.
        w.drag(1, 4, 10);
        assert_eq!(w.text(), "marked");
        w.right_click(6, 1);
        assert_eq!(w.menu_labels()[0], "Copy");
        assert_eq!(w.menu_labels()[1..], PLAIN_ROWS);
        w.escape();
        w.click(15, 10);
        assert!(!w.has_sel());
        // A url that wrapped over two rows: the whole of it is copied, from either row.
        w.right_click(5, 2);
        assert_eq!(w.menu_labels()[..2], ["Copy link", "Open link"]);
        assert_eq!(w.menu_labels()[2..], PLAIN_ROWS);
        w.pick("Copy link");
        w.pump_until("the link copy", |w| {
            w.clip_text().as_deref() == Some(url.as_str())
        });
        w.right_click(5, 3);
        assert_eq!(w.menu_labels()[0], "Copy link");
        w.pick("Open link");
        assert_eq!(*w.urls.borrow(), vec![url.clone()], "opened once");
        assert!(!w.h.comp.get_menu_open());
    }

    /// Owner, 2026-10-23: "right click should open the right click menu each time, now it alternates
    /// one click opens it the next closes it". With a menu open, a right click outside it closes it
    /// AND opens the menu of whatever is under the pointer, in one click; a left press only closes.
    #[test]
    fn a_right_click_outside_an_open_menu_reopens_it_for_what_is_under_the_pointer() {
        for scale in [1.0_f32, 2.25] {
            let w = Wx::new(scale);
            // The link is on row 12, below the plain menu's foot.
            w.feed(&format!(
                "plain text here{}see https://example.com/x end",
                "\r\n".repeat(12)
            ));
            w.settle();
            w.right_click(3, 0);
            assert_eq!(w.menu_labels(), PLAIN_ROWS, "scale {scale}");
            // Right click on the link: the same click closes the plain menu and opens the link's.
            let link = w.cell_at(8, 12, 0.25);
            w.h.right_click(link.0, link.1);
            w.pump();
            assert!(w.h.comp.get_menu_open(), "scale {scale}");
            assert_eq!(
                w.menu_labels()[0],
                "Copy link",
                "scale {scale}: the link's rows"
            );
            assert!(
                (w.h.comp.get_menu_x() - link.0).abs() < 1.0
                    && (w.h.comp.get_menu_y() - link.1).abs() < 1.0,
                "scale {scale}: hung at the new point"
            );
            // And back on plain text: the plain rows again (each click opens, none toggles shut).
            let plain = w.cell_at(14, 0, 0.25);
            w.h.right_click(plain.0, plain.1);
            w.pump();
            assert!(w.h.comp.get_menu_open(), "scale {scale}");
            assert_eq!(w.menu_labels(), PLAIN_ROWS, "scale {scale}");
            // A left press outside only closes: nothing opens, nothing is picked.
            let away = w.cell_at(20, 14, 0.25);
            w.h.click(away.0, away.1);
            w.pump();
            assert!(
                !w.h.comp.get_menu_open(),
                "scale {scale}: a left press only closes"
            );
            // Right clicks keep working one after the other with no menu in between.
            for _ in 0..3 {
                w.h.right_click(plain.0, plain.1);
                w.pump();
                assert!(w.h.comp.get_menu_open(), "scale {scale}");
            }
        }
    }

    /// The same right click at the same place reopens the menu every time: in the open, where the panel
    /// hangs from the spot, and at the bottom edge, where the panel is pushed up over the spot.
    /// A link written under the spot while the menu stands proves it is rebuilt, not left as it was.
    #[test]
    fn a_right_click_on_the_same_spot_reopens_it_every_time() {
        for scale in [1.0_f32, 2.25] {
            let w = Wx::new(scale);
            w.feed("plain text here");
            w.settle();
            for (col, row, put) in [
                (3, 0, "\x1b[1;1Hhttps://example.com/x"),
                (3, 36, "\x1b[37;1Hhttps://example.com/x"),
            ] {
                let spot = w.cell_at(col, row, 0.25);
                w.h.right_click(spot.0, spot.1);
                w.pump();
                assert!(w.h.comp.get_menu_open(), "scale {scale}");
                assert_eq!(w.menu_labels()[0], "Paste", "scale {scale}: plain first");
                let first = (w.h.comp.get_menu_x(), w.h.comp.get_menu_y());
                w.feed(put);
                w.settle();
                w.h.right_click(spot.0, spot.1);
                w.pump();
                assert!(
                    w.h.comp.get_menu_open(),
                    "scale {scale}: never toggled shut"
                );
                assert_eq!(
                    w.menu_labels()[0],
                    "Copy link",
                    "scale {scale} col {col}: rebuilt for what is under the spot now"
                );
                assert_eq!(first, (w.h.comp.get_menu_x(), w.h.comp.get_menu_y()));
                w.escape();
            }
        }
    }

    /// A right click inside the open menu keeps its old meaning (nothing happens, the menu stays). An outside
    /// right click over a program that owns the mouse moves the menu to the new point and sends nothing.
    #[test]
    fn an_outside_right_click_goes_where_a_normal_one_would() {
        let w = Wx::new(1.0);
        w.feed("hello world");
        w.settle();
        w.right_click(2, 0);
        assert!(w.h.comp.get_menu_open());
        let inside = (w.h.comp.get_menu_x() + 40.0, w.h.comp.get_menu_y() + 14.0);
        w.h.right_click(inside.0, inside.1);
        w.pump();
        assert!(w.h.comp.get_menu_open(), "inside the menu: unchanged");
        // The program turns the mouse on; an outside right click closes the old menu and opens a new one.
        w.feed(MOUSE_ON);
        let at = w.cell_center_css(10, 12);
        w.h.right_click(at.0, at.1);
        w.pump();
        assert!(w.h.comp.get_menu_open(), "the new menu");
        assert!(
            (w.h.comp.get_menu_x() - at.0).abs() < 1.0,
            "hung at the new point"
        );
        assert_eq!(w.quiet(), b"", "a right click never reaches the program");
    }

    /// The "Send right clicks to programs" switch is gone (2026-12-13). A stored
    /// `flare.window.rightClickReports = 1` from an older build is ignored: a right-click over a program that
    /// reads the mouse still opens Flare's menu and sends the program nothing.
    #[test]
    fn a_right_click_over_a_mouse_program_opens_the_menu_even_with_the_old_pref_on() {
        let w = Wx::new(1.0);
        w.prefs.set("flare.window.rightClickReports", "1");
        w.feed("hello world");
        w.feed(MOUSE_ON);
        w.settle();
        let at = w.cell_center_css(3, 1);
        w.h.right_click(at.0, at.1);
        w.pump();
        assert!(w.h.comp.get_menu_open(), "Flare's menu opens");
        assert_eq!(w.quiet(), b"", "no press or release reaches the program");
        // A left click still reaches it, so the program really reads the mouse.
        w.escape();
        w.down(at, PointerEventButton::Left);
        w.up(at, PointerEventButton::Left);
        w.wait_written(b"\x1b[<0;4;2M\x1b[<0;4;2m");
    }

    /// PT scenario selectionEdit.
    #[test]
    fn ctrl_c_over_a_selection_is_not_the_interrupt_and_without_one_it_is() {
        let w = Wx::new(1.0);
        w.feed("hello world");
        w.drag(0, 0, 5);
        assert_eq!(w.ctrl_c(), KeyOutcome::Consumed);
        w.pump_until("the copy", |w| w.clip_text().as_deref() == Some("hello"));
        assert_eq!(w.quiet(), b"", "a copy sends nothing to the shell");
        assert_eq!(w.ctrl_c(), KeyOutcome::Pty);
        w.wait_written(b"\x03");
    }

    /// PT reviewKeys: the Russian layout types another letter, the physical key is still C.
    #[test]
    fn ctrl_c_by_physical_key_copies() {
        let w = Wx::new(1.0);
        w.feed("hello world");
        w.drag(0, 6, 11);
        assert_eq!(w.key(ctrl("\u{441}", "KeyC")), KeyOutcome::Consumed);
        w.pump_until("the copy", |w| w.clip_text().as_deref() == Some("world"));
        assert_eq!(w.quiet(), b"");
    }

    /// PT scenario clickCaret.
    #[test]
    fn a_click_on_the_typed_line_moves_the_caret() {
        let w = Wx::new(1.0);
        w.feed("old output\r\nPS> echo abc");
        // Older output: a click does nothing.
        w.click(3, 0);
        assert_eq!(w.quiet(), b"");
        // The line being typed: two cells left of the end is two arrows.
        w.click(10, 1);
        w.wait_written(b"\x1b[D\x1b[D");
        assert!(w.handle.last_typed().is_some());
    }

    /// xterm `altClickMovesCursor`, left on by Prism Terminal (owner question 5, answered "include").
    #[test]
    fn an_alt_click_moves_the_cursor_with_arrows_and_selects_nothing() {
        let w = Wx::new(1.0);
        w.feed("old output\r\nPS> echo abc");
        // The cursor is at column 12 of row 1; an Alt+click on column 3 is nine lefts.
        let at = w.cell_at(3, 1, 0.25);
        w.raw(0, 0, at, false, false, true);
        w.raw(1, 0, at, false, false, true);
        w.wait_written(&b"\x1b[D".repeat(9));
        assert!(!w.has_sel());
        assert!(
            w.handle.last_typed().is_some(),
            "an Alt+click is the user's act"
        );
    }

    /// PT scenario mouseReport.
    #[test]
    fn a_mouse_program_gets_reports_and_shift_selects() {
        let w = Wx::new(1.0);
        w.feed("hello world");
        w.feed(MOUSE_ON);
        let at = w.cell_center_css(3, 1);
        w.down(at, PointerEventButton::Left);
        w.up(at, PointerEventButton::Left);
        w.wait_written(b"\x1b[<0;4;2M\x1b[<0;4;2m");
        assert!(!w.has_sel());
        assert!(w.handle.last_typed().is_none(), "a report is not typing");
        // Shift gives the mouse back to the terminal: a selection and no report.
        let n = w.written().len();
        w.raw_drag(0, 0, 5, true, false);
        assert_eq!(w.text(), "hello");
        assert_eq!(w.quiet().len(), n);
        assert!(w.handle.last_typed().is_none());
    }

    impl Wx {
        fn work(&self) -> std::path::PathBuf {
            self.dir.path().join("work")
        }

        fn cols(&self) -> usize {
            self.handle.with_emu_quiet(|e| e.cols())
        }

        /// Steps and paints until `cond` holds on the frame (a link scan or a stat worker answered).
        fn frame_until(&self, what: &str, mut cond: impl FnMut(&Wx, &Frame) -> bool) -> Frame {
            let t = Instant::now();
            loop {
                self.step(50);
                let f = self.frame();
                if cond(self, &f) {
                    return f;
                }
                assert!(
                    t.elapsed() < Duration::from_secs(10),
                    "timed out waiting for {what}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// Like `count_in`, inside each cell's one pixel margin: the outline a match draws OUTSIDE its
        /// box is left out.
        fn fill_in(
            &self,
            f: &Frame,
            row: usize,
            cols: std::ops::Range<usize>,
            want: [u8; 4],
        ) -> usize {
            let mut n = 0;
            for c in cols {
                let (x, y, w, h) = self.cell_rect(c, row);
                n += f.count_where(x + 1, y + 1, x + w - 1, y + h - 1, |p| p == want);
            }
            n
        }

        /// Every pixel of the cells `cols` of `row` that is exactly the link ink.
        fn inked(&self, f: &Frame, row: usize, cols: std::ops::Range<usize>) -> usize {
            self.count_in(f, row, cols, LINK)
        }
    }

    /// The top-right strip of the grid, where the find bar sits (device px: x0, y0, x1, y1).
    fn bar_region(w: &Wx, f: &Frame) -> (u32, u32, u32, u32) {
        let top = w.h.phys(w.h.comp.get_grid_top());
        (f.w - w.h.phys(360.0), top, f.w, top + w.h.phys(60.0))
    }

    /// The box of the pixels that differ between two frames inside `region`.
    fn diff_box(
        a: &Frame,
        b: &Frame,
        region: (u32, u32, u32, u32),
    ) -> Option<(u32, u32, u32, u32)> {
        let mut out: Option<(u32, u32, u32, u32)> = None;
        for y in region.1..region.3.min(a.h) {
            for x in region.0..region.2.min(a.w) {
                if a.px(x, y) != b.px(x, y) {
                    out = Some(match out {
                        None => (x, y, x, y),
                        Some((p, q, r, s)) => (p.min(x), q.min(y), r.max(x), s.max(y)),
                    });
                }
            }
        }
        out
    }

    // ---- links --------------------------------------------------------------------------------

    /// PT links: the url is inked and underlined, its trailing full stop is not, and a url that wrapped
    /// over two rows is inked on both.
    #[test]
    fn a_printed_link_wears_the_link_ink_and_its_full_stop_does_not() {
        let w = Wx::new(1.0);
        w.feed("see https://example.com/page. done");
        let f = w.settle();
        for col in 4..28 {
            assert!(w.inked(&f, 0, col..col + 1) > 0, "cell {col} is not inked");
        }
        assert_eq!(
            w.inked(&f, 0, 28..29),
            0,
            "the full stop is not part of the link"
        );
        assert_eq!(w.inked(&f, 0, 0..4), 0);
        assert_eq!(w.inked(&f, 0, 29..34), 0);
        // The underline: the cell's bottom row is the faint link ink, and absent under the full stop.
        let (_, _, _, ch) = w.cell_rect(10, 0);
        assert!(
            !Frame::near(w.cell_px(&f, 10, 0, 1, ch - 1), GROUND, 2),
            "an underline row exists"
        );
        assert!(Frame::near(w.cell_px(&f, 28, 0, 1, ch - 1), GROUND, 2));
        // A url that wraps: ink on the end of the first row and the start of the second.
        let w = Wx::new(1.0);
        let cols = w.cols();
        let url = format!("https://example.com/{}", "b".repeat(30));
        let lead = cols - 12;
        w.feed(&format!("{} {url}", "x".repeat(lead - 1)));
        let f = w.settle();
        assert!(w.inked(&f, 0, lead..cols) > 100, "the first row is inked");
        let rest = url.len() - (cols - lead);
        assert!(w.inked(&f, 1, 0..rest) > 100, "the second row is inked");
        assert_eq!(w.inked(&f, 1, rest..rest + 4), 0);
    }

    /// PT scenario links.
    #[test]
    fn an_alternate_screen_link_is_inked() {
        let w = Wx::new(1.0);
        w.feed("\x1b[?1049hsee https://example.com/x now");
        assert!(w.handle.mode().alt_screen);
        let f = w.settle();
        for col in 4..25 {
            assert!(w.inked(&f, 0, col..col + 1) > 0, "cell {col} is not inked");
        }
        assert_eq!(w.inked(&f, 0, 25..32), 0);
    }

    /// PT scenario osc8Links.
    #[test]
    fn an_osc8_label_wears_the_ink_and_opens_once_on_a_left_click() {
        let w = Wx::new(1.0);
        w.feed(
            "\x1b]8;;https://example.com/osc\x07LABEL\x1b]8;;\x07 and \x1b]8;;file:///C:/x.txt\x07FILE\x1b]8;;\x07",
        );
        let f = w.settle();
        for col in 0..5 {
            assert!(w.inked(&f, 0, col..col + 1) > 0, "label cell {col}");
        }
        assert_eq!(w.inked(&f, 0, 10..14), 0, "a file:/// label is not a link");
        w.click(2, 0);
        assert_eq!(*w.urls.borrow(), ["https://example.com/osc"], "one open");
        w.right_click(2, 0);
        assert_eq!(w.urls.borrow().len(), 1, "a right click opens nothing");
        assert!(w.h.comp.get_menu_open(), "and offers the menu");
    }

    /// Drives the frames until `cols` of row 0 wear the link ink.
    fn light_paths(w: &Wx, cols: std::ops::Range<usize>) -> Frame {
        w.frame_until("the file links", |w, f| w.inked(f, 0, cols.clone()) > 0)
    }

    /// Spec 2026-11-11 (replaces PT scenario pathLinks): a path is a file link only between the marks a session
    /// writes, whether or not it exists, and a click opens it by the allowlist.
    #[test]
    fn a_path_is_a_link_only_between_marks_and_opens_by_the_allowlist() {
        let w = Wx::with(
            1.0,
            Opts {
                files: vec!["a.pdf", "b.bat", "missing.txt", "folder/"],
                ..Opts::default()
            },
        );
        // [a.pdf] 0..7, [b.bat] 8..15, missing.txt 16..27 (exists, but no marks), [folder/] 28..37
        w.feed("\u{27E6}a.pdf\u{27E7} \u{27E6}b.bat\u{27E7} missing.txt \u{27E6}folder/\u{27E7}");
        let f = light_paths(&w, 1..6);
        assert!(w.inked(&f, 0, 9..14) > 0, "b.bat is marked");
        assert!(w.inked(&f, 0, 29..36) > 0, "a folder is a link too");
        assert_eq!(
            w.inked(&f, 0, 16..27),
            0,
            "a path with no marks is never guessed"
        );
        let a = w.work().join("a.pdf").to_string_lossy().into_owned();
        let b = w.work().join("b.bat").to_string_lossy().into_owned();
        w.click(2, 0);
        w.pump_until("the open", |w| !w.records().is_empty());
        assert_eq!(w.records(), [OpenedRecord::Open(a.clone())]);
        // A script is never run by a click: revealed, and never opened (O22).
        w.click(10, 0);
        w.pump_until("the reveal", |w| w.records().len() == 2);
        assert_eq!(w.records()[1], OpenedRecord::Reveal(b.clone()));
        assert!(!w.records().contains(&OpenedRecord::Open(b)));
        // The menu on a file link: open, show, copy the whole absolute path.
        w.right_click(2, 0);
        assert_eq!(
            w.menu_labels(),
            [
                "Open",
                flare_win::openers::REVEAL_LABEL,
                "Copy path",
                "Paste",
                ATTACH_FILES,
                ATTACH_FOLDER,
                "Find in scrollback",
                "Show changes in this folder"
            ]
        );
        w.pick("Copy path");
        w.pump_until("the path copy", |w| {
            w.clip_text().as_deref() == Some(a.as_str())
        });
    }

    /// Spec 2026-11-11 (replaces PT scenario pathLinks): the menu on a file link goes through the allowlist.
    #[test]
    fn a_path_menu_open_and_show_go_through_the_allowlist() {
        let w = Wx::with(
            1.0,
            Opts {
                files: vec!["a.txt", "b.bat"],
                ..Opts::default()
            },
        );
        // [a.txt] 0..7, [b.bat] 8..15
        w.feed("\u{27E6}a.txt\u{27E7} \u{27E6}b.bat\u{27E7}");
        light_paths(&w, 1..6);
        let a = w.work().join("a.txt").to_string_lossy().into_owned();
        let b = w.work().join("b.bat").to_string_lossy().into_owned();
        w.right_click(10, 0);
        w.pick("Open");
        w.pump_until("the reveal", |w| !w.records().is_empty());
        assert_eq!(
            w.records(),
            [OpenedRecord::Reveal(b.clone())],
            "Open on a script only reveals"
        );
        w.right_click(2, 0);
        w.pick(flare_win::openers::REVEAL_LABEL);
        w.pump_until("the show", |w| w.records().len() == 2);
        assert_eq!(w.records()[1], OpenedRecord::Reveal(a.clone()));
        assert!(
            !w.records()
                .iter()
                .any(|r| matches!(r, OpenedRecord::Open(_)))
        );
        w.right_click(2, 0);
        w.pick("Copy path");
        w.pump_until("the path copy", |w| {
            w.clip_text().as_deref() == Some(a.as_str())
        });
    }

    /// Owner, 2026-11-11: on a table link that names nothing, Open said nothing and Copy path copied the path read
    /// across the borders. Open now says "Flare found no such file" and calls no opener; Copy path copies exactly the
    /// path in the cell, as written (rules 273 and 274).
    #[test]
    fn a_table_cell_link_that_names_nothing_opens_nothing_and_copies_exactly_its_path() {
        // The Windows paths as this platform writes them (`path_grammar::native_text`, rule 1148).
        let native = |s: &str| {
            if cfg!(windows) {
                s.to_string()
            } else {
                s.replace("C:\\", "/C/").replace('\\', "/")
            }
        };
        let w = Wx::new(1.0);
        w.feed(&native(concat!(
            "\u{2502} 4  \u{2502} \u{27E6}C:\\Users\\me\\web-application-project\\app\\   \u{2502} \u{1F504}  \u{2502}\r\n",
            "\u{2502}    \u{2502} src\\app\\favorites\\favorites.ts\u{27E7}            \u{2502} now \u{2502}",
        )));
        light_paths(&w, 8..20);
        w.right_click(12, 1);
        w.pick("Copy path");
        w.pump_until("the path copy", |w| w.clip_text().is_some());
        assert_eq!(
            w.clip_text(),
            Some(native(
                "C:\\Users\\me\\web-application-project\\app\\src\\app\\favorites\\favorites.ts"
            ))
        );
        w.right_click(12, 0);
        w.pick("Open");
        w.pump_until("the word in the panel", |w| {
            w.h.comp.get_panel_title().as_str() == "No such file"
        });
        assert!(w.records().is_empty(), "{:?}", w.records());
    }

    /// The calling thread's own clock, the one the hold tests below bound: its CPU time where the system
    /// keeps it to the microsecond (macOS, Linux), so a shared runner that takes the core away in the
    /// middle of a tick does not count as the tick's work (an 88 ms tick of 18 ms work with every core
    /// busy twice over, dev Mac 2026-11-10); the wall clock on Windows, whose thread times move in
    /// 15.6 ms steps.
    #[cfg(unix)]
    fn thread_clock() -> Duration {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is a live timespec the call fills in; the clock id is one every unix has.
        let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
        assert_eq!(rc, 0, "the thread's CPU clock");
        Duration::new(
            u64::try_from(ts.tv_sec).unwrap_or(0),
            u32::try_from(ts.tv_nsec).unwrap_or(0),
        )
    }

    #[cfg(not(unix))]
    fn thread_clock() -> Duration {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        START.get_or_init(Instant::now).elapsed()
    }

    /// How long `f` took on [`thread_clock`].
    fn thread_time(f: impl FnOnce()) -> Duration {
        let t = thread_clock();
        f();
        thread_clock().saturating_sub(t)
    }

    /// How many times slower than the reference machine this one runs a fixed unit of plain
    /// unoptimised work (best of five on [`thread_clock`], never below 1). The unit is the same in every run.
    fn machine_slowness() -> f64 {
        /// Measured on the dev PC (debug build, idle priority): 8.2 ms.
        const REFERENCE_MS: f64 = 8.0;
        let best = (0..5)
            .map(|_| {
                thread_time(|| {
                    let mut acc = 0u64;
                    for i in 0..2_000_000u64 {
                        acc = std::hint::black_box(acc.wrapping_mul(31).wrapping_add(i));
                    }
                    std::hint::black_box(acc);
                })
                .as_secs_f64()
                    * 1000.0
            })
            .fold(f64::MAX, f64::min);
        eprintln!("calibration unit took {best:.3} ms");
        (best / REFERENCE_MS).max(1.0)
    }

    /// PT linkPaintStall: nothing holds the window while a big scrollback is scanned and searched.
    ///
    /// Bounded is what the scrollback and the search add to the UI thread's work ([`thread_clock`]): each
    /// tick (the find runs its slices there) and how much longer the grid host's frame takes than a plain
    /// repaint of the same window, measured in the same run. The plain frame (laying out 1000 x 604 pixels, painting them and
    /// handing them to Slint, unoptimised) is the size of the window, not of the scrollback: 27 ms on the dev
    /// Mac, of which 16 ms is the hand-over, and 80 to 130 ms on a shared macOS CI runner, which the
    /// calibration unit does not see (2026-11-10). A real hold, the whole search on the UI thread, is a
    /// 190 ms tick on the dev Mac where a sliced one is under 20 ms.
    #[test]
    fn find_and_a_big_scrollback_never_hold_the_window() {
        let w = Wx::new(1.0);
        let mut text = String::new();
        for i in 0..10_000 {
            text.push_str(&format!(
                "line {i} https://example.com/{i} C:\\Windows\\win.ini\r\n"
            ));
        }
        w.feed(&text);
        // A tick and the grid host's own frame are what the app does on its UI thread each 33 ms; the
        // window's software render of the whole 1000 x 640 window is the toolkit's and, unoptimised, not ours.
        for _ in 0..4 {
            w.step(50);
            w.paint_grid();
        }
        // What a frame of this window costs on this machine now: the middle of five repaints of the same grid.
        let mut plain: Vec<Duration> = (0..5)
            .map(|_| {
                w.host.borrow_mut().mark_dirty();
                thread_time(|| {
                    w.paint_grid();
                })
            })
            .collect();
        plain.sort();
        let plain = plain[2];
        let mut worst_tick = Duration::ZERO;
        let mut worst_extra = Duration::ZERO;
        let mut measure = |w: &Wx, ms: u64| {
            worst_tick = worst_tick.max(thread_time(|| w.step(ms)));
            let frame = thread_time(|| {
                w.paint_grid();
            });
            worst_extra = worst_extra.max(frame.saturating_sub(plain));
        };
        assert_eq!(w.key(ctrl("f", "KeyF")), KeyOutcome::Consumed);
        w.type_text("line");
        for _ in 0..600 {
            measure(&w, 50);
            if w.h.comp.get_find_readout().contains("1000+") {
                break;
            }
        }
        assert!(
            w.h.comp.get_find_readout().contains("1000+"),
            "the count reached {:?}",
            w.h.comp.get_find_readout()
        );
        // 50 ms on the machine this was tuned on; a slower machine (a shared CI runner, a loaded
        // PC) gets the same budget scaled by how much slower it runs a fixed unit of plain work. A
        // real hold (the scan running whole on the UI thread) is far beyond any such scaling.
        let factor = machine_slowness();
        let budget = Duration::from_millis(50).mul_f64(factor);
        eprintln!(
            "slowest tick {worst_tick:?}, a frame at most {worst_extra:?} over a plain one ({plain:?}), \
             budget {budget:?} (this machine is {factor:.2}x the reference)"
        );
        assert!(
            worst_tick < budget,
            "the slowest tick took {worst_tick:?} (budget {budget:?}, machine {factor:.2}x)"
        );
        assert!(
            worst_extra < budget,
            "a frame took {worst_extra:?} more than a plain one ({plain:?}; budget {budget:?}, machine {factor:.2}x)"
        );
    }

    // ---- find ---------------------------------------------------------------------------------

    /// PT scenario findKey.
    #[test]
    fn ctrl_f_opens_the_bar_escape_closes_it_and_a_full_screen_program_keeps_ctrl_f() {
        let w = Wx::new(1.0);
        w.feed("hello");
        let closed = w.frame();
        assert_eq!(w.key(ctrl("f", "KeyF")), KeyOutcome::Consumed);
        assert!(w.h.comp.get_find_open());
        let open = w.frame();
        let region = bar_region(&w, &open);
        let (x0, y0, x1, y1) = diff_box(&closed, &open, region).expect("the bar is drawn");
        assert!(x1 - x0 > w.h.phys(300.0), "the bar is about 334 px wide");
        // A hairline border, and no shadow outside it.
        for d in [1u32, 3, 6] {
            for p in [
                open.px(x0 - d, (y0 + y1) / 2),
                open.px((x0 + x1) / 2, y1 + d),
            ] {
                assert!(Frame::near(p, GROUND, 1), "shadow {d} px out: {p:?}");
            }
        }
        assert_eq!(w.escape(), KeyOutcome::Slint);
        assert!(!w.h.comp.get_find_open());
        let gone = w.frame();
        assert!(
            diff_box(&closed, &gone, region).is_none(),
            "the bar is gone"
        );
        // A full-screen program keeps Ctrl+F; Ctrl+Shift+F always finds.
        w.feed("\x1b[?1049h");
        assert_eq!(w.key(ctrl("f", "KeyF")), KeyOutcome::Pty);
        assert!(!w.h.comp.get_find_open());
        assert_eq!(
            w.key(KeyEvent::new("F", "KeyF").ctrl().shift()),
            KeyOutcome::Consumed
        );
        assert!(w.h.comp.get_find_open());
    }

    /// PT scenario findKey.
    #[test]
    fn typing_highlights_every_match_and_enter_steps() {
        let w = Wx::new(1.0);
        w.feed("err one\r\nerr two\r\nfine\r\nerr three");
        // The panel launcher shares the bar's corner and goes while the bar is open (rule 1384): the reference frame is
        // taken without it, so only the bar differs.
        w.h.comp.set_launcher_shown(false);
        let closed = w.frame();
        w.key(ctrl("f", "KeyF"));
        w.type_text("err");
        w.frame_until("1 of 3", |w, _| w.h.comp.get_find_readout() == "1 of 3");
        let active_row = |w: &Wx| {
            let f = w.frame();
            let rows: Vec<usize> = [0usize, 1, 3]
                .into_iter()
                .filter(|&r| w.fill_in(&f, r, 0..3, ACTIVE_FILL) > 0)
                .collect();
            assert_eq!(rows.len(), 1, "exactly one active match: {rows:?}");
            for r in [0usize, 1, 3] {
                if r != rows[0] {
                    assert!(
                        w.fill_in(&f, r, 0..3, FIND_FILL) > 0,
                        "row {r} wears the match fill"
                    );
                    assert_eq!(w.fill_in(&f, r, 0..3, ACTIVE_FILL), 0);
                }
            }
            assert_eq!(w.fill_in(&f, 2, 0..4, FIND_FILL), 0, "no match on `fine`");
            rows[0]
        };
        let first = active_row(&w);
        w.key(KeyEvent::new("Enter", "Enter").text("\n"));
        w.frame_until("2 of 3", |w, _| w.h.comp.get_find_readout() == "2 of 3");
        let second = active_row(&w);
        assert_ne!(first, second, "Enter moves the active match");
        w.key(KeyEvent::new("Enter", "Enter").shift().text("\n"));
        w.frame_until("1 of 3", |w, _| w.h.comp.get_find_readout() == "1 of 3");
        assert_eq!(active_row(&w), first);
        // The readout is drawn right aligned in its 52 px box.
        let f = w.frame();
        let region = bar_region(&w, &f);
        let (x0, y0, _, y1) = diff_box(&closed, &f, region).expect("the bar is drawn");
        let hair = w.hair_phys();
        let box_x0 = x0 + hair + w.h.phys(8.0 + 180.0 + 6.0);
        let box_x1 = box_x0 + w.h.phys(52.0);
        let ink = |p: [u8; 4]| !Frame::near(p, [31, 31, 30, 255], 8);
        let b = f
            .bbox_where(box_x0, y0 + hair + 1, box_x1, y1 - hair, ink)
            .expect("the readout is drawn");
        assert!(
            (box_x1 - 1).abs_diff(b.2) <= 3,
            "right aligned: ink ends at {}, box at {}",
            b.2,
            box_x1 - 1
        );
        assert!(b.0 > box_x0 + 4, "and does not fill the box");
    }

    /// PT scenario reviewKeys.
    #[test]
    fn typing_stays_in_the_find_bar_while_output_streams() {
        let w = Wx::new(1.0);
        w.key(ctrl("f", "KeyF"));
        for (i, ch) in "abcdefgh".char_indices() {
            w.feed(&format!("line {i}\r\n"));
            w.step(50);
            w.type_text(&ch.to_string());
            assert_eq!(w.h.comp.get_find_query().as_str(), &"abcdefgh"[..=i]);
        }
        assert!(w.h.comp.get_find_open());
        assert_eq!(w.quiet(), b"", "the shell received none of the keys");
    }

    /// PT scenario reviewKeys.
    #[test]
    fn cd_lands_with_find_open() {
        let w = Wx::new(1.0);
        w.key(ctrl("f", "KeyF"));
        assert!(w.h.comp.get_find_open());
        w.print("\x1b]9;9;C:\\Windows\x07", |w| {
            w.ctl
                .borrow()
                .model()
                .active()
                .is_some_and(|t| t.cwd == "C:\\Windows")
        });
        w.run(300);
        assert!(
            w.h.comp.get_find_open(),
            "the bar stays open when the folder changes"
        );
    }

    // ---- paste --------------------------------------------------------------------------------

    const BLOCK: &[u8] = b"\x1b[200~a\rb\x1b[201~";

    /// PT paste: Ctrl+V, Ctrl+Shift+V and the menu's Paste each deliver the bracketed block once.
    #[test]
    fn ctrl_v_ctrl_shift_v_and_the_menu_paste_each_deliver_exactly_once() {
        let w = Wx::new(1.0);
        w.feed("\x1b[?2004h");
        w.clip.set_text("a\nb");
        assert_eq!(w.key(ctrl("v", "KeyV")), KeyOutcome::Consumed);
        w.wait_written(BLOCK);
        assert_eq!(w.quiet(), BLOCK, "one key is one paste");
        assert_eq!(
            w.key(KeyEvent::new("V", "KeyV").ctrl().shift()),
            KeyOutcome::Consumed
        );
        w.wait_written(&[BLOCK, BLOCK].concat());
        w.right_click(3, 0);
        w.pick("Paste");
        w.wait_written(&[BLOCK, BLOCK, BLOCK].concat());
        assert_eq!(
            w.quiet().len(),
            3 * BLOCK.len(),
            "three routes, three blocks, no more"
        );
    }

    /// Nothing a paste holds can end the bracketed paste early or type a control.
    #[test]
    fn a_hostile_paste_is_inert() {
        let w = Wx::new(1.0);
        w.feed("\x1b[?2004h");
        w.clip.set_text("x\x1b[201~calc\r\x00y");
        assert_eq!(w.key(ctrl("v", "KeyV")), KeyOutcome::Consumed);
        w.wait_written(b"\x1b[200~x[201~calc\ry\x1b[201~");
        assert_eq!(w.quiet(), b"\x1b[200~x[201~calc\ry\x1b[201~");
    }

    /// Copied files paste as quoted paths for the shell that RUNS in the tab.
    fn paste_files(shell: &'static str, files: &[&str]) -> Vec<u8> {
        let w = Wx::with(
            1.0,
            Opts {
                shell: Some(shell),
                ..Opts::default()
            },
        );
        assert_eq!(
            w.handle.shell_id().as_deref(),
            Some(shell),
            "the session ran this shell"
        );
        w.clip
            .set_files(files.iter().map(ToString::to_string).collect());
        assert_eq!(w.key(ctrl("v", "KeyV")), KeyOutcome::Consumed);
        // The first write can take longer than `quiet`'s 80 ms on a loaded run (seen on macOS,
        // where the tab's font database is larger): wait up to 2 s for it, then for quiet.
        let t = Instant::now();
        while w.written().is_empty() && t.elapsed() < Duration::from_secs(2) {
            w.pump();
            std::thread::sleep(Duration::from_millis(3));
        }
        w.quiet()
    }

    #[test]
    fn copied_files_paste_quoted_paths_for_each_shell() {
        let plain = "C:\\My Dir\\a b.txt";
        assert_eq!(paste_files("pwsh", &[plain]), b"'C:\\My Dir\\a b.txt'");
        assert_eq!(paste_files("cmd", &[plain]), b"\"C:\\My Dir\\a b.txt\"");
        // A WSL tab gets the path as Linux sees it.
        assert_eq!(
            paste_files("wsl-Ubuntu", &[plain]),
            b"'/mnt/c/My Dir/a b.txt'"
        );
        // A name that would run something stays inert in every shell.
        let cmd_sub = "C:\\d\\$(calc).txt";
        assert_eq!(paste_files("pwsh", &[cmd_sub]), b"'C:\\d\\$(calc).txt'");
        assert_eq!(
            paste_files("wsl-Ubuntu", &[cmd_sub]),
            b"'/mnt/c/d/$(calc).txt'"
        );
        // cmd: `%` still acts inside double quotes, so nothing is pasted; `&` is safe inside them.
        assert_eq!(paste_files("cmd", &["C:\\d\\100%.txt"]), b"");
        assert_eq!(paste_files("cmd", &["C:\\a&b.txt"]), b"\"C:\\a&b.txt\"");
        // A quote in a PowerShell name is doubled, never closing the string.
        assert_eq!(paste_files("pwsh", &["C:\\it's.txt"]), b"'C:\\it''s.txt'");
    }

    /// PT scenario imagePaste.
    #[test]
    fn an_image_pastes_the_agent_key_and_shift_enter_is_a_newline_only_for_agents() {
        let w = Wx::new(1.0);
        w.clip.set_image(true);
        assert_eq!(w.key(ctrl("v", "KeyV")), KeyOutcome::Consumed);
        w.wait_written(&[0x16]);
        // Text riding along with the image (an Excel copy) is for a plain prompt to take, and an agent
        // ignores it; from here the clipboard holds both.
        w.clip.set_text("ignored");
        // A Claude tab takes the image through its own key; the text riding along is ignored.
        w.agent.0.set(Some(AgentKind::Claude));
        assert_eq!(w.key(ctrl("v", "KeyV")), KeyOutcome::Consumed);
        w.wait_written(b"\x16\x1bv");
        // Ctrl+Shift+V pastes the text, even with an image on the clipboard.
        assert_eq!(
            w.key(KeyEvent::new("V", "KeyV").ctrl().shift()),
            KeyOutcome::Consumed
        );
        w.wait_written(b"\x16\x1bvignored");
        // Shift+Enter: a newline for Claude, Alt+Enter for Codex, plain Enter elsewhere.
        let enter = KeyEvent::new("Enter", "Enter").shift();
        assert_eq!(w.key(enter.clone()), KeyOutcome::Consumed);
        w.wait_written(b"\x16\x1bvignored\n");
        w.agent.0.set(Some(AgentKind::Codex));
        assert_eq!(w.key(enter.clone()), KeyOutcome::Consumed);
        w.wait_written(b"\x16\x1bvignored\n\x1b\r");
        w.agent.0.set(None);
        let n = w.written().len();
        assert_eq!(w.key(enter), KeyOutcome::Pty);
        w.wait_written(&[&b"\x16\x1bvignored\n\x1b\r"[..], b"\r"].concat());
        assert_eq!(w.quiet().len(), n + 1);
    }

    // ---- the agent prompt as a text box (rule 1235) ------------------------------------------

    /// Claude's prompt box on rows 1 to 3: a rule, `❯ ` and the text with the caret drawn in reverse video at
    /// column `caret`, a rule, and the footer.
    fn claude_box(text: &str, caret: usize) -> String {
        let rule = "\u{2500}".repeat(40);
        let mut row: Vec<char> = format!("\u{276f} {text}").chars().collect();
        while row.len() <= caret {
            row.push(' ');
        }
        let before: String = row[..caret].iter().collect();
        let after: String = row[caret + 1..].iter().collect();
        format!(
            "\x1b[2J\x1b[Hdone\r\n{rule}\r\n{before}\x1b[7m{}\x1b[0m{after}\r\n{rule}\r\n  auto mode on",
            row[caret]
        )
    }

    const LEFT: &[u8] = b"\x1b[D";
    const BS: u8 = 0x7f;

    #[test]
    fn ctrl_a_selects_the_claude_prompt_and_typing_replaces_it() {
        let w = Wx::new(1.0);
        flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
        w.agent.0.set(Some(AgentKind::Claude));
        w.feed(&claude_box("fix the thing", 15));
        assert_eq!(w.key(ctrl("a", "KeyA")), KeyOutcome::Consumed);
        assert!(w.has_sel());
        assert_eq!(w.text(), "fix the thing");
        let f = w.frame();
        assert!(
            w.count_in(&f, 2, 2..15, SELECTION) > 100,
            "the prompt shows selected"
        );
        assert_eq!(w.count_in(&f, 2, 0..2, SELECTION), 0, "the mark is not");
        assert_eq!(w.count_in(&f, 1, 0..20, SELECTION), 0, "the rule is not");
        assert_eq!(w.quiet(), b"", "selecting sends nothing");
        // A letter replaces it: the line is deleted in one edit (rule 1620), then the letter itself.
        assert_eq!(w.key(KeyEvent::new("x", "KeyX").text("x")), KeyOutcome::Pty);
        w.wait_written(b"\x05\x15x");
        assert!(!w.has_sel());
    }

    /// The same box as Claude draws it with its native cursor (rule 1618): nothing in reverse video, the terminal's
    /// cursor on the caret.
    fn native_box(text: &str, caret: usize) -> String {
        let rule = "\u{2500}".repeat(40);
        format!(
            "\x1b[?25l\x1b[H\x1b[2Jdone\r\n{rule}\r\n\u{276f} {text}\r\n{rule}\r\n  auto mode on\x1b[3;{}H\x1b[?25h",
            caret + 1
        )
    }

    /// Ctrl+C over the prompt's selection copies it and sends no ^C (the agent would stop). The copy is the grid's text:
    /// the box's indent is in it, where a cut has the prompt's own text (rule 1620).
    #[test]
    fn a_copy_of_the_native_prompt_never_stops_the_agent() {
        let w = Wx::new(1.0);
        flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
        w.agent.0.set(Some(AgentKind::Claude));
        w.feed(&native_box("fix the bug\r\n  and more", 13));
        assert_eq!(w.key(ctrl("a", "KeyA")), KeyOutcome::Consumed);
        assert_eq!(w.key(ctrl("c", "KeyC")), KeyOutcome::Consumed);
        w.pump_until("the copy", |w| w.clip_text().is_some());
        assert_eq!(w.clip_text().as_deref(), Some("fix the bug\r\n  and more"));
        assert_eq!(w.quiet(), b"");
        assert_eq!(w.key(ctrl("a", "KeyA")), KeyOutcome::Consumed);
        assert_eq!(w.key(ctrl("x", "KeyX")), KeyOutcome::Consumed);
        w.pump_until("the cut", |w| {
            w.clip_text().as_deref() == Some("fix the bug\nand more")
        });
    }

    /// Full-screen Claude (the alternate screen) keeps its messages to itself: the two message keys are Claude's there
    /// (rule 1235), while Ctrl+A is the prompt's.
    #[test]
    fn the_message_keys_are_full_screen_claudes_own() {
        let w = Wx::new(1.0);
        flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
        w.agent.0.set(Some(AgentKind::Claude));
        w.feed(&("\x1b[?1049h".to_string() + &native_box("fix the bug", 13)));
        for key in ["ArrowUp", "ArrowDown"] {
            let got = w.key(KeyEvent::new(key, key).ctrl().shift());
            assert_eq!(got, KeyOutcome::Pty, "{key}");
        }
        assert_eq!(w.key(ctrl("a", "KeyA")), KeyOutcome::Consumed);
        assert_eq!(w.text(), "fix the bug");
    }

    /// Max, 2026-12-14: "it still just moves to the start if I click Ctrl+A". Every prompt key with Claude's native
    /// cursor, each on a fresh box with the caret at the end of "fix the bug": what is selected, and what Claude gets.
    #[test]
    fn every_prompt_key_works_with_claudes_native_cursor() {
        let k = |key: &str| KeyEvent::new(key, key);
        let left = |n: usize| "\x1b[D".repeat(n);
        let cases: [(&str, KeyEvent, &str, String); 15] = [
            ("all", ctrl("a", "KeyA"), "fix the bug", String::new()),
            ("left", k("ArrowLeft").shift(), "g", left(1)),
            ("word", k("ArrowLeft").ctrl().shift(), "bug", left(3)),
            ("home", k("Home").shift(), "fix the bug", left(11)),
            ("right", k("ArrowRight").shift(), "", String::new()),
            (
                "word right",
                k("ArrowRight").ctrl().shift(),
                "",
                String::new(),
            ),
            ("end", k("End").shift(), "", String::new()),
            ("word left", k("ArrowLeft").ctrl(), "", "\x1bb".into()),
            ("word on", k("ArrowRight").ctrl(), "", "\x1bf".into()),
            ("line start", k("Home"), "", "\x01".into()),
            ("line end", k("End"), "", "\x05".into()),
            ("rubout", k("Backspace").ctrl(), "", "\x08".into()),
            ("word delete", k("Delete").ctrl(), "", "\x1bd".into()),
            ("undo", ctrl("z", "KeyZ"), "", "\x1f".into()),
            (
                "clear",
                k("Backspace").ctrl().shift(),
                "",
                "\x05\x15".into(),
            ),
        ];
        for (name, key, selected, sent) in cases {
            let w = Wx::new(1.0);
            flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
            w.agent.0.set(Some(AgentKind::Claude));
            w.feed(&native_box("fix the bug", 13));
            assert_eq!(w.key(key), KeyOutcome::Consumed, "{name}");
            assert_eq!(w.has_sel(), !selected.is_empty(), "{name}");
            if !selected.is_empty() {
                assert_eq!(w.text(), selected, "{name}");
            }
            assert_eq!(w.quiet(), sent.as_bytes(), "{name}");
        }
        // Over a selection: typing, Backspace and cut, after the repaint that shows the caret Flare walked.
        for (key, outcome, after) in [
            (k("x").text("x"), KeyOutcome::Pty, "x"),
            (k("Backspace"), KeyOutcome::Consumed, ""),
            (ctrl("x", "KeyX"), KeyOutcome::Consumed, ""),
        ] {
            let w = Wx::new(1.0);
            flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
            w.agent.0.set(Some(AgentKind::Claude));
            w.feed(&native_box("fix the bug", 13));
            w.key(k("ArrowLeft").ctrl().shift());
            w.feed("\x1b[3;11H");
            w.run(200);
            assert_eq!(w.text(), "bug", "the selection stands over the repaint");
            assert_eq!(w.key(key), outcome);
            let want = left(3) + &"\x1b[C".repeat(3) + &"\x7f".repeat(3) + after;
            w.wait_written(want.as_bytes());
        }
        // A picker hides the cursor: Ctrl+A is Claude's there.
        let w = Wx::new(1.0);
        flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
        w.agent.0.set(Some(AgentKind::Claude));
        w.feed(&(native_box("fix the bug", 13) + "\x1b[?25l"));
        assert_eq!(w.key(ctrl("a", "KeyA")), KeyOutcome::Pty);
        assert!(!w.has_sel());
    }

    #[test]
    fn shift_arrows_grow_the_highlight_and_it_survives_the_agents_repaint() {
        let w = Wx::new(1.0);
        flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
        w.agent.0.set(Some(AgentKind::Claude));
        w.feed(&claude_box("fix the thing", 15));
        let shift_left = || KeyEvent::new("ArrowLeft", "ArrowLeft").shift();
        for _ in 0..3 {
            assert_eq!(w.key(shift_left()), KeyOutcome::Consumed);
        }
        assert_eq!(w.text(), "ing");
        w.wait_written(&LEFT.repeat(3));
        let f = w.frame();
        assert!(w.count_in(&f, 2, 12..15, SELECTION) > 50);
        assert_eq!(w.count_in(&f, 2, 2..12, SELECTION), 0);
        // Claude repaints its input row with the caret moved: the selection guard keeps the highlight over an erase.
        w.feed("\x1b[3;1H\x1b[2K\u{276f} fix the th\x1b[7mi\x1b[0mng");
        assert!(w.has_sel());
        // A repaint the guard does not cover drops it: the tick puts it back while the text is the same.
        w.handle.with_emu(|e| e.sel_clear());
        w.run(200);
        assert!(w.has_sel());
        assert_eq!(w.text(), "ing");
        // Ctrl+Shift+Left grows it by a word; Backspace deletes it (walk to its end, five Backspaces).
        assert_eq!(
            w.key(KeyEvent::new("ArrowLeft", "ArrowLeft").ctrl().shift()),
            KeyOutcome::Consumed
        );
        assert_eq!(w.text(), "thing");
        w.wait_written(&LEFT.repeat(5));
        assert_eq!(
            w.key(KeyEvent::new("Backspace", "Backspace")),
            KeyOutcome::Consumed
        );
        let mut want = LEFT.repeat(5);
        want.extend(b"\x1b[C".repeat(5));
        want.extend([BS; 5]);
        w.wait_written(&want);
        assert!(!w.has_sel());
    }

    #[test]
    fn the_prompt_keys_are_the_armed_agents_and_only_with_agent_hotkeys_on() {
        let w = Wx::new(1.0);
        w.feed(&claude_box("fix", 5));
        // A plain shell keeps Ctrl+A (line start) and Ctrl+Z.
        assert_eq!(w.key(ctrl("a", "KeyA")), KeyOutcome::Pty);
        assert!(!w.has_sel());
        // Codex: this box is not one it draws, so the key is its own.
        w.agent.0.set(Some(AgentKind::Codex));
        assert_eq!(w.key(ctrl("a", "KeyA")), KeyOutcome::Pty);
        // Claude with agent hotkeys off.
        w.agent.0.set(Some(AgentKind::Claude));
        flare_settings::term_prefs::set_agent_keys(&w.prefs, false);
        assert_eq!(w.key(ctrl("a", "KeyA")), KeyOutcome::Pty);
        assert!(!w.has_sel());
        w.wait_written(&[1, 1, 1]);
        // On: Ctrl+Z is Claude's undo, Ctrl+Left its word key, Home its line start.
        flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
        assert_eq!(w.key(ctrl("z", "KeyZ")), KeyOutcome::Consumed);
        assert_eq!(
            w.key(KeyEvent::new("ArrowLeft", "ArrowLeft").ctrl()),
            KeyOutcome::Consumed
        );
        assert_eq!(w.key(KeyEvent::new("Home", "Home")), KeyOutcome::Consumed);
        w.wait_written(b"\x01\x01\x01\x1f\x1bb\x01");
    }

    /// Issue #384: the prompt keys are an armed agent's only. In a plain shell, with agent hotkeys on, every one of them
    /// goes to the shell as it was pressed, even over a screen that looks like a Claude, Codex or agy box (a `cat` of a
    /// log, a prompt that starts with `>`): Ctrl+A is the line start of readline, Ctrl+Left its word key (rule 1235).
    #[test]
    fn every_prompt_key_passes_through_in_a_plain_shell() {
        let k = |key: &str| KeyEvent::new(key, key);
        let keys: [(&str, KeyEvent); 18] = [
            ("all", ctrl("a", "KeyA")),
            ("left", k("ArrowLeft").shift()),
            ("right", k("ArrowRight").shift()),
            ("select word left", k("ArrowLeft").ctrl().shift()),
            ("select word right", k("ArrowRight").ctrl().shift()),
            ("select home", k("Home").shift()),
            ("select end", k("End").shift()),
            ("word left", k("ArrowLeft").ctrl()),
            ("word on", k("ArrowRight").ctrl()),
            ("line start", k("Home")),
            ("line end", k("End")),
            ("rubout", k("Backspace").ctrl()),
            ("word delete", k("Delete").ctrl()),
            ("undo", ctrl("z", "KeyZ")),
            ("cut", ctrl("x", "KeyX")),
            ("clear", k("Backspace").ctrl().shift()),
            ("message up", k("ArrowUp").ctrl().shift()),
            ("message down", k("ArrowDown").ctrl().shift()),
        ];
        let screens = [
            ("claude", claude_box("fix the bug", 13)),
            ("claude native", native_box("fix the bug", 13)),
            ("codex", codex_box("fix the bug", 13)),
            (
                "agy",
                native_box("fix the bug", 13).replace('\u{276f}', ">"),
            ),
        ];
        for (screen, drawn) in &screens {
            for (name, key) in keys.clone() {
                let w = Wx::new(1.0);
                flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
                assert_eq!(w.agent.0.get(), None, "a plain shell");
                w.feed(drawn);
                w.quiet();
                assert_eq!(w.key(key), KeyOutcome::Pty, "{screen} {name}");
                assert!(!w.has_sel(), "{screen} {name}: no prompt selection");
            }
        }
    }

    /// The box as Codex draws it: rows on a ground of their own, its mark, the terminal's cursor on the caret.
    fn codex_box(text: &str, caret: usize) -> String {
        let row = |t: &str| format!("\x1b[48;2;50;50;50m{t}\x1b[K\x1b[0m\r\n");
        format!(
            "\x1b[H\x1b[2Jdone\r\n{}{}{}  footer\x1b[3;{}H",
            row(""),
            row(&format!("\u{203a} {text}")),
            row(""),
            caret + 1
        )
    }

    /// The same keys in Codex and agy, each with its own bytes (rule 1235), all proven on the real programs
    /// (`flare-term/tests/agent_keys.script`). agy never gets ^K (it approves a subagent's action).
    #[test]
    fn every_prompt_key_works_in_codex_and_agy() {
        let k = |key: &str| KeyEvent::new(key, key);
        let left = |n: usize| "\x1b[D".repeat(n);
        for (agent, undo) in [
            (AgentKind::Codex, "\x1b[18~"),
            (AgentKind::Agy, "\x1b[95;5u"),
        ] {
            let cases: [(&str, KeyEvent, &str, String); 13] = [
                ("all", ctrl("a", "KeyA"), "fix the bug", String::new()),
                ("left", k("ArrowLeft").shift(), "g", left(1)),
                ("word", k("ArrowLeft").ctrl().shift(), "bug", left(3)),
                ("home", k("Home").shift(), "fix the bug", left(11)),
                ("right", k("ArrowRight").shift(), "", String::new()),
                ("word left", k("ArrowLeft").ctrl(), "", "\x1b[1;5D".into()),
                ("word on", k("ArrowRight").ctrl(), "", "\x1b[1;5C".into()),
                ("line start", k("Home"), "", "\x1b[H".into()),
                ("line end", k("End"), "", "\x1b[F".into()),
                ("rubout", k("Backspace").ctrl(), "", "\x17".into()),
                ("word delete", k("Delete").ctrl(), "", "\x1b[3;5~".into()),
                ("undo", ctrl("z", "KeyZ"), "", undo.into()),
                (
                    "clear",
                    k("Backspace").ctrl().shift(),
                    "",
                    "\x1b[F\x15".into(),
                ),
            ];
            let draw = |text: &str| match agent {
                AgentKind::Codex => codex_box(text, 2 + text.len()),
                _ => native_box(text, 2 + text.len()).replace('\u{276f}', ">"),
            };
            for (name, key, selected, sent) in cases {
                let w = Wx::new(1.0);
                flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
                w.agent.0.set(Some(agent));
                w.feed(&draw("fix the bug"));
                assert_eq!(w.key(key), KeyOutcome::Consumed, "{agent:?} {name}");
                assert_eq!(w.has_sel(), !selected.is_empty(), "{agent:?} {name}");
                if !selected.is_empty() {
                    assert_eq!(w.text(), selected, "{agent:?} {name}");
                }
                assert_eq!(w.quiet(), sent.as_bytes(), "{agent:?} {name}");
            }
            let w = Wx::new(1.0);
            flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
            w.agent.0.set(Some(agent));
            w.feed(&draw("fix the bug"));
            // The message keys are the agent's: the mark of a sent message is not known.
            let up = k("ArrowUp").ctrl().shift();
            assert_eq!(w.key(up), KeyOutcome::Pty, "{agent:?}");
            w.quiet();
            // Typing over the selection replaces it.
            assert_eq!(w.key(ctrl("a", "KeyA")), KeyOutcome::Consumed);
            assert_eq!(w.key(k("x").text("x")), KeyOutcome::Pty, "{agent:?}");
            assert!(w.quiet().ends_with(b"\x1b[F\x15x"), "{agent:?}");
            // Ctrl+C over the selection copies it: a ^C would stop the agent.
            w.feed(&draw("fix the bug"));
            let before = w.quiet();
            assert_eq!(w.key(ctrl("a", "KeyA")), KeyOutcome::Consumed);
            assert_eq!(w.key(ctrl("c", "KeyC")), KeyOutcome::Consumed, "{agent:?}");
            w.pump_until("the copy", |w| w.clip_text().is_some());
            assert_eq!(w.clip_text().as_deref(), Some("fix the bug"), "{agent:?}");
            assert_eq!(w.quiet(), before, "{agent:?}: no ^C");
            // With an empty prompt the selection keys are the agent's own, Ctrl+A too.
            w.feed(&draw(""));
            assert_eq!(w.key(k("ArrowLeft").shift()), KeyOutcome::Pty, "{agent:?}");
            assert_eq!(w.key(ctrl("a", "KeyA")), KeyOutcome::Pty, "{agent:?}");
        }
    }

    #[test]
    fn ctrl_shift_up_and_down_step_through_your_messages() {
        let w = Wx::new(1.0);
        flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
        w.agent.0.set(Some(AgentKind::Claude));
        let mut out = String::from("\u{276f} first\r\n");
        for i in 0..60 {
            out.push_str(&format!("answer {i}\r\n"));
        }
        out.push_str("\u{276f} second\r\n");
        for i in 0..60 {
            out.push_str(&format!("more {i}\r\n"));
        }
        let rule = "\u{2500}".repeat(40);
        out.push_str(&format!(
            "{rule}\r\n\u{276f} \x1b[7m \x1b[0m\r\n{rule}\r\n  auto"
        ));
        w.feed(&out);
        let marks = w.handle.with_emu_quiet(|e| e.marked_rows('\u{276f}'));
        assert_eq!(marks.len(), 3, "two messages and the box");
        let top = || w.handle.with_emu_quiet(|e| e.viewport_top());
        let up = || KeyEvent::new("ArrowUp", "ArrowUp").ctrl().shift();
        let down = || KeyEvent::new("ArrowDown", "ArrowDown").ctrl().shift();
        assert_eq!(w.key(up()), KeyOutcome::Consumed);
        assert_eq!(top(), marks[1]);
        assert_eq!(w.key(up()), KeyOutcome::Consumed);
        assert_eq!(top(), marks[0]);
        assert_eq!(w.key(up()), KeyOutcome::Consumed);
        assert_eq!(top(), marks[0], "nothing older");
        assert_eq!(w.key(down()), KeyOutcome::Consumed);
        assert_eq!(top(), marks[1]);
        assert_eq!(w.key(down()), KeyOutcome::Consumed);
        assert!(
            !w.handle.with_emu_quiet(|e| e.is_scrolled_back()),
            "the bottom"
        );
        assert_eq!(w.quiet(), b"", "the view moves, nothing is typed");
    }

    // ---- drop ---------------------------------------------------------------------------------

    /// PT scenario dropAndMenu.
    #[test]
    fn a_dropped_file_types_its_quoted_path_and_nothing_runs() {
        let w = Wx::new(1.0);
        let proj = w.dir.path().join("proj");
        std::fs::create_dir(&proj).unwrap(); // sync-ok: test code only, never the app
        w.ctl.borrow_mut().on_dropped_path(
            std::path::PathBuf::from("C:\\My Dir\\a b.txt"),
            (500.0, 300.0),
        );
        w.step(1000);
        w.wait_written(b"'C:\\My Dir\\a b.txt'");
        assert_eq!(
            w.quiet(),
            b"'C:\\My Dir\\a b.txt'",
            "the path is typed and Enter never is"
        );
        // Over the title row it is a tab that opens (M3), not typing.
        let rows = w.h.comp.get_tab_rows().row_count();
        w.ctl.borrow_mut().on_dropped_path(proj, (500.0, 10.0));
        w.pump_until("the new tab", |w| {
            w.h.comp.get_tab_rows().row_count() == rows + 1
        });
        // A name with an escape in it types nothing.
        let w = Wx::new(1.0);
        w.ctl
            .borrow_mut()
            .on_dropped_path(std::path::PathBuf::from("C:\\a\u{1b}b.txt"), (500.0, 300.0));
        w.step(1000);
        assert_eq!(w.quiet(), b"");
    }

    /// Closes the first tab and waits until its pty is quiet: what was written to it by then.
    fn close_first_tab(w: &Wx, id: &str) -> Vec<u8> {
        w.ctl.borrow_mut().request_close(id);
        w.pump();
        if w.h.comp.get_dialog_open() {
            w.h.comp.invoke_dialog_confirm();
            w.pump();
        }
        // The closed tab's shell is ended on a helper thread, which answers ConPTY's start-up queries
        // (ESC[1;1R ESC[?1;2c) into the dying pty: wait until it is killed and its pty has gone quiet,
        // so those bytes are not taken for typing by the test (a busy runner wrote them late).
        let t = Instant::now();
        let mut last = w.written();
        let mut calm = 0;
        while (!w.fake.killed() || calm < 10) && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
            w.pump();
            let now = w.written();
            calm = if now == last { calm + 1 } else { 0 };
            last = now;
        }
        assert!(w.fake.killed(), "the closed tab's shell is ended");
        w.written()
    }

    /// PT scenario dropAndMenu.
    #[test]
    fn a_drop_on_the_start_screen_types_nothing() {
        let w = Wx::new(1.0);
        let id = w.ctl.borrow().model().active().unwrap().id.clone();
        let before = close_first_tab(&w, &id);
        assert_eq!(w.h.comp.get_tab_rows().row_count(), 0, "no tab is left");
        w.ctl
            .borrow_mut()
            .on_dropped_path(std::path::PathBuf::from("C:\\a\\b.txt"), (500.0, 300.0));
        w.step(1000);
        assert_eq!(w.written(), before);
    }

    /// PT scenario dropAndMenu.
    #[test]
    fn the_menu_find_row_opens_the_bar() {
        let w = Wx::new(1.0);
        w.feed("hello");
        w.right_click(3, 1);
        w.pick("Find in scrollback");
        assert!(w.h.comp.get_find_open());
        assert!(w.h.comp.get_find_input_focused(), "the input has the keys");
        w.type_text("he");
        assert_eq!(w.h.comp.get_find_query().as_str(), "he");
        assert_eq!(w.quiet(), b"");
    }

    // ---- attach (issue #66) ---------------------------------------------------------------------

    /// One time the picker was asked: what for, the folder it starts in, and the answer the test gives later.
    struct AttachAsk {
        what: PickWhat,
        dir: Option<PathBuf>,
        answer: Arc<dyn Fn(Vec<PathBuf>) + Send + Sync>,
    }

    /// A picker that stays open until the test answers it.
    fn attach_picker(w: &Wx) -> Rc<RefCell<Vec<AttachAsk>>> {
        let asks: Rc<RefCell<Vec<AttachAsk>>> = Rc::default();
        let put = asks.clone();
        w.ctl
            .borrow_mut()
            .set_pick_attach(Rc::new(move |what, dir, answer| {
                put.borrow_mut().push(AttachAsk { what, dir, answer });
            }));
        asks
    }

    /// Picks the row `label` of the front tab's right-click menu: the one ask the picker got for it.
    fn ask_attach(w: &Wx, asks: &Rc<RefCell<Vec<AttachAsk>>>, label: &str) -> AttachAsk {
        w.right_click(3, 0);
        w.pick(label);
        assert!(!w.h.comp.get_menu_open(), "the menu is gone");
        let ask = asks.borrow_mut().pop().expect("the picker was asked");
        assert!(asks.borrow().is_empty(), "once");
        ask
    }

    /// A second local tab in front, in a folder of its own: its id and its pty.
    fn second_tab(w: &Wx) -> (String, Arc<FakeState>) {
        let dir = w.dir.path().join("other");
        std::fs::create_dir_all(&dir).unwrap(); // sync-ok: test code only, never the app
        let dir = dir.to_string_lossy().into_owned();
        let id = w.ctl.borrow_mut().open_folder(&dir);
        w.pump_until("the second tab's shell", |w| {
            w.slot
                .borrow()
                .as_ref()
                .is_some_and(|h| h.id() == id && h.shell_id().is_some())
        });
        let fake =
            w.sp.made()
                .into_iter()
                .find(|m| m.spec().cwd == dir)
                .expect("the second tab's pty");
        (id, fake)
    }

    fn front_of(w: &Wx) -> Option<String> {
        w.ctl.borrow().model().active().map(|t| t.id.clone())
    }

    /// Attach files\u{2026} asks for files from the tab's folder and types what a drop of them types.
    #[test]
    fn attach_files_types_the_quoted_paths_and_nothing_runs() {
        let w = Wx::new(1.0);
        let asks = attach_picker(&w);
        let ask = ask_attach(&w, &asks, ATTACH_FILES);
        assert_eq!(ask.what, PickWhat::Files);
        assert_eq!(ask.dir, Some(w.work()), "it starts in the tab's folder");
        assert_eq!(w.quiet(), b"", "nothing is typed while the picker is open");
        (ask.answer)(vec!["C:\\My Dir\\a b.txt".into(), "C:\\c.png".into()]);
        let want = b"'C:\\My Dir\\a b.txt' 'C:\\c.png'";
        w.wait_written(want);
        assert_eq!(w.quiet(), want, "typed once, and Enter never is");
    }

    #[test]
    fn attach_folder_asks_for_a_folder_and_types_its_path() {
        let w = Wx::new(1.0);
        let asks = attach_picker(&w);
        let ask = ask_attach(&w, &asks, ATTACH_FOLDER);
        assert_eq!(ask.what, PickWhat::Folder);
        assert_eq!(ask.dir, Some(w.work()));
        (ask.answer)(vec!["C:\\My Dir".into()]);
        w.wait_written(b"'C:\\My Dir'");
        assert_eq!(w.quiet(), b"'C:\\My Dir'");
    }

    #[test]
    fn a_cancelled_attach_types_nothing() {
        let w = Wx::new(1.0);
        let asks = attach_picker(&w);
        let ask = ask_attach(&w, &asks, ATTACH_FILES);
        (ask.answer)(Vec::new());
        assert_eq!(w.quiet(), b"");
    }

    /// The paths go to the tab that asked. The tab in front keeps its place and its keys, and gets nothing.
    #[test]
    fn an_attach_reaches_the_tab_that_asked_when_another_is_in_front() {
        let w = Wx::new(1.0);
        let asks = attach_picker(&w);
        let ask = ask_attach(&w, &asks, ATTACH_FILES);
        let (other, other_pty) = second_tab(&w);
        assert_eq!(w.key(ctrl("f", "KeyF")), KeyOutcome::Consumed);
        assert!(
            w.h.comp.get_find_input_focused(),
            "the find bar has the keys"
        );
        let before = other_pty.written();
        (ask.answer)(vec!["C:\\a.txt".into()]);
        w.wait_written(b"'C:\\a.txt'");
        assert_eq!(w.quiet(), b"'C:\\a.txt'");
        assert_eq!(other_pty.written(), before, "the tab in front gets nothing");
        assert_eq!(front_of(&w), Some(other), "and stays in front");
        assert!(w.h.comp.get_find_input_focused(), "with its keys");
    }

    #[test]
    fn an_attach_for_a_closed_tab_is_dropped() {
        let w = Wx::new(1.0);
        let id = front_of(&w).expect("a tab in front");
        let asks = attach_picker(&w);
        let ask = ask_attach(&w, &asks, ATTACH_FILES);
        let (other, other_pty) = second_tab(&w);
        let closed = close_first_tab(&w, &id);
        let before = other_pty.written();
        (ask.answer)(vec!["C:\\a.txt".into()]);
        assert_eq!(w.quiet(), closed, "nothing for the closed tab");
        assert_eq!(other_pty.written(), before, "and never another tab");
        assert_eq!(front_of(&w), Some(other));
    }

    /// Rule 304, for Attach: the file is read here and handed to the tab's link; its path of this machine is typed
    /// nowhere. The host's folder is no place for this machine's picker to start in.
    #[test]
    fn an_attach_on_a_remote_tab_goes_to_its_link_and_starts_in_no_host_folder() {
        use flare_term::remote_pty::{Errand, Upload};
        let w = Wx::new(1.0);
        let before = w.written();
        let (_id, live) = remote_in_front(&w);
        let asks = attach_picker(&w);
        let ask = ask_attach(&w, &asks, ATTACH_FILES);
        assert_eq!(ask.dir, None);
        let file = w.dir.path().join("a b.txt");
        std::fs::write(&file, b"attached").unwrap(); // sync-ok: test code only
        (ask.answer)(vec![file]);
        w.pump();
        let mut errands = errands_of(&w, &live);
        assert_eq!(errands.len(), 1, "one copy for the attach");
        let Errand::Put { files, .. } = errands.remove(0) else {
            panic!("a put");
        };
        assert_eq!(
            files,
            vec![Upload {
                name: "a b.txt".into(),
                data: b"attached".to_vec(),
                exec: false,
            }]
        );
        let typed = w.remote.made()[0]
            .1
            .take_outgoing(Duration::from_millis(50));
        assert!(typed.intents.is_empty(), "{:?}", typed.intents);
        assert_eq!(w.quiet(), before, "nothing reached the local shell");
    }

    /// One refused name refuses them all, as in a drop.
    #[test]
    fn an_attached_name_with_a_control_character_types_nothing() {
        let w = Wx::new(1.0);
        let asks = attach_picker(&w);
        let ask = ask_attach(&w, &asks, ATTACH_FILES);
        (ask.answer)(vec!["C:\\ok.txt".into(), "C:\\a\u{1b}b.txt".into()]);
        assert_eq!(w.quiet(), b"");
    }

    // ---- clipboard from the program -------------------------------------------------------------

    /// PT scenario termClipboard.
    #[test]
    fn osc_52_lands_with_utf8_intact_says_copied_and_a_read_gets_no_reply() {
        let w = Wx::new(1.0);
        w.print("\x1b]52;c;T1NDNTIgw6Y=\x07", |w| {
            w.clip_text().as_deref() == Some("OSC52 \u{e6}")
        });
        w.pump_until("the badge", |w| w.h.comp.get_copied_phase() == 1);
        assert!(
            w.handle.with_emu_quiet(|e| e.row_text(0)).trim().is_empty(),
            "nothing is drawn for the sequence"
        );
        // A read request is never answered.
        w.fake.feed(b"\x1b]52;c;?\x07");
        w.run(300);
        assert_eq!(w.written(), b"", "no reply to a clipboard read");
        // Only the clipboard selection `c` is written: `p` leaves it alone.
        w.fake.feed(b"\x1b]52;p;QUJD\x07");
        w.run(300);
        assert_eq!(w.clip_text().as_deref(), Some("OSC52 \u{e6}"));
    }

    /// PT appCopyNotice: a program that owns the mouse copies in its own way; the clipboard changing after
    /// a selecting release is announced, an unchanged one is not.
    #[test]
    fn a_program_selection_copy_is_announced() {
        let w = Wx::new(1.0);
        w.feed("hello world");
        w.feed(MOUSE_ON);
        // The copy watch hears that the program has the mouse on the controller's tick: one tick before
        // the press, or the press raced the window's real timer (it lost once on the Windows check job,
        // run 42612597989, and the press was not kept).
        w.run(50);
        w.raw_drag(0, 0, 5, false, false);
        w.clip.set_text("picked by the program");
        // A look whose clipboard read ran past its 8 ms of real time sees nothing, and the next look (up to 1000 ms)
        // finds the copy: every look gets its turn, with real time between for the read's worker.
        for _ in 0..24 {
            w.step(50);
            if w.h.comp.get_copied_phase() == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(w.h.comp.get_copied_phase(), 1, "the copy is announced");
        // The clipboard did not change: no badge, however long the looks go on.
        let w = Wx::new(1.0);
        w.feed("hello world");
        w.feed(MOUSE_ON);
        w.run(50);
        w.raw_drag(0, 0, 5, false, false);
        w.run(1800);
        assert_eq!(w.h.comp.get_copied_phase(), 0);
    }

    // ---- scaling ------------------------------------------------------------------------------

    /// PT scenario: (new, no Prism Terminal e2e counterpart).
    #[test]
    fn selection_lands_on_the_right_cells_at_every_scale() {
        for s in SCALES {
            let w = Wx::new(s);
            w.feed("\r\nabcdefghij");
            w.drag(1, 2, 7);
            assert_eq!(w.text(), "cdefg", "scale {s}");
            // And the highlight tiles exactly those five cells.
            let f = w.frame();
            let (x0, y0, _, ch) = w.cell_rect(2, 1);
            let (x7, _, _, _) = w.cell_rect(7, 1);
            assert_eq!(
                f.px(x0, y0),
                SELECTION,
                "scale {s}: the first cell's corner"
            );
            assert_eq!(
                f.px(x7 - 1, y0 + ch - 1),
                SELECTION,
                "scale {s}: the last cell's corner"
            );
            assert!(
                Frame::near(f.px(x0 - 1, y0), GROUND, 1),
                "scale {s}: left of the first cell"
            );
            assert!(
                Frame::near(f.px(x7, y0), GROUND, 1),
                "scale {s}: right of the last cell"
            );
        }
    }

    /// PT scenario: (new, no Prism Terminal e2e counterpart).
    #[test]
    fn a_pointer_over_a_link_changes_the_cursor_and_underlines_it() {
        let w = Wx::new(1.0);
        w.feed("see https://example.com/x now");
        w.settle();
        w.to(w.cell_at(1, 0, 0.5));
        w.pump();
        assert!(format!("{:?}", w.h.comp.get_grid_cursor()).contains("Text"));
        let (_, _, _, ch) = w.cell_rect(8, 0);
        let faint = w.frame();
        let idle = w.cell_px(&faint, 8, 0, 1, ch - 1);
        assert!(
            idle != LINK && !Frame::near(idle, GROUND, 2),
            "faint underline: {idle:?}"
        );
        w.to(w.cell_at(8, 0, 0.5));
        w.pump();
        assert!(format!("{:?}", w.h.comp.get_grid_cursor()).contains("Pointer"));
        let hot = w.frame();
        for col in 4..25 {
            assert_eq!(
                w.cell_px(&hot, col, 0, 1, ch - 1),
                LINK,
                "cell {col}: the underline is full ink"
            );
        }
        w.to(w.cell_at(1, 0, 0.5));
        w.pump();
        assert!(format!("{:?}", w.h.comp.get_grid_cursor()).contains("Text"));
    }

    impl Wx {
        /// The window moves to a monitor of another scaling: the same logical window (1000 x 604 css px of
        /// grid), a new scale factor, so a new device size. What the real window's `changed` handlers do:
        /// the grid host takes the size and the scale, and the controller the cell counts it gives.
        fn move_grid_to_scale(&self, scale: f32) {
            let (w, h) = (
                (1000.0 * scale).round() as u32,
                (604.0 * scale).round() as u32,
            );
            self.host.borrow_mut().resize(w, h, scale);
            let _ = self.host.borrow_mut().render();
            let (cols, rows) = self.host.borrow().dims();
            self.ctl.borrow_mut().on_grid_dims(cols, rows);
            self.pump();
        }

        /// A pixel of the grid host's own image (no window around it).
        fn grid_px(&self, x: u32, y: u32) -> [u8; 4] {
            self.host.borrow_mut().mark_dirty();
            self.host
                .borrow_mut()
                .render_rgba()
                .expect("a grid image")
                .pixel(x, y)
        }

        /// The five selected cells `c..g` of row 1 tile exactly: the corners are the selection blend, the
        /// pixels just outside are not.
        fn assert_tiles(&self, label: &str) {
            let m = self.metrics();
            let at = |col: u32, row: u32| (m.padding + col * m.cell_w, m.padding + row * m.cell_h);
            let (x0, y0) = at(2, 1);
            let (x7, _) = at(7, 1);
            assert_eq!(
                self.grid_px(x0, y0),
                SELECTION,
                "{label}: first cell corner"
            );
            assert_eq!(
                self.grid_px(x7 - 1, y0 + m.cell_h - 1),
                SELECTION,
                "{label}: last cell corner"
            );
            assert!(
                Frame::near(self.grid_px(x0 - 1, y0), GROUND, 1),
                "{label}: left of the highlight"
            );
            assert!(
                Frame::near(self.grid_px(x7, y0), GROUND, 1),
                "{label}: right of the highlight"
            );
        }
    }

    /// The window moves to a monitor of another scaling and back. The selection stands whatever the
    /// new column count is (owner decision O23, M5 plan D2, closed in M10 Task 19, register row
    /// DIFF-10: the anchors keep their rows and clamp their columns, as in xterm), and its highlight
    /// tiles the same cells at every scale. This test once expected another column count to clear
    /// the selection, which was alacritty's rule until Task 19 replaced it; the assertion follows
    /// the decision, it was not loosened. After the round trip a new selection works at the first
    /// scale.
    #[test]
    fn moving_between_monitors_keeps_the_cell_math() {
        let w = Wx::new(1.0);
        w.feed("\r\nabcdefghij");
        w.drag(1, 2, 7);
        assert_eq!(w.text(), "cdefg");
        w.assert_tiles("1.0");
        let cols = w.cols();
        let mut other_cols = 0;
        for s in &SCALES[1..] {
            w.move_grid_to_scale(*s);
            if w.cols() != cols {
                other_cols += 1;
            }
            assert!(w.cols() >= 7, "scale {s}: the selected cells still fit");
            assert_eq!(
                w.text(),
                "cdefg",
                "scale {s}: the selection stands, whatever the column count"
            );
            w.assert_tiles(&format!("scale {s}"));
            w.move_grid_to_scale(1.0);
            // Past the double-click time, so the next press is a first click.
            w.step(1000);
            w.drag(1, 2, 7);
            assert_eq!(
                w.text(),
                "cdefg",
                "scale {s}: a new selection works after the round trip"
            );
            w.assert_tiles(&format!("1.0 after {s}"));
        }
        assert!(
            other_cols >= 1,
            "at least one scale changes the column count, or this proves nothing about O23"
        );
    }

    /// Remote sessions PR 3: a remote tab with a fake link, in front. The host's output is drawn in the grid, and what
    /// is typed there reaches the link as keys and text, never the local shell (rule 279).
    #[test]
    fn a_remote_tab_shows_the_hosts_output_and_takes_typing() {
        let w = Wx::new(1.0);
        let before = w.written();
        let id = w
            .ctl
            .borrow_mut()
            .open_remote("mac", "/Users/max/proj", None, true);
        w.pump_until("the remote pty", |w| !w.remote.made().is_empty());
        let io = w.remote.made()[0].1.clone();
        let front = || w.slot.borrow().clone().expect("a tab in front");
        w.pump_until("the remote tab in front", |w| {
            w.ctl.borrow().model().active().map(|t| t.id.clone()) == Some(id.clone())
                && w.slot.borrow().as_ref().is_some_and(|h| h.id() == id)
        });
        assert!(w.ctl.borrow().model().remote_of(&id).is_some());
        io.push_output(b"hello from the host\r\n");
        w.pump_until("the host's text", |_| {
            front()
                .screen_tail(5)
                .join("\n")
                .contains("hello from the host")
        });
        let f = w.frame();
        let (x, y, cw, ch) = w.cell_rect(0, 0);
        assert!(
            f.count_where(x, y, x + 5 * cw, y + ch, |p| p != GROUND) > 0,
            "the host's text is drawn"
        );
        w.key_front(KeyEvent::new("l", "KeyL").text("l"));
        w.key_front(KeyEvent::new("s", "KeyS").text("s"));
        w.key_front(KeyEvent::new("Enter", "Enter"));
        let mut typed = Vec::new();
        let t = Instant::now();
        while typed.len() < 3 && t.elapsed() < Duration::from_secs(5) {
            typed.extend(io.take_outgoing(Duration::from_millis(20)).intents);
            w.pump();
        }
        use flare_term::handle::RemoteIntent;
        assert_eq!(
            typed,
            vec![
                RemoteIntent::Text("l".into()),
                RemoteIntent::Text("s".into()),
                RemoteIntent::Key(KeyEvent::new("Enter", "Enter")),
            ]
        );
        assert_eq!(w.quiet(), before, "nothing reached the local shell");
    }

    /// Rule 1317: on a remote tab whose host program asked for mouse reports (here set as a snapshot's mouse mode
    /// sets it), a click is a press and a release for the link, at the cell clicked; before that it is a local
    /// selection click and nothing reaches the link.
    #[test]
    fn a_click_on_a_remote_tab_in_mouse_mode_reaches_the_link_as_mouse_intents() {
        use flare_term::handle::{RemoteIntent, RemoteMouse, RemoteMouseAct};
        use flare_term::mouse_report::{MouseButton, MouseMods};
        let w = Wx::new(1.0);
        let before = w.written();
        let id = w
            .ctl
            .borrow_mut()
            .open_remote("mac", "/Users/max/proj", None, true);
        w.pump_until("the remote pty", |w| !w.remote.made().is_empty());
        let io = w.remote.made()[0].1.clone();
        let front = || w.slot.borrow().clone().expect("a tab in front");
        w.pump_until("the remote tab in front", |w| {
            w.slot.borrow().as_ref().is_some_and(|h| h.id() == id)
        });
        io.push_output(b"Which one?\r\n  1. Red\r\n  2. Blue\r\n");
        w.pump_until("the menu", |_| {
            front().screen_tail(5).join("\n").contains("2. Blue")
        });
        let at = w.cell_center_css(3, 1);
        w.down(at, PointerEventButton::Left);
        w.up(at, PointerEventButton::Left);
        w.pump();
        assert!(
            io.take_outgoing(Duration::from_millis(30))
                .intents
                .is_empty(),
            "no mouse mode: a local click"
        );
        io.push_output(&flare_term::remote_pty::mouse_mode_bytes("click", true).unwrap());
        w.pump_until("the mouse mode", |_| front().mode().sgr_mouse);
        w.step(1000);
        w.down(at, PointerEventButton::Left);
        w.up(at, PointerEventButton::Left);
        let mut typed = Vec::new();
        let t = Instant::now();
        while typed.len() < 2 && t.elapsed() < Duration::from_secs(5) {
            typed.extend(io.take_outgoing(Duration::from_millis(20)).intents);
            w.pump();
        }
        let click = |act| {
            RemoteIntent::Mouse(RemoteMouse {
                act,
                button: Some(MouseButton::Left),
                col: 3,
                row: 1,
                mods: MouseMods::default(),
            })
        };
        assert_eq!(
            typed,
            vec![click(RemoteMouseAct::Press), click(RemoteMouseAct::Release)]
        );
        assert_eq!(w.quiet(), before, "nothing reached the local shell");
    }

    /// A remote tab in front, its link the test's: the tab's id and its live state (where its errands wait).
    fn remote_in_front(w: &Wx) -> (String, flare_term::remote_pty::RemoteLive) {
        let id = w
            .ctl
            .borrow_mut()
            .open_remote("mac", "/Users/max/proj", None, true);
        w.pump_until("the remote pty", |w| !w.remote.made().is_empty());
        w.pump_until("the remote tab in front", |w| {
            w.slot.borrow().as_ref().is_some_and(|h| h.id() == id)
        });
        // The link is made a moment before its session is kept, and what is typed in between goes nowhere.
        w.pump_until("the remote session", |w| w.sessions.is_remote(&id));
        let live = w
            .ctl
            .borrow()
            .model()
            .remote_live(&id)
            .cloned()
            .expect("a remote tab's live state");
        (id, live)
    }

    /// Waits for the errands the window hands the remote tab's link.
    fn errands_of(
        w: &Wx,
        live: &flare_term::remote_pty::RemoteLive,
    ) -> Vec<flare_term::remote_pty::Errand> {
        let t = Instant::now();
        loop {
            let got = live.take_errands();
            if !got.is_empty() || t.elapsed() > Duration::from_secs(5) {
                return got;
            }
            w.step(100);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Remote sessions PR 6 (rule 303): a click on a file link in a remote tab is never resolved here. The tab's link
    /// is asked for the host's file by every spelling; the copy it brings back is kept in this run's temp folder and
    /// shown in the side panel; nothing of this machine is opened and nothing is typed.
    #[test]
    fn a_remote_file_link_is_fetched_by_the_link_and_shown_from_a_copy_in_the_panel() {
        use flare_term::remote_pty::{Errand, Fetched};
        let w = Wx::new(1.0);
        let before = w.written();
        let (id, live) = remote_in_front(&w);
        w.ctl
            .borrow_mut()
            .on_msg(UiMsg::Term(crate::appctl::TermMsgBox(
                crate::term_ui::TermMsg::RemoteLink {
                    tab: id.clone(),
                    texts: vec!["notes.md".into(), "no tes.md".into()],
                    line: Some(2),
                },
            )));
        let mut errands = errands_of(&w, &live);
        assert_eq!(errands.len(), 1, "one fetch for the click");
        let Errand::Fetch { texts, done } = errands.remove(0) else {
            panic!("a fetch");
        };
        assert_eq!(texts, ["notes.md", "no tes.md"]);
        done(Ok(Fetched {
            name: "notes.md".into(),
            data: b"line one\nline two\n".to_vec(),
        }));
        w.pump_until("the copy in the panel", |w| {
            w.ctl.borrow().panel_snap(&id).is_some_and(|s| s.open)
        });
        let snap = w.ctl.borrow().panel_snap(&id).expect("a panel");
        let path = snap.path.clone().expect("the panel shows a file");
        assert!(path.ends_with("notes.md"), "{path}");
        assert!(
            path.contains("flare-remote-copies"),
            "the panel shows this machine's copy, never a host path: {path}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"line one\nline two\n"); // sync-ok: test code only
        assert!(w.openers.records().is_empty(), "nothing was opened here");
        assert_eq!(w.quiet(), before, "nothing reached the local shell");
        // This run's copies are in the real temp folder: the test takes its own away.
        if let Some(run) = std::path::Path::new(&path)
            .parent()
            .and_then(|t| t.parent())
        {
            let _ = std::fs::remove_dir_all(run); // sync-ok: test code only
        }
    }

    /// Rule 303: a link the host has no file for is said in the panel as a local one is; a refusal is said too.
    #[test]
    fn a_remote_file_link_the_host_does_not_have_is_said_in_the_panel() {
        use flare_term::remote_pty::{Errand, ErrandFail};
        let w = Wx::new(1.0);
        let (id, live) = remote_in_front(&w);
        w.ctl
            .borrow_mut()
            .on_msg(UiMsg::Term(crate::appctl::TermMsgBox(
                crate::term_ui::TermMsg::RemoteLink {
                    tab: id.clone(),
                    texts: vec!["gone.md".into()],
                    line: None,
                },
            )));
        let Some(Errand::Fetch { done, .. }) = errands_of(&w, &live).into_iter().next() else {
            panic!("a fetch");
        };
        done(Err(ErrandFail::NoSuchFile));
        w.pump_until("the note", |w| {
            w.ctl.borrow().panel_snap(&id).is_some_and(|s| s.open)
        });
        assert!(w.openers.records().is_empty());
    }

    /// Rule 304: a file dropped on a remote tab is read here and handed to the tab's link, which copies it to the host
    /// and pastes the host's path; this machine's path is never typed anywhere.
    #[test]
    fn a_file_dropped_on_a_remote_tab_goes_to_its_link_and_is_never_typed_here() {
        use flare_term::remote_pty::{Errand, Upload};
        let w = Wx::new(1.0);
        let before = w.written();
        let (_id, live) = remote_in_front(&w);
        let file = w.dir.path().join("a b.txt");
        std::fs::write(&file, b"dropped").unwrap(); // sync-ok: test code only
        w.ctl.borrow_mut().on_dropped_path(file, (500.0, 300.0));
        let mut errands = errands_of(&w, &live);
        assert_eq!(errands.len(), 1, "one copy for the drop");
        let Errand::Put { files, done, .. } = errands.remove(0) else {
            panic!("a put");
        };
        assert_eq!(
            files,
            vec![Upload {
                name: "a b.txt".into(),
                data: b"dropped".to_vec(),
                exec: false,
            }]
        );
        done(Ok(vec!["/tmp/flare-remote/x/t1/a b.txt".into()]));
        // Nothing of this machine's path reached the pty's typing (the link pastes the host's), nor the local shell.
        let typed = w.remote.made()[0]
            .1
            .take_outgoing(Duration::from_millis(50));
        assert!(typed.intents.is_empty(), "{:?}", typed.intents);
        assert_eq!(w.quiet(), before);
    }

    /// Rule 304: an image pasted on a remote tab goes to the host as a PNG (the host's Claude cannot read this
    /// machine's clipboard); no image key is sent.
    #[test]
    fn an_image_pasted_on_a_remote_tab_goes_to_the_host_as_a_png() {
        use flare_term::remote_pty::Errand;
        let w = Wx::new(1.0);
        let (_id, live) = remote_in_front(&w);
        w.clip.set_image_png_b64("iVBORw0KGgo=").unwrap();
        w.key_front(ctrl("v", "KeyV"));
        let mut errands = errands_of(&w, &live);
        assert_eq!(errands.len(), 1, "one copy for the paste");
        let Errand::Put { files, .. } = errands.remove(0) else {
            panic!("a put");
        };
        assert_eq!(files.len(), 1);
        assert!(files[0].name.starts_with("pasted-image-") && files[0].name.ends_with(".png"));
        assert_eq!(files[0].data, b"\x89PNG\r\n\x1a\n");
        let typed = w.remote.made()[0]
            .1
            .take_outgoing(Duration::from_millis(50));
        assert!(
            typed.intents.is_empty(),
            "no image key: {:?}",
            typed.intents
        );
    }

    /// Remote sessions PR 5 (rule 299): the agent's `open.remote` leaves the tab in front where it is, so what the person
    /// types there never lands in the new remote session; the new tab is there behind it, its link started.
    #[test]
    fn an_agents_remote_open_stays_behind_the_tab_in_front() {
        let w = Wx::new(1.0);
        let was = w.ctl.borrow().model().active().map(|t| t.id.clone());
        assert!(was.is_some(), "a tab in front");
        let id = w
            .ctl
            .borrow_mut()
            .open_remote("mac", "/Users/max/proj", None, false);
        w.pump_until("the remote pty", |w| !w.remote.made().is_empty());
        assert_eq!(w.ctl.borrow().model().active().map(|t| t.id.clone()), was);
        assert!(w.ctl.borrow().model().remote_of(&id).is_some());
        w.key_front(KeyEvent::new("x", "KeyX").text("x"));
        w.pump();
        let io = w.remote.made()[0].1.clone();
        assert!(
            io.take_outgoing(Duration::from_millis(50))
                .intents
                .is_empty(),
            "nothing typed in front reached the remote session"
        );
    }

    fn mac_mini() -> crate::machines::Machine {
        crate::machines::Machine {
            id: "mac".into(),
            name: "Mac Mini".into(),
            kind: Some(flare_tabs::tabs::Os::Mac),
            ssh: "mini".into(),
            user: None,
            flare: "flare".into(),
            ..Default::default()
        }
    }

    /// The index of the open menu's row with these words.
    fn menu_row(w: &Wx, label: &str) -> Option<usize> {
        let rows = w.h.comp.get_menu_rows();
        (0..rows.row_count()).find(|&i| rows.row_data(i).is_some_and(|r| r.label == label))
    }

    /// A host's folders in memory for the folder window (rule 1282): each path's names, the home when no path is
    /// asked, and every folder asked for in order. A path not listed is a host that does not answer. It has no places
    /// and no sessions.
    #[derive(Default)]
    struct FakeHost {
        /// It does not answer now.
        off: std::sync::atomic::AtomicBool,
        home: String,
        folders: std::collections::HashMap<String, Vec<(&'static str, bool)>>,
        asks: std::sync::Mutex<Vec<(String, Option<String>)>>,
    }

    impl FakeHost {
        fn answer(
            &self,
            machine: &str,
            method: Method,
            params: &serde_json::Value,
        ) -> Result<serde_json::Value, crate::remote_link::LinkError> {
            if self.off.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(crate::remote_link::LinkError::Down(
                    "the link ended; ssh said: ssh: connect to host mini port 22: Connection refused"
                        .into(),
                ));
            }
            match method {
                Method::RemotePlaces => return Ok(serde_json::json!({"places": []})),
                Method::RemoteSessions => {
                    return Ok(serde_json::json!(
                        {"sessions": [], "more": false, "cut": false, "late": false}
                    ));
                }
                _ => {}
            }
            let path = params["path"].as_str();
            self.asks
                .lock()
                .unwrap()
                .push((machine.to_string(), path.map(str::to_string)));
            let at = path.unwrap_or(&self.home).to_string();
            match self.folders.get(&at) {
                Some(names) => Ok(serde_json::json!({
                    "path": at,
                    "entries": names
                        .iter()
                        .map(|(n, d)| serde_json::json!({"name": n, "dir": d}))
                        .collect::<Vec<_>>(),
                    "truncated": false,
                })),
                None => Err(crate::remote_link::LinkError::Down(
                    "the link ended; ssh said: ssh: connect to host mini port 22: Connection refused"
                        .into(),
                )),
            }
        }

        fn asked(&self) -> Vec<Option<String>> {
            self.asks
                .lock()
                .unwrap()
                .iter()
                .map(|a| a.1.clone())
                .collect()
        }
    }

    /// The window's linked computers answer from `host`.
    fn link_to(w: &Wx, host: Arc<FakeHost>) -> Arc<FakeHost> {
        let to = host.clone();
        let told =
            crate::sessions_scene::Told(Arc::new(move |m, method, p| to.answer(m, method, p)));
        w.ctl.borrow_mut().set_far_links(Arc::new(told));
        host
    }

    /// A Mac's home and two folders under it, linked to the window.
    fn mac_host(w: &Wx) -> Arc<FakeHost> {
        let mut l = FakeHost {
            home: "/Users/max".into(),
            ..FakeHost::default()
        };
        l.folders.insert(
            "/Users/max".into(),
            vec![("Desktop", true), ("proj", true), (".zshrc", false)],
        );
        l.folders
            .insert("/Users/max/proj".into(), vec![("src", true)]);
        link_to(w, Arc::new(l))
    }

    /// Waits until the folder window has its answer.
    fn listed(w: &Wx) {
        w.pump_until("the folder list", |w| {
            w.h.comp.get_rfolder_open() && !w.h.comp.get_rfolder_loading()
        });
    }

    /// Remote sessions PR 7 (owner pick): the + menu has one row per linked machine, its logo and its name. Rule 1282
    /// (Max's pick of mockup B, 2026-11-17): its pick opens the folder window at the host's home, and New tab here opens a
    /// shell tab on that machine in that folder; the tab wears the machine's logo and name.
    #[test]
    fn a_machines_row_in_the_plus_menu_opens_the_folder_window_then_a_shell_there() {
        use crate::menus_ui::{CLOUD_COMPUTER, GLYPH_LOGO_MAC, glyph_path};
        let w = Wx::new(1.0);
        w.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mac_mini()]));
        let host = mac_host(&w);
        w.h.comp
            .invoke_folder_menu(FOLDER_MENU.0, FOLDER_MENU.1, FOLDER_MENU.2);
        let i = menu_row(&w, "Mac Mini").expect("the machine's row");
        let row = w.h.comp.get_menu_rows().row_data(i).unwrap();
        assert_eq!(row.icon.as_str(), glyph_path(GLYPH_LOGO_MAC));
        assert!(
            row.logo_icon && !row.filled_icon,
            "the logo in the label's ink, not the folder colour"
        );
        assert_eq!(row.hint.as_str(), "", "nothing says it is offline");
        let head = menu_row(&w, CLOUD_COMPUTER).expect("the flyout's row");
        assert_eq!(row.parent, head as i32, "it stands in the flyout");
        assert_eq!(row.trailing_icon.as_str(), "", "no pin on a machine");
        w.h.comp.invoke_menu_picked(i as i32);
        assert!(w.h.comp.get_rfolder_open(), "the window opens at once");
        assert!(w.h.comp.get_rfolder_loading());
        assert!(w.h.comp.get_overlay_open() && w.h.comp.get_chrome_has_focus());
        assert!(w.remote.made().is_empty(), "no tab yet");
        listed(&w);
        assert_eq!(
            *host.asks.lock().unwrap(),
            [("mac".to_string(), None)],
            "the home is asked with no path"
        );
        assert_eq!(
            w.h.comp.get_rfolder_title().as_str(),
            "Choose a folder on Mac Mini"
        );
        assert_eq!(w.h.comp.get_rfolder_path().as_str(), "/Users/max");
        w.h.comp.invoke_rfolder_open_here();
        assert!(!w.h.comp.get_rfolder_open());
        w.pump_until("the remote pty", |w| !w.remote.made().is_empty());
        let spec = w.remote.made()[0].0.remote.clone().expect("a remote spec");
        assert_eq!(spec.machine, "mac");
        assert_eq!(spec.folder, "/Users/max");
        let id = w
            .ctl
            .borrow()
            .model()
            .active()
            .map(|t| t.id.clone())
            .unwrap();
        let tag = w.ctl.borrow().model().remote_of(&id).cloned().unwrap();
        assert_eq!(tag.name, "Mac Mini");
        assert_eq!(tag.kind, Some(flare_tabs::tabs::Os::Mac));
        w.pump();
        let rows = w.h.comp.get_tab_rows();
        let r = (0..rows.row_count())
            .filter_map(|i| rows.row_data(i))
            .find(|r| r.id == id.as_str())
            .unwrap();
        assert_eq!(r.machine, 1, "the Apple logo on the tab");
        assert!(r.tip.starts_with("Mac Mini: "), "{}", r.tip);
        assert!(
            (0..rows.row_count())
                .filter_map(|i| rows.row_data(i))
                .filter(|r| r.id != id.as_str())
                .all(|r| r.machine == 0),
            "a local tab wears no logo"
        );
    }

    /// The same pick with the keys alone, as fast as they can come (no frame between two of them): Down, Right into
    /// "Cloud computer", Enter (rule 1724).
    #[test]
    fn the_keys_pick_a_machine_in_the_folder_menu() {
        use slint::platform::Key;
        let w = Wx::new(1.0);
        w.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mac_mini()]));
        let _host = mac_host(&w);
        // The arrow at the right end of the New tab button.
        let foot = w.h.comp.window().size().height as f32;
        let (x, y) = (w.h.comp.get_sidebar_width() - 28.0, foot - 25.0);
        w.h.click(x, y);
        assert!(w.h.comp.get_menu_open(), "a click on the arrow opens it");
        let _ = w.h.render();
        for k in [Key::DownArrow, Key::RightArrow, Key::Return] {
            w.h.key_text(&char::from(k).to_string());
        }
        assert!(w.h.comp.get_rfolder_open(), "the folder window is up");
        assert_eq!(
            w.h.comp.get_rfolder_title().as_str(),
            "Choose a folder on Mac Mini"
        );
    }

    /// Rule 1724 over a terminal: the controller gives an open menu the keys that walk it, so none is typed into the
    /// shell; another key goes on as without a menu, and with the menu closed the arrows are the shell's again.
    #[test]
    fn the_keys_of_an_open_menu_never_reach_the_shell() {
        let w = Wx::new(1.0);
        let key = |k: &str| w.ctl.borrow_mut().on_key(&KeyEvent::new(k, k));
        let before = key("ArrowDown");
        assert_ne!(before, KeyOutcome::Slint);
        w.h.comp
            .invoke_folder_menu(FOLDER_MENU.0, FOLDER_MENU.1, FOLDER_MENU.2);
        for k in [
            "ArrowDown",
            "ArrowUp",
            "ArrowRight",
            "ArrowLeft",
            "Enter",
            " ",
        ] {
            assert_eq!(key(k), KeyOutcome::Slint, "{k}");
        }
        assert_eq!(key("F5"), before, "not a key of the menu");
        assert_eq!(key("Escape"), KeyOutcome::Consumed);
        assert!(!w.h.comp.get_menu_open());
        assert_eq!(key("ArrowDown"), before);
    }

    /// The crumbs the folder window shows.
    fn crumb_labels(w: &Wx) -> Vec<String> {
        let c = w.h.comp.get_rfolder_crumbs();
        (0..c.row_count())
            .filter_map(|i| c.row_data(i))
            .map(|c| c.label.to_string())
            .collect()
    }

    fn folder_names(w: &Wx) -> Vec<String> {
        let rows = w.h.comp.get_rfolder_rows();
        rows.iter().map(|r| r.to_string()).collect()
    }

    /// Rule 1282: Ctrl+Shift+R's machine row opens the same window. It lists folders only; one click goes into one and
    /// the crumbs follow; the arrow goes up and marks the folder it came from; New tab here opens the remote tab in the
    /// folder shown, which joins the remote recents with its machine (rule 1213).
    #[test]
    fn the_folder_window_enters_goes_up_and_opens_the_tab_in_the_folder() {
        use flare_settings::recent_roots::remote_roots;
        let w = Wx::new(1.0);
        w.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mac_mini()]));
        let host = mac_host(&w);
        w.ctl.borrow_mut().open_machine_menu();
        let i = menu_row(&w, "Mac Mini").expect("the machine's row");
        w.h.comp.invoke_menu_picked(i as i32);
        listed(&w);
        assert_eq!(folder_names(&w), ["Desktop", "proj"], "a file is no row");
        // The host names no places, so they come from the list of its home: the path starts there.
        w.pump_until("the places", |w| crumb_labels(w) == ["Home"]);
        w.h.comp.invoke_rfolder_enter(1);
        assert!(w.h.comp.get_rfolder_loading());
        listed(&w);
        assert_eq!(crumb_labels(&w), ["Home", "proj"]);
        assert_eq!(w.h.comp.get_rfolder_path().as_str(), "/Users/max/proj");
        assert!(w.h.comp.get_rfolder_can_up());
        assert_eq!(w.h.comp.get_rfolder_at(), -1);
        w.h.comp.invoke_rfolder_up();
        listed(&w);
        assert_eq!(w.h.comp.get_rfolder_path().as_str(), "/Users/max");
        assert_eq!(w.h.comp.get_rfolder_at(), 1, "the folder it came from");
        assert_eq!(
            host.asked(),
            [
                None,
                Some("/Users/max/proj".to_string()),
                Some("/Users/max".to_string())
            ]
        );
        // Enter goes into the marked one.
        w.h.comp.invoke_rfolder_key(4);
        listed(&w);
        w.h.comp.invoke_rfolder_open_here();
        w.pump_until("the remote pty", |w| !w.remote.made().is_empty());
        let spec = w.remote.made()[0].0.remote.clone().expect("a remote spec");
        assert_eq!(
            (spec.machine.as_str(), spec.folder.as_str()),
            ("mac", "/Users/max/proj")
        );
        assert!(
            remote_roots(&w.prefs)
                .iter()
                .any(|r| r.machine == "mac" && r.path == "/Users/max/proj"),
            "the folder joins the remote recents"
        );
        assert!(!w.h.comp.get_rfolder_open());
    }

    /// Rule 1299: with the real pointer in the window, one click goes into the folder under it. The second press of a
    /// double-click goes nowhere: it would go into the row that stands there in the new folder.
    #[test]
    fn in_the_window_one_click_goes_in_and_a_double_click_goes_no_further() {
        const NAMES: [&str; 20] = [
            "Applications",
            "Desktop",
            "Documents",
            "Downloads",
            "Library",
            "Movies",
            "Music",
            "Pictures",
            "Public",
            "a1",
            "a2",
            "a3",
            "a4",
            "a5",
            "a6",
            "a7",
            "a8",
            "a9",
            "b1",
            "b2",
        ];
        let w = Wx::new(1.0);
        w.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mac_mini()]));
        let mut l = FakeHost {
            home: "/Users/max".into(),
            ..FakeHost::default()
        };
        // Every folder has the same folders in it, so a second step would show.
        for at in ["/Users/max", "/Users/max/a3", "/Users/max/a3/a3"] {
            l.folders
                .insert(at.into(), NAMES.iter().map(|n| (*n, true)).collect());
        }
        let host = link_to(&w, Arc::new(l));
        w.h.comp
            .invoke_folder_menu(FOLDER_MENU.0, FOLDER_MENU.1, FOLDER_MENU.2);
        let i = menu_row(&w, "Mac Mini").unwrap();
        w.h.comp.invoke_menu_picked(i as i32);
        listed(&w);
        w.run(100);
        let (lx, ly, lw) = (
            w.h.comp.get_rfolder_list_x(),
            w.h.comp.get_rfolder_list_y(),
            w.h.comp.get_rfolder_list_w(),
        );
        let x = lx + lw / 2.0;
        w.h.wheel(x, ly + 60.0, 0.0, -84.0);
        w.run(400);
        let scrolled = w.h.comp.get_rfolder_scrolled();
        assert!(scrolled < -1.0, "the list scrolled: {scrolled}");
        let y = ly + scrolled + 11.5 * 40.0;
        let once = [None, Some("/Users/max/a3".to_string())];
        w.h.click(x, y);
        w.h.advance(40);
        w.h.click(x, y);
        listed(&w);
        w.h.click(x, y);
        w.run(100);
        assert_eq!(host.asked(), once, "a double-click goes in once");
        assert_eq!(crumb_labels(&w), ["Home", "a3"]);
        assert_eq!(w.h.comp.get_rfolder_scrolled(), 0.0, "the new folder's top");
        // Later a click goes on.
        w.run(600);
        w.h.click(x, ly + 11.5 * 40.0);
        listed(&w);
        assert_eq!(w.h.comp.get_rfolder_path().as_str(), "/Users/max/a3/a3");
        assert_eq!(host.asked().len(), 3);
    }

    /// Rule 1282: a machine that does not answer is named in the window with what to check, and nothing
    /// opens; Escape closes it, and an answer that comes after is never taken.
    #[test]
    fn a_machine_that_does_not_answer_is_one_line_and_a_late_answer_is_dropped() {
        let w = Wx::new(1.0);
        w.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mac_mini()]));
        let host = mac_host(&w);
        let off = |now| host.off.store(now, std::sync::atomic::Ordering::SeqCst);
        off(true);
        w.h.comp
            .invoke_folder_menu(FOLDER_MENU.0, FOLDER_MENU.1, FOLDER_MENU.2);
        let i = menu_row(&w, "Mac Mini").unwrap();
        w.h.comp.invoke_menu_picked(i as i32);
        listed(&w);
        // Rule 1373: it says what to check.
        assert!(
            w.h.comp
                .get_rfolder_error_line()
                .starts_with("Check that it is on")
        );
        assert_eq!(
            w.h.comp.get_rfolder_error().as_str(),
            "Mac Mini does not answer"
        );
        assert_eq!(w.h.comp.get_rfolder_rows().row_count(), 0);
        // Try again: the machine is back, and the same folder (its home) lists.
        off(false);
        w.h.comp.invoke_rfolder_retry();
        assert!(w.h.comp.get_rfolder_loading());
        assert_eq!(w.h.comp.get_rfolder_error().as_str(), "");
        listed(&w);
        assert_eq!(w.h.comp.get_rfolder_rows().row_count(), 2);
        assert_eq!(w.h.comp.get_rfolder_path().as_str(), "/Users/max");
        w.h.comp.invoke_rfolder_cancel();
        assert!(!w.h.comp.get_rfolder_open());
        // Opened again and cancelled before its answer: the answer finds no window.
        mac_host(&w);
        w.h.comp
            .invoke_folder_menu(FOLDER_MENU.0, FOLDER_MENU.1, FOLDER_MENU.2);
        let i = menu_row(&w, "Mac Mini").unwrap();
        w.h.comp.invoke_menu_picked(i as i32);
        w.h.comp.invoke_rfolder_cancel();
        w.run(200);
        assert!(!w.h.comp.get_rfolder_open());
        assert!(w.remote.made().is_empty(), "nothing opened");
        assert_eq!(w.ctl.borrow().rfolder_state()["open"], false);
    }

    /// Rule 1373: a link that never answers never leaves the window on loading: after the time limit it says the
    /// machine cannot be reached, with Try again, and nothing opens.
    #[test]
    fn a_link_that_never_answers_ends_in_the_no_answer_line_not_loading_forever() {
        let w = Wx::new(1.0);
        w.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mac_mini()]));
        // Its first two links hang; it is back after them.
        let (hang, back) = (std::sync::atomic::AtomicBool::new(true), mac_host(&w));
        let hang = Arc::new(hang);
        let hangs = hang.clone();
        let hung = crate::sessions_scene::Told(Arc::new(move |m, method, p| {
            if hangs.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_secs(1)); // sync-ok: a test's link that hangs
                return Err(crate::remote_link::LinkError::Down("late".into()));
            }
            back.answer(m, method, p)
        }));
        w.ctl.borrow_mut().set_far_links(Arc::new(hung));
        w.ctl
            .borrow_mut()
            .set_far_limit(std::time::Duration::from_millis(100));
        w.h.comp
            .invoke_folder_menu(FOLDER_MENU.0, FOLDER_MENU.1, FOLDER_MENU.2);
        let i = menu_row(&w, "Mac Mini").unwrap();
        w.h.comp.invoke_menu_picked(i as i32);
        assert!(w.h.comp.get_rfolder_loading());
        listed(&w);
        assert_eq!(
            w.h.comp.get_rfolder_error().as_str(),
            "Mac Mini does not answer"
        );
        assert_eq!(w.ctl.borrow().rfolder_state()["loading"], false);
        // Try again with the machine back: once a link that hung has ended there is room for a new one.
        hang.store(false, std::sync::atomic::Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(1100)); // sync-ok: a test waits for the hung links
        w.h.comp.invoke_rfolder_retry();
        listed(&w);
        assert_eq!(w.h.comp.get_rfolder_rows().row_count(), 2);
        w.h.comp.invoke_rfolder_cancel();
        assert!(w.remote.made().is_empty(), "nothing opened");
    }

    /// Rule 1282: while the window is up, a key is its own (Escape, Enter, the arrows), never the shell's.
    #[test]
    fn the_folder_window_has_the_keys_while_it_is_up() {
        let w = Wx::new(1.0);
        w.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mac_mini()]));
        mac_host(&w);
        w.h.comp
            .invoke_folder_menu(FOLDER_MENU.0, FOLDER_MENU.1, FOLDER_MENU.2);
        let i = menu_row(&w, "Mac Mini").unwrap();
        w.h.comp.invoke_menu_picked(i as i32);
        listed(&w);
        for key in ["Escape", "Enter", "ArrowDown"] {
            let out = w.ctl.borrow_mut().on_key(&KeyEvent::new(key, key));
            assert_eq!(out, crate::appctl::KeyOutcome::Slint, "{key}");
        }
    }

    /// Steps the window's clock in 50 ms slices, with a breath of real time for the workers, until `cond`.
    fn steps_until(w: &Wx, what: &str, mut cond: impl FnMut(&Wx) -> bool) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(5) {
            w.step(50);
            if cond(w) {
                return;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        panic!("timed out waiting for {what}");
    }

    /// Rule 1213: a remote tab's `localhost` is its host's: its chip shows, and a click opens one tunnel to the tab's
    /// machine for that port and the side panel at the tunnel's port here; the tunnel is kept for the next click and
    /// closes when the chip goes. A tunnel that fails is one line in the panel.
    #[test]
    fn a_remote_tabs_preview_chip_opens_the_page_through_a_tunnel_to_its_host() {
        use crate::remote_tunnel::Tunnel;
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let w = Wx::new(1.0);
        w.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mac_mini()]));
        let asks: Arc<Mutex<Vec<(String, u16)>>> = Arc::default();
        let closed = Arc::new(AtomicUsize::new(0));
        let (a, c) = (Arc::clone(&asks), Arc::clone(&closed));
        w.ctl.borrow_mut().set_tunnel_opener(Arc::new(
            move |ask: &crate::remote_tunnel::TunnelAsk| {
                a.lock()
                    .unwrap()
                    .push((ask.machine.id.clone(), ask.host_port));
                let c = Arc::clone(&c);
                Ok(Tunnel::new(
                    50123,
                    Box::new(move || {
                        c.fetch_add(1, Ordering::SeqCst);
                    }),
                ))
            },
        ));
        let (id, _live) = remote_in_front(&w);
        let io = w.remote.made()[0].1.clone();
        io.push_output(b"  Local:   http://localhost:5173/app\r\n");
        steps_until(&w, "the chip", |w| {
            w.h.comp.get_preview_chip_label() == "localhost:5173"
        });
        w.h.comp.invoke_preview_chip_clicked();
        steps_until(&w, "the panel", |w| {
            w.ctl.borrow().panel_snap(&id).is_some_and(|s| s.open)
        });
        let snap = w.ctl.borrow().panel_snap(&id).expect("a panel");
        assert_eq!(snap.url.as_deref(), Some("http://127.0.0.1:50123/"));
        assert_eq!(*asks.lock().unwrap(), [("mac".to_string(), 5173)]);
        assert_eq!(w.ctl.borrow().remote_tunnels(), [(id.clone(), 5173, 50123)]);
        assert_eq!(w.h.comp.get_preview_chip_label(), "", "the panel shows it");
        // The screen is cleared: the chip goes, and its tunnel with it.
        io.push_output(b"\x1b[H\x1b[2J\x1b[3J");
        steps_until(&w, "the tunnel closed", |_| {
            closed.load(Ordering::SeqCst) == 1
        });
        assert!(w.ctl.borrow().remote_tunnels().is_empty());
        // A tunnel that fails is said, and no tunnel is kept; the next click asks again.
        let failed = Arc::new(AtomicUsize::new(0));
        let f = Arc::clone(&failed);
        w.ctl.borrow_mut().set_tunnel_opener(Arc::new(
            move |_: &crate::remote_tunnel::TunnelAsk| {
                f.fetch_add(1, Ordering::SeqCst);
                Err("the tunnel to Mac Mini did not open in 20 s".to_string())
            },
        ));
        io.push_output(b"  Local:   http://localhost:8080/\r\n");
        steps_until(&w, "the second chip", |w| {
            w.h.comp.get_preview_chip_label() == "localhost:8080"
        });
        w.h.comp.invoke_preview_chip_clicked();
        steps_until(&w, "the failed tunnel", |_| {
            failed.load(Ordering::SeqCst) == 1
        });
        w.run(200);
        assert!(w.ctl.borrow().remote_tunnels().is_empty());
        w.h.comp.invoke_preview_chip_clicked();
        steps_until(&w, "a second try", |_| failed.load(Ordering::SeqCst) == 2);
    }

    /// Rule 2222: with the computer's own browser the chip opens the address as printed there, and no tunnel for a port.
    #[test]
    fn with_the_computers_browser_a_preview_chip_opens_its_own_address_and_no_tunnel() {
        use crate::host_tunnels::Times;
        use crate::remote_tunnel::Tunnel;
        let w = Wx::new(1.0);
        let slot: Rc<RefCell<Option<flare_web::fake::FakeWeb>>> = Rc::default();
        {
            let keep = slot.clone();
            let mut c = w.ctl.borrow_mut();
            c.set_web_factory(Box::new(move |sink| {
                let fake = flare_web::fake::FakeWeb::new(sink);
                *keep.borrow_mut() = Some(fake.clone());
                Box::new(fake)
            }));
            c.turn_remote_browsers_on(
                Arc::new(|_| Ok(Tunnel::new(1, Box::new(|| {})))),
                None,
                Times::default(),
            );
            c.set_tunnel_opener(Arc::new(|_: &crate::remote_tunnel::TunnelAsk| {
                panic!("no tunnel for a port")
            }));
            c.on_msg(UiMsg::Machines(vec![mac_mini()]));
        }
        let (id, _live) = remote_in_front(&w);
        let io = w.remote.made()[0].1.clone();
        io.push_output(b"  Local:   http://localhost:5173/app\r\n");
        steps_until(&w, "the chip", |w| {
            w.h.comp.get_preview_chip_label() == "localhost:5173"
        });
        w.h.comp.invoke_preview_chip_clicked();
        let view = || slot.borrow().as_ref()?.view(&flare_web::Slot::panel(&id));
        steps_until(&w, "the page", |_| view().is_some());
        let view = view().unwrap();
        assert_eq!(view.url, "http://localhost:5173/");
        assert!(view.remote.is_some(), "the computer's browser");
        assert!(w.ctl.borrow().remote_tunnels().is_empty());
        assert_eq!(w.h.comp.get_preview_chip_label(), "", "the panel shows it");
    }

    /// Rule 1214: a tunnel whose ssh ended on its own (the link to the host died) is never used again. With no new
    /// output on the tab, the timer drops it: the chip shows again, and its click opens a new tunnel at a new port
    /// rather than the dead one's.
    #[test]
    fn a_remote_tabs_dead_tunnel_is_dropped_and_the_next_click_opens_a_new_one() {
        use crate::remote_tunnel::Tunnel;
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
        let w = Wx::new(1.0);
        w.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mac_mini()]));
        let alive: Arc<Mutex<Vec<Arc<AtomicBool>>>> = Arc::default();
        let next = Arc::new(AtomicU16::new(50123));
        let (a, n) = (Arc::clone(&alive), Arc::clone(&next));
        w.ctl.borrow_mut().set_tunnel_opener(Arc::new(
            move |_: &crate::remote_tunnel::TunnelAsk| {
                let up = Arc::new(AtomicBool::new(true));
                a.lock().unwrap().push(Arc::clone(&up));
                Ok(Tunnel::with_alive(
                    n.fetch_add(1, Ordering::SeqCst),
                    Box::new(|| {}),
                    Box::new(move || up.load(Ordering::SeqCst)),
                ))
            },
        ));
        let (id, _live) = remote_in_front(&w);
        let io = w.remote.made()[0].1.clone();
        io.push_output(b"  Local:   http://localhost:5173/\r\n");
        steps_until(&w, "the chip", |w| {
            w.h.comp.get_preview_chip_label() == "localhost:5173"
        });
        w.h.comp.invoke_preview_chip_clicked();
        steps_until(&w, "the panel", |w| {
            w.ctl.borrow().panel_snap(&id).is_some_and(|s| s.open)
        });
        assert_eq!(w.ctl.borrow().remote_tunnels(), [(id.clone(), 5173, 50123)]);
        assert_eq!(w.h.comp.get_preview_chip_label(), "", "the panel shows it");
        // ssh ends on its own; the tab prints nothing more.
        alive.lock().unwrap()[0].store(false, Ordering::SeqCst);
        // The timer's next ask about the tunnels, `TUNNEL_CHECK_MS` (a busy machine's slow steps never run out the
        // wait below).
        w.run(1000);
        steps_until(&w, "the chip back", |w| {
            w.h.comp.get_preview_chip_label() == "localhost:5173"
        });
        assert!(
            w.ctl.borrow().remote_tunnels().is_empty(),
            "the dead tunnel went"
        );
        w.h.comp.invoke_preview_chip_clicked();
        steps_until(&w, "a new tunnel", |w| {
            w.ctl
                .borrow()
                .panel_snap(&id)
                .is_some_and(|s| s.url.as_deref() == Some("http://127.0.0.1:50124/"))
        });
        assert_eq!(alive.lock().unwrap().len(), 2, "a second tunnel was opened");
        assert_eq!(w.ctl.borrow().remote_tunnels(), [(id.clone(), 5173, 50124)]);
    }

    /// Rule 1213: a remote tab's folder joins the remote recents with its machine (the host's home folder only once its
    /// shell names it). Rule 1357 (Max, 2026-11-21: "only recents from this pc"): the + menu never lists it; the
    /// machine's own row is second, right under "Choose a folder…".
    #[test]
    fn a_remote_tabs_folder_joins_the_remote_recents_but_not_the_plus_menu() {
        use flare_settings::recent_roots::{RemoteRoot, recent_roots, remote_roots};
        let w = Wx::new(1.0);
        w.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mac_mini()]));
        let local = recent_roots(&w.prefs);
        let home = w
            .ctl
            .borrow_mut()
            .open_remote("mac", crate::machines::HOST_HOME, None, true);
        w.ctl
            .borrow_mut()
            .open_remote("mac", "/Users/max/proj", None, false);
        w.pump();
        assert_eq!(
            remote_roots(&w.prefs),
            vec![RemoteRoot {
                machine: "mac".into(),
                path: "/Users/max/proj".into()
            }],
            "the home folder waits for its name"
        );
        assert_eq!(recent_roots(&w.prefs), local, "never a local folder");
        w.ctl.borrow_mut().remember_remote_home(&home, "/Users/max");
        w.ctl
            .borrow_mut()
            .remember_remote_home(&home, "/Users/max/later");
        assert_eq!(
            remote_roots(&w.prefs)
                .iter()
                .map(|r| r.path.as_str())
                .collect::<Vec<_>>(),
            ["/Users/max", "/Users/max/proj"],
            "the first folder named, once"
        );
        w.h.comp
            .invoke_folder_menu(FOLDER_MENU.0, FOLDER_MENU.1, FOLDER_MENU.2);
        assert_eq!(
            menu_row(&w, "Mac Mini"),
            Some(1),
            "the machine is first in the flyout of the first row"
        );
        assert!(menu_row(&w, "proj").is_none(), "no remote folder's row");
        let rows = w.h.comp.get_menu_rows();
        assert!(
            (0..rows.row_count())
                .filter_map(|i| rows.row_data(i))
                .all(|r| !r.hint.starts_with("on ")),
            "no row names a machine as its folder's"
        );
    }

    /// Rule 1192 as amended by 1305: a remote tab's menu has Close tab and no "Hide here only" (Max 2026-11-19: it left
    /// a hidden session nobody sees); Close ends the session everywhere (`remote.close`).
    #[test]
    fn a_remote_tabs_menu_has_close_and_no_hide_here_only() {
        use flare_term::remote_pty::Leaving;
        let w = Wx::new(1.0);
        let (close, _) = remote_in_front(&w);
        w.h.comp.invoke_tab_menu(close.as_str().into(), 10.0, 10.0);
        assert_eq!(menu_row(&w, "Hide here only"), None);
        // Its folder, branch and session are on the other machine: none of a local tab's own rows.
        for label in [
            flare_win::openers::REVEAL_LABEL,
            "New tab here",
            crate::menus_ui::NEW_WORKTREE,
            "Branch name",
            "Session ID",
            "Pin folder",
        ] {
            assert_eq!(menu_row(&w, label), None, "{label}");
        }
        let c = menu_row(&w, "Close tab").expect("Close tab");
        let rows = w.h.comp.get_menu_rows().row_count();
        assert_eq!(c, rows - 1, "the last row");
        w.h.comp.invoke_menu_picked(c as i32);
        w.pump();
        let io0 = w.remote.made()[0].1.clone();
        w.pump_until("the close", |_| io0.leaving().is_some());
        assert_eq!(io0.leaving(), Some(Leaving::Close));
    }

    /// Rule 1305: the opener asks before closing a remote tab whose host names an agent, even an idle one its hub never
    /// saw working or asking (the host never asks for a hidden session).
    #[test]
    fn the_opener_asks_before_closing_an_idle_remote_claude_tab() {
        let w = Wx::new(1.0);
        let (id, _) = remote_in_front(&w);
        let live = w.ctl.borrow().model().remote_live(&id).cloned().unwrap();
        live.set_status(flare_term::remote_pty::HostStatus {
            state: "idle".into(),
            agent: Some("claude".into()),
            ..flare_term::remote_pty::HostStatus::default()
        });
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        w.pump();
        assert!(!w.ctl.borrow().hub().working(&id), "never seen working");
        w.ctl.borrow_mut().request_close(&id);
        assert!(w.ctl.borrow().ask_text().is_some(), "the close asks first");
        assert!(
            w.ctl.borrow().model().remote_of(&id).is_some(),
            "still open"
        );
    }

    /// Rule 1581: a remote Claude tab's "Compact session" (rule 1720's flyout) is enabled with the host's context only
    /// when its host answers `remote.compact` (its status says `context`); an older host's tab and a Codex tab get it
    /// greyed with "Remote tab". A pick asks the
    /// host through the tab's link and types nothing here; while the host says it works, the row is greyed.
    #[test]
    fn a_remote_claude_tabs_compact_row_asks_its_host() {
        use flare_term::remote_pty::{Errand, HostStatus};
        let w = Wx::new(1.0);
        let (id, live) = remote_in_front(&w);
        let compact_row = |w: &Wx| {
            w.h.comp.invoke_tab_menu(id.as_str().into(), 10.0, 10.0);
            let rows = w.h.comp.get_menu_rows();
            (0..rows.row_count())
                .filter_map(|i| rows.row_data(i).map(|r| (i, r)))
                .find(|(_, r)| r.label == crate::claude_sessions::COMPACT_TAB)
                .map(|(i, r)| (i, r.hint.to_string(), r.disabled))
        };
        let status = |state: &str, agent: &str, compact: bool| HostStatus {
            state: state.into(),
            agent: Some(agent.into()),
            context: compact.then_some(41),
            compact,
            ..HostStatus::default()
        };
        let apply = |w: &Wx, s: HostStatus| {
            live.set_status(s);
            w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
            w.pump();
        };
        apply(&w, status("idle", "claude", false));
        let remote = crate::claude_sessions::REMOTE_TAB.to_string();
        assert_eq!(
            compact_row(&w).map(|(_, h, d)| (h, d)),
            Some((remote.clone(), true)),
            "an older host: greyed"
        );
        apply(&w, status("idle", "codex", true));
        assert_eq!(
            compact_row(&w).map(|(_, h, d)| (h, d)),
            Some((remote, true)),
            "Codex: greyed"
        );
        apply(&w, status("idle", "claude", true));
        let (i, hint, disabled) = compact_row(&w).expect("the row");
        assert_eq!((hint.as_str(), disabled), ("41%", false));
        let before = w.written();
        w.h.comp.invoke_menu_picked(i as i32);
        w.pump();
        let got = errands_of(&w, &live);
        assert_eq!(got.len(), 1);
        assert!(
            matches!(got[0], Errand::Compact { .. }),
            "the host is asked"
        );
        for e in got {
            if let Errand::Compact { done } = e {
                done(Ok("ok".into()));
            }
        }
        assert_eq!(w.written(), before, "nothing typed from this end");
        let io = w.remote.made()[0].1.clone();
        assert!(
            io.take_outgoing(Duration::from_millis(50))
                .intents
                .is_empty(),
            "nothing typed into the remote tab"
        );
        apply(&w, status("working", "claude", true));
        let (_, hint, disabled) = compact_row(&w).expect("the row");
        assert_eq!(
            (hint.as_str(), disabled),
            (crate::claude_sessions::AFTER_TURN, true)
        );
    }

    /// The tab row's agent icon (0 a shell, 1 Claude, 2 Codex).
    fn row_agent(w: &Wx, id: &str) -> i32 {
        let rows = w.h.comp.get_tab_rows();
        (0..rows.row_count())
            .filter_map(|i| rows.row_data(i))
            .find(|r| r.id == id)
            .map_or(-1, |r| r.agent)
    }

    /// Rule 1819: a remote Claude tab's context bar shows its host's percent as soon as the host says it, and the path
    /// while the host does not know it or is too old to say.
    #[test]
    fn a_remote_claude_tabs_context_bar_is_its_hosts() {
        use flare_settings::tab_line::{TabLine, set_tab_line};
        use flare_term::remote_pty::HostStatus;
        let w = Wx::new(1.0);
        set_tab_line(&w.prefs, TabLine::Context);
        w.pump();
        let (id, live) = remote_in_front(&w);
        let line = |w: &Wx| {
            let rows = w.h.comp.get_tab_rows();
            (0..rows.row_count())
                .filter_map(|i| rows.row_data(i))
                .find(|r| r.id == id)
                .map(|r| (r.line_kind, r.line_pct))
                .expect("the row")
        };
        let says = |context: Option<u8>, compact: bool| {
            live.set_status(HostStatus {
                state: "idle".into(),
                agent: Some("claude".into()),
                context,
                compact,
                ..HostStatus::default()
            });
            w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        };
        says(None, true);
        w.pump_until("the Claude icon", |w| row_agent(w, &id) == 1);
        assert_eq!(line(&w), (0, 0));
        says(Some(41), true);
        assert_eq!(line(&w), (2, 41));
        says(Some(43), true);
        assert_eq!(line(&w), (2, 43));
        says(None, false);
        assert_eq!(line(&w), (0, 0));
    }

    /// Rule 1390 (Max, 2026-11-28: "the tab icon resets to showing that its a terminal tab and not a claude or codex
    /// tab"): a remote tab wears the agent its host names, idle or not, from the first status after an attach; the
    /// agent is saved with the tab for its icon; once the host names none, the icon and the saved agent go.
    #[test]
    fn a_remote_tab_wears_its_hosts_idle_agent_and_saves_it_for_the_icon() {
        use flare_term::remote_pty::HostStatus;
        let w = Wx::new(1.0);
        let (id, live) = remote_in_front(&w);
        assert_eq!(row_agent(&w, &id), 0, "a shell before the host speaks");
        let status = |agent: Option<&str>| HostStatus {
            state: "idle".into(),
            agent: agent.map(str::to_string),
            ..HostStatus::default()
        };
        live.set_status(status(Some("claude")));
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        w.pump_until("the Claude icon", |w| row_agent(w, &id) == 1);
        let saved = w.ctl.borrow().model().saved();
        let tab = saved.tabs.iter().find(|t| t.remote.is_some()).unwrap();
        assert_eq!(tab.agent, Some(AgentKind::Claude));
        assert_eq!(tab.session, None, "the host owns the session");
        live.set_status(status(Some("codex")));
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        w.pump_until("the Codex icon", |w| row_agent(w, &id) == 2);
        live.set_status(status(None));
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        w.pump_until("the shell icon", |w| row_agent(w, &id) == 0);
        let saved = w.ctl.borrow().model().saved();
        assert_eq!(
            saved
                .tabs
                .iter()
                .find(|t| t.remote.is_some())
                .unwrap()
                .agent,
            None
        );
    }

    /// What a remote tab's link took to send, waiting for `n` intents.
    fn typed_on(io: &flare_term::remote_pty::RemoteIo, w: &Wx, n: usize) -> Vec<RemoteIntentT> {
        let mut typed = Vec::new();
        let t = Instant::now();
        while typed.len() < n && t.elapsed() < Duration::from_secs(5) {
            typed.extend(io.take_outgoing(Duration::from_millis(20)).intents);
            w.pump();
        }
        typed
    }

    type RemoteIntentT = flare_term::handle::RemoteIntent;

    /// Rule 1391 (Max, 2026-11-28: "windows shortcuts dont work like ctrl backspace, ctrl shift left arrow and so
    /// on"): on a PC, a remote tab on a Mac gets the Mac's word keys for Ctrl+Backspace and Ctrl+Left (Option+Delete
    /// and Option+Left there), a full-screen program gets the keys as they are, and Claude's prompt box deletes a word
    /// with the host's key (ESC DEL), not the PC's ^H.
    #[test]
    fn a_remote_tab_on_a_mac_gets_the_macs_word_keys_from_a_pc() {
        use RemoteIntentT as I;
        let w = Wx::new(1.0);
        w.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![mac_mini()]));
        let (id, _) = remote_in_front(&w);
        assert_eq!(
            w.ctl.borrow().front_host_os(),
            Some(flare_tabs::tabs::Os::Mac)
        );
        let io = w.remote.made()[0].1.clone();
        let ctrl_key = |k: &str| KeyEvent::new(k, k).ctrl();
        w.key_front(ctrl_key("Backspace"));
        w.key_front(ctrl_key("ArrowLeft"));
        w.key_front(ctrl_key("ArrowRight"));
        w.key_front(ctrl_key("Delete"));
        let got = typed_on(&io, &w, 4);
        assert_eq!(
            got,
            vec![
                I::Key(KeyEvent::new("Backspace", "Backspace").alt()),
                I::Key(KeyEvent::new("b", "").alt().text("b")),
                I::Key(KeyEvent::new("f", "").alt().text("f")),
                I::Key(KeyEvent::new("d", "").alt().text("d")),
            ]
        );
        // A full-screen program has the screen: the key goes as it is.
        let front = w.slot.borrow().clone().unwrap();
        io.push_output(b"\x1b[?1049h");
        w.pump_until("the alternate screen", |_| front.mode().alt_screen);
        w.key_front(ctrl_key("ArrowLeft"));
        assert_eq!(
            typed_on(&io, &w, 1),
            vec![I::Key(KeyEvent::new("ArrowLeft", "ArrowLeft").ctrl())]
        );
        io.push_output(b"\x1b[?1049l");
        w.pump_until("the main screen", |_| !front.mode().alt_screen);
        // Claude's prompt box: Ctrl+Backspace is its word delete, sent the host's way.
        flare_settings::term_prefs::set_agent_keys(&w.prefs, true);
        w.agent.0.set(Some(AgentKind::Claude));
        io.push_output(claude_box("fix the thing", 15).as_bytes());
        w.pump_until("the prompt box", |_| {
            front.screen_tail(6).join("\n").contains("fix the thing")
        });
        assert_eq!(
            w.ctl.borrow_mut().on_key(&ctrl_key("Backspace")),
            KeyOutcome::Consumed
        );
        assert_eq!(
            typed_on(&io, &w, 1),
            vec![I::Key(KeyEvent::new("Backspace", "Backspace").alt())]
        );
        // With Claude's native cursor on the host (rule 1618) the box reads the same here: Ctrl+A selects, and a
        // Backspace takes the line, as the keys the link carries.
        io.push_output(native_box("fix the bug", 13).as_bytes());
        w.pump_until("the native prompt box", |_| {
            front.screen_tail(6).join("\n").contains("fix the bug")
        });
        for key in [ctrl("a", "KeyA"), KeyEvent::new("Backspace", "Backspace")] {
            assert_eq!(w.ctl.borrow_mut().on_key(&key), KeyOutcome::Consumed);
        }
        assert_eq!(
            typed_on(&io, &w, 2),
            vec![
                I::Key(KeyEvent::new("e", "KeyE").ctrl()),
                I::Key(KeyEvent::new("u", "KeyU").ctrl()),
            ]
        );
        assert!(w.ctl.borrow().model().remote_of(&id).is_some());
    }

    /// Rule 1279: a remote tab opened in the host's home (`~`) takes the folder the host's first status names (the
    /// snapshot strips the first prompt's folder report, rule 289): its title is that folder's name and its folder
    /// line reads by the host's rules on any viewer; the home joins the recent folders. A folder that is no safe path
    /// changes nothing.
    #[test]
    fn a_remote_tab_opened_in_the_hosts_home_takes_the_folder_its_status_names() {
        use flare_settings::recent_roots::remote_roots;
        use flare_term::remote_pty::HostStatus;
        let w = Wx::new(1.0);
        let pc = crate::machines::Machine {
            id: "pc".into(),
            name: "hall-pc".into(),
            kind: Some(flare_tabs::tabs::Os::Pc),
            ssh: "hall-pc".into(),
            user: None,
            flare: "flare".into(),
            ..Default::default()
        };
        w.ctl.borrow_mut().on_msg(UiMsg::Machines(vec![pc]));
        let id = w
            .ctl
            .borrow_mut()
            .open_remote("pc", crate::machines::HOST_HOME, None, true);
        w.pump_until("the remote pty", |w| !w.remote.made().is_empty());
        let live = w
            .ctl
            .borrow()
            .model()
            .remote_live(&id)
            .cloned()
            .expect("a remote tab's live state");
        let index = |w: &Wx| {
            w.ctl
                .borrow()
                .model()
                .state
                .tabs
                .iter()
                .position(|t| t.id == id)
                .unwrap()
        };
        let row = |w: &Wx| w.h.comp.get_tab_rows().row_data(index(w)).unwrap();
        let cwd = |w: &Wx| w.ctl.borrow().model().state.tabs[index(w)].cwd.clone();
        assert_eq!(cwd(&w), "~");
        let status = |folder: &str| HostStatus {
            state: "idle".into(),
            folder: Some(folder.into()),
            ..HostStatus::default()
        };
        // A folder that is no safe path is never taken (the link's own reading refuses it too).
        live.set_status(status("\\\\evil\\share"));
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        assert_eq!(cwd(&w), "~");
        live.set_status(status("C:\\Users\\Admin\u{1b}]0;x\u{7}"));
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        assert_eq!(cwd(&w), "~");
        assert!(remote_roots(&w.prefs).is_empty(), "no home named yet");
        // The first safe folder: the tab's own, on this viewer whatever it is.
        live.set_status(status(r"C:\Users\Admin"));
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        w.pump();
        assert_eq!(cwd(&w), r"C:\Users\Admin");
        assert_eq!(row(&w).label.as_str(), "Admin");
        assert_eq!(row(&w).folder.as_str(), r"C:\Users");
        assert_eq!(
            remote_roots(&w.prefs)
                .iter()
                .map(|r| (r.machine.as_str(), r.path.as_str()))
                .collect::<Vec<_>>(),
            [("pc", r"C:\Users\Admin")]
        );
        // A later folder follows, with no prompt's report.
        live.set_status(status(r"C:\Users\Admin\code\api"));
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        w.pump();
        assert_eq!(row(&w).label.as_str(), "api");
        assert_eq!(row(&w).folder.as_str(), r"C:\Users\Admin\code");
    }

    /// Rule 1193: while the host's window sizes a remote tab that has a Claude session, this screen shows the session's
    /// conversation fitted to its width (the link polls it only then); a key takes the live terminal back, sends this
    /// window's size again and goes on to the tab.
    #[test]
    fn a_remote_tab_the_host_sizes_shows_its_conversation_until_a_key_takes_it_back() {
        use flare_term::remote_pty::{ConvoLine, HostStatus};
        const SID: &str = "55555555-5555-4555-8555-555555555555";
        let w = Wx::new(1.0);
        let (id, live) = remote_in_front(&w);
        let host = |sized: bool| HostStatus {
            state: "idle".into(),
            agent: Some("claude".into()),
            session: Some(SID.into()),
            host_sized: sized,
            ..HostStatus::default()
        };
        // This viewer sizes it: the terminal, and no conversation is asked for.
        live.set_status(host(false));
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        assert!(!live.convo_wanted());
        assert!(!w.h.comp.get_rconvo_open());
        // Someone typed on the host: the link is asked for the conversation; the view shows once it came.
        live.set_status(host(true));
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        assert!(live.convo_wanted());
        assert!(!w.h.comp.get_rconvo_open(), "nothing to show yet");
        let line = |role: &str, text: &str| ConvoLine {
            role: role.into(),
            text: text.into(),
            tool: None,
        };
        live.set_convo(vec![
            line("user", "Fix the build"),
            line("assistant", "Done: the test passes now."),
        ]);
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        assert!(w.h.comp.get_rconvo_open());
        let lines = w.h.comp.get_rconvo_lines();
        assert_eq!(lines.row_count(), 2);
        assert_eq!(
            lines.row_data(1).unwrap().text.as_str(),
            "Done: the test passes now."
        );
        // Another tab in front shows its own terminal; back here, the view again.
        let local = w.ctl.borrow().model().state.tabs[0].id.clone();
        w.ctl.borrow_mut().model_mut().pick(&local);
        w.ctl.borrow_mut().refresh();
        assert!(!w.h.comp.get_rconvo_open());
        w.ctl.borrow_mut().model_mut().pick(&id);
        w.ctl.borrow_mut().refresh();
        assert!(w.h.comp.get_rconvo_open());
        // A key: the terminal is back, its size goes again, the polls stop, and the key reaches the tab.
        assert!(!live.take_retake());
        w.key_front(KeyEvent::new("y", "KeyY").text("y"));
        w.pump();
        assert!(!w.h.comp.get_rconvo_open());
        assert!(live.take_retake(), "this window's size is sent again");
        assert!(!live.convo_wanted());
        let io = w.remote.made()[0].1.clone();
        let mut typed = Vec::new();
        w.pump_until("the key on the tab", |_| {
            typed.extend(io.take_outgoing(Duration::from_millis(20)).intents);
            !typed.is_empty()
        });
        // The host now says this viewer sizes it; when someone types there again, the view comes back.
        live.set_status(host(false));
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        assert!(!w.h.comp.get_rconvo_open());
        live.set_status(host(true));
        w.ctl.borrow_mut().on_msg(UiMsg::HostWake);
        assert!(w.h.comp.get_rconvo_open());
        // A click on it is the same takeover.
        w.h.comp.invoke_rconvo_take_over();
        assert!(!w.h.comp.get_rconvo_open());
        assert!(live.take_retake());
    }
}
