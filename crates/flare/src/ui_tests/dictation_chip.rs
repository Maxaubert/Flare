//! Pixel and geometry tests of the dictation chip (the Tape, 2026-12-15 spec section 2) and the dictation tab mark,
//! at all eight scalings. The chip replaced the pill (M8 Task 23): it is absolutely placed over the terminal and
//! never takes layout, so the grid's pixels do not move when it appears.

use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{DictationTabMarkPreview, Motion, TapeChipPreview, Theme};
use slint::{ComponentHandle, ModelRc, VecModel};

/// `Theme.ground` (the window behind the grid).
const GROUND: [u8; 4] = [23, 23, 23, 255];
/// `Theme.control`: the tab in front of the paste target.
const CONTROL: [u8; 4] = [30, 30, 29, 255];
/// `Theme.side-flat`: the chip's opaque fill.
const SIDE_FLAT: [u8; 4] = [31, 31, 30, 255];
/// `Theme.accent-hi`: the bars, the dots, the check and the tab mark.
const ACCENT_HI: [u8; 4] = [246, 162, 91, 255];
/// `Theme.dim`: the bars while the engine starts.
const DIM: [u8; 4] = [146, 144, 137, 255];
/// `Theme.text-soft`: the clipboard of a kept dictation.
const TEXT_SOFT: [u8; 4] = [194, 191, 181, 255];
/// The failed colour the preview is given.
const FAILED: [u8; 4] = [229, 72, 77, 255];
/// The preview's grid rows (the stripes the chip must not move).
const STRIPE: [u8; 4] = [94, 92, 89, 255];

fn chip(scale: f32) -> Harness<TapeChipPreview> {
    Harness::new(scale, 400, 300, || TapeChipPreview::new().unwrap())
}

fn full_bars(h: &Harness<TapeChipPreview>, v: f32) {
    h.comp.set_bars(ModelRc::new(VecModel::from(
        vec![v; flare_dictation::tape::BARS],
    )));
}

fn is_fill(p: [u8; 4]) -> bool {
    Frame::near(p, SIDE_FLAT, 2)
}

/// The chip's box in device pixels: (x0, y0, x1, y1), from its out properties.
fn chip_box(h: &Harness<TapeChipPreview>) -> (u32, u32, u32, u32) {
    let x = h.phys(h.comp.get_chip_x());
    let y = h.phys(h.comp.get_chip_y());
    (
        x,
        y,
        x + h.phys(h.comp.get_chip_w()),
        y + h.phys(h.comp.get_chip_h()),
    )
}

#[test]
fn nothing_is_mounted_while_idle() {
    for s in SCALES {
        let h = chip(s);
        h.comp.set_face(0);
        h.advance(0);
        let f = h.render();
        assert_eq!(
            f.count_where(0, 0, f.w, f.h, is_fill),
            0,
            "scale {s}: the chip is drawn while idle"
        );
    }
}

#[test]
fn the_chip_is_bottom_centre_16px_up_and_28px_tall() {
    for s in SCALES {
        let h = chip(s);
        h.comp.set_face(1);
        h.advance(500);
        assert_eq!(h.comp.get_chip_h(), 28.0, "scale {s}");
        let f = h.render();
        let (x0, y0, x1, y1) = f
            .bbox_where(0, 0, f.w, f.h, is_fill)
            .unwrap_or_else(|| panic!("scale {s}: no chip drawn"));
        let centre = (x0 + x1 + 1) as f32 / 2.0;
        assert!(
            (centre - f.w as f32 / 2.0).abs() <= 1.0,
            "scale {s}: centre {centre} of width {}",
            f.w
        );
        let want = f.h - (16.0 * s).round() as u32;
        assert!(
            (y1 + 1).abs_diff(want) <= 2,
            "scale {s}: bottom {}, want {want}",
            y1 + 1
        );
        assert!(
            (y1 + 1 - y0).abs_diff((28.0 * s).round() as u32) <= 2,
            "scale {s}: height {}",
            y1 + 1 - y0
        );
    }
}

/// The first row of the chip's band (its shadow included), in device pixels: rows above it are the grid.
fn band_top(f: &Frame, s: f32) -> u32 {
    f.h - (70.0 * s).round() as u32
}

#[test]
fn the_chip_never_moves_the_grid() {
    for s in SCALES {
        let h = chip(s);
        h.comp.set_face(0);
        h.advance(0);
        let without = h.render();
        assert!(
            without.count_where(0, 0, without.w, without.h, |p| Frame::near(p, STRIPE, 2)) > 0,
            "scale {s}: the grid rows are not drawn"
        );
        h.comp.set_face(1);
        full_bars(&h, 0.8);
        h.advance(500);
        let with = h.render();
        assert_eq!(with.w, without.w);
        let band = band_top(&with, s);
        for y in 0..band {
            for x in 0..with.w {
                assert_eq!(
                    with.px(x, y),
                    without.px(x, y),
                    "scale {s}: the chip moved the grid at ({x}, {y})"
                );
            }
        }
    }
}

#[test]
fn the_width_follows_the_face() {
    let h = chip(1.0);
    for (face, w) in [
        (1, 80.0),
        (2, 44.0),
        (3, 28.0),
        (4, 28.0),
        (5, 28.0),
        (6, 28.0),
    ] {
        h.comp.set_face(face);
        h.advance(600);
        assert_eq!(h.comp.get_chip_w(), w, "face {face}");
    }
}

#[test]
fn the_width_morphs_over_300_ms() {
    let h = chip(1.0);
    h.comp.set_face(1);
    h.advance(600);
    // An animation starts from a frame that was drawn.
    h.render();
    h.comp.set_face(2);
    h.advance(100);
    h.render();
    let mid = h.comp.get_chip_w();
    assert!(mid < 80.0 && mid > 44.0, "the width jumped: {mid}");
    h.advance(300);
    assert_eq!(h.comp.get_chip_w(), 44.0);
}

#[test]
fn listening_draws_accent_bars_and_starting_draws_them_dim() {
    for s in [1.0_f32, 2.0] {
        let h = chip(s);
        h.comp.set_face(1);
        full_bars(&h, 1.0);
        h.advance(500);
        let f = h.render();
        let (x0, y0, x1, y1) = chip_box(&h);
        assert!(
            f.count_where(x0, y0, x1, y1, |p| Frame::near(p, ACCENT_HI, 10)) > 0,
            "scale {s}: no accent-hi bar"
        );
        // Full bars are 20.5 px tall: an accent column that high stands in the chip.
        let tall = (x0..x1).any(|x| {
            f.count_where(x, y0, x + 1, y1, |p| Frame::near(p, ACCENT_HI, 12)) as f32 >= 18.0 * s
        });
        assert!(tall, "scale {s}: the newest bar is not full height");
        h.comp.set_starting(true);
        h.advance(100);
        let f = h.render();
        // At 1x the 2.5 px starting bars are mostly edge; their full ink shows at 2x.
        if s < 2.0 {
            continue;
        }
        assert_eq!(
            f.count_where(x0, y0, x1, y1, |p| Frame::near(p, ACCENT_HI, 10)),
            0,
            "scale {s}: accent bars while starting"
        );
        assert!(
            f.count_where(x0, y0, x1, y1, |p| Frame::near(p, DIM, 50)) > 0,
            "scale {s}: no dim bars while starting"
        );
    }
}

#[test]
fn bars_left_of_8px_are_not_drawn_and_the_slide_moves_them_left() {
    let h = chip(2.0);
    h.comp.set_face(1);
    full_bars(&h, 1.0);
    h.advance(500);
    let f = h.render();
    let (x0, y0, _, y1) = chip_box(&h);
    // Nothing accent in the first 7 css px of the chip.
    assert_eq!(
        f.count_where(x0, y0, x0 + h.phys(7.0), y1, |p| Frame::near(
            p, ACCENT_HI, 60
        )),
        0
    );
    let right_of = |f: &Frame| {
        (0..f.w)
            .rev()
            .find(|&x| f.count_where(x, y0, x + 1, y1, |p| Frame::near(p, ACCENT_HI, 20)) > 0)
            .unwrap()
    };
    let before = right_of(&f);
    h.comp.set_frac(0.5);
    h.advance(16);
    let after = right_of(&h.render());
    assert_eq!(before - after, h.phys(2.0), "a half step is 2 css px");
}

#[test]
fn transcribing_draws_three_accent_dots() {
    let h = chip(2.0);
    h.comp.set_face(2);
    h.advance(600);
    let f = h.render();
    let (x0, y0, x1, y1) = chip_box(&h);
    // Three separate runs of accent along the middle row.
    let y = (y0 + y1) / 2;
    let mut runs = 0;
    let mut inside = false;
    for x in x0..x1 {
        let on = Frame::near(f.px(x, y), ACCENT_HI, 40);
        if on && !inside {
            runs += 1;
        }
        inside = on;
    }
    assert_eq!(runs, 3, "dots on the middle row");
}

#[test]
fn done_draws_the_check_whole_after_450_ms() {
    let h = chip(2.0);
    h.comp.set_face(2);
    h.advance(600);
    h.render();
    h.comp.set_face(3);
    h.advance(50);
    h.render();
    assert!(h.comp.get_check_progress() < 0.05, "the check waits 100 ms");
    h.advance(500);
    assert_eq!(h.comp.get_check_progress(), 1.0);
    let f = h.render();
    let (x0, y0, x1, y1) = chip_box(&h);
    assert!(f.count_where(x0, y0, x1, y1, |p| Frame::near(p, ACCENT_HI, 20)) as f32 > 20.0);
}

#[test]
fn kept_draws_the_clipboard_and_error_the_struck_mic_with_a_failed_edge() {
    let h = chip(2.0);
    h.comp.set_face(4);
    h.advance(600);
    let f = h.render();
    let (x0, y0, x1, y1) = chip_box(&h);
    assert!(f.count_where(x0, y0, x1, y1, |p| Frame::near(p, TEXT_SOFT, 20)) > 20);
    assert_eq!(
        f.count_where(x0, y0, x1, y1, |p| Frame::near(p, ACCENT_HI, 20)),
        0
    );

    let h = chip(2.0);
    h.comp.set_face(5);
    h.advance(600);
    let f = h.render();
    let (x0, y0, x1, y1) = chip_box(&h);
    assert!(f.count_where(x0, y0, x1, y1, |p| Frame::near(p, FAILED, 30)) > 20);
    // The edge's middle-left pixel leans to the failed colour (60 percent over side-flat).
    let edge = f.px(x0, (y0 + y1) / 2);
    assert!(edge[0] > edge[1] + 30, "edge {edge:?}");
}

#[test]
fn a_quiet_end_draws_no_glyph() {
    let h = chip(2.0);
    h.comp.set_face(6);
    h.advance(600);
    let f = h.render();
    let (x0, y0, x1, y1) = chip_box(&h);
    let inner = h.phys(3.0);
    assert_eq!(
        f.count_where(
            x0 + inner,
            y0 + inner,
            x1 - inner,
            y1 - inner,
            |p| !is_fill(p)
        ),
        0,
        "only the fill inside a quiet end"
    );
}

#[test]
fn the_leave_shrinks_to_60_percent_sinks_6px_and_fades_in_330_ms() {
    let h = chip(1.0);
    h.comp.set_face(3);
    h.advance(600);
    h.render();
    let y = h.comp.get_chip_y();
    h.comp.set_leaving(true);
    h.advance(340);
    h.render();
    assert!((h.comp.get_chip_w() - 28.0 * 0.6).abs() < 0.01);
    assert!((h.comp.get_chip_h() - 28.0 * 0.6).abs() < 0.01);
    assert_eq!(h.comp.get_chip_opacity(), 0.0);
    // The centre sank 6 px: the box's top moved down by 6 plus half the lost height.
    assert!((h.comp.get_chip_y() - (y + 6.0 + 28.0 * 0.2)).abs() < 0.01);
}

#[test]
fn reduced_motion_swaps_faces_at_once() {
    let h = chip(1.0);
    h.comp.global::<Motion>().set_reduced(true);
    h.comp.set_face(1);
    h.advance(0);
    assert_eq!(h.comp.get_chip_w(), 80.0);
    assert_eq!(h.comp.get_chip_opacity(), 1.0);
    h.comp.set_face(2);
    h.advance(0);
    assert_eq!(h.comp.get_chip_w(), 44.0);
    h.comp.set_face(3);
    h.advance(0);
    assert_eq!(h.comp.get_check_progress(), 1.0, "the check appears whole");
}

#[test]
fn the_enter_grows_from_86_percent() {
    let h = chip(1.0);
    h.render();
    h.comp.set_face(1);
    h.advance(1);
    h.render();
    assert!(h.comp.get_chip_w() < 80.0, "{}", h.comp.get_chip_w());
    h.advance(400);
    assert_eq!(h.comp.get_chip_w(), 80.0);
    assert_eq!(h.comp.get_chip_opacity(), 1.0);
}

/// The chip's colours are the theme's in pt-default, Peach and Tokyo Night (the mockup's tokens).
#[test]
fn every_colour_is_a_theme_token_in_three_themes() {
    // (side-flat, accent-hi, divider, light)
    let themes: [([u8; 3], [u8; 3], bool); 3] = [
        ([0x1f, 0x1f, 0x1e], [0xf6, 0xa2, 0x5b], false),
        ([0xf5, 0xe6, 0xdb], [0x9b, 0x4f, 0x27], true),
        ([0x21, 0x22, 0x2e], [0x8c, 0xac, 0xf7], false),
    ];
    for (flat, accent, light) in themes {
        let h = chip(2.0);
        let t = h.comp.global::<Theme>();
        let c = |v: [u8; 3]| slint::Color::from_rgb_u8(v[0], v[1], v[2]);
        t.set_side_flat(c(flat));
        t.set_accent_hi(c(accent));
        t.set_light(light);
        h.comp.set_face(1);
        full_bars(&h, 1.0);
        h.advance(500);
        let f = h.render();
        let (x0, y0, x1, y1) = chip_box(&h);
        let px = |v: [u8; 3]| [v[0], v[1], v[2], 255];
        assert!(
            f.count_where(x0, y0, x1, y1, |p| Frame::near(p, px(flat), 2)) > 100,
            "theme {flat:?}: the fill is not side-flat"
        );
        assert!(
            f.count_where(x0, y0, x1, y1, |p| Frame::near(p, px(accent), 8)) > 20,
            "theme {flat:?}: the bars are not accent-hi"
        );
    }
}

#[test]
fn the_toast_sits_8px_above_the_chip_centred() {
    for s in [1.0_f32, 1.5, 2.0] {
        let h = chip(s);
        h.comp.set_face(4);
        h.comp.set_note("That tab has closed, copied".into());
        h.advance(600);
        let toast_bottom = h.comp.get_toast_y() + h.comp.get_toast_h();
        assert!(
            (toast_bottom - (300.0 - 16.0 - 28.0 - 8.0)).abs() <= 1.0 / s,
            "scale {s}: toast bottom {toast_bottom}"
        );
        let mid = h.comp.get_toast_x() + h.comp.get_toast_w() / 2.0;
        assert!((mid - 200.0).abs() <= 1.0, "scale {s}: toast centre {mid}");
    }
}

#[test]
fn the_toasts_close_button_shows_only_when_asked_and_counts_a_click() {
    let h = chip(1.0);
    h.comp
        .set_note("Question open. Sends after you answer.".into());
    h.advance(100);
    let plain = h.comp.get_toast_w();
    h.comp.set_closable(true);
    h.advance(100);
    let with = h.comp.get_toast_w();
    assert!((with - plain - 22.0).abs() < 1.0, "{plain} -> {with}");
    let x = h.comp.get_toast_x() + with - 10.0 - 8.0;
    let y = h.comp.get_toast_y() + h.comp.get_toast_h() / 2.0;
    h.click(x, y);
    h.advance(16);
    assert_eq!(h.comp.get_closes(), 1);
}

fn mark(scale: f32) -> Harness<DictationTabMarkPreview> {
    Harness::new(scale, 400, 36, || DictationTabMarkPreview::new().unwrap())
}

#[test]
fn the_mark_sits_on_the_target_tab_with_another_in_front() {
    for s in SCALES {
        let h = mark(s);
        h.comp.set_active(true);
        h.advance(0);
        let f = h.render();
        let target_end = (250.0 * s).round() as u32;
        // The target tab is the window's ground; the tab in front is Theme.control. Any other ink is the mark.
        let on_target = f.count_where(0, 0, target_end, f.h, |p| !Frame::near(p, GROUND, 6));
        let on_front = f.count_where(target_end, 0, f.w, f.h, |p| !Frame::near(p, CONTROL, 6));
        assert!(on_target > 0, "scale {s}: no mark on the target tab");
        assert_eq!(
            on_front, 0,
            "scale {s}: the mark spilled onto the tab in front"
        );
        assert!(
            f.count_where(0, 0, f.w, f.h, |p| Frame::near(p, ACCENT_HI, 60)) > 0,
            "scale {s}: the mark is not accent-hi"
        );
    }
}

#[test]
fn the_tab_mark_is_not_drawn_while_idle() {
    for s in SCALES {
        let h = mark(s);
        h.comp.set_active(false);
        h.advance(0);
        let f = h.render();
        assert_eq!(
            f.count_where(0, 0, f.w, f.h, |p| Frame::near(p, ACCENT_HI, 30)),
            0,
            "scale {s}: the mark is drawn while idle"
        );
    }
}

#[test]
fn the_chip_is_mounted_in_the_window_over_the_terminal_area() {
    use crate::AppWindow;
    for s in SCALES {
        let h = Harness::new(s, 1000, 640, || {
            AppWindow::new().expect("the window builds")
        });
        h.comp.set_dict_face(0);
        h.advance(0);
        let idle = h.render();
        let left = h.phys(h.comp.get_grid_left());
        let top = h.phys(h.comp.get_grid_top());
        let below = top + h.phys(300.0);
        assert_eq!(
            idle.count_where(left, below, idle.w, idle.h, is_fill),
            0,
            "scale {s}: a chip is drawn while idle"
        );
        h.comp.set_dict_face(1);
        h.advance(500);
        let on = h.render();
        let (x0, _, x1, y1) = on
            .bbox_where(left, below, on.w, on.h, is_fill)
            .unwrap_or_else(|| panic!("scale {s}: the window draws no chip"));
        let centre = (x0 + x1 + 1) as f32 / 2.0;
        let area_mid = (left + on.w) as f32 / 2.0;
        assert!(
            (centre - area_mid).abs() <= 2.0,
            "scale {s}: centre {centre}, area middle {area_mid}"
        );
        let want = on.h - (16.0 * s).round() as u32;
        assert!(
            (y1 + 1).abs_diff(want) <= 2,
            "scale {s}: bottom {}, want {want}",
            y1 + 1
        );
    }
}

#[test]
fn the_window_shows_the_dictation_toast_above_the_chip() {
    use crate::AppWindow;
    let h = Harness::new(1.0, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    h.comp.set_dict_face(4);
    h.advance(100);
    let without = h.render();
    h.comp.set_dict_note("That tab has closed, copied".into());
    h.advance(100);
    let with = h.render();
    let changed = (0..with.h)
        .flat_map(|y| (0..with.w).map(move |x| (x, y)))
        .filter(|&(x, y)| with.px(x, y) != without.px(x, y))
        .count();
    assert!(changed > 200, "the toast drew {changed} pixels");
}
