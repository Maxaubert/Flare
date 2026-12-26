//! Pixel and geometry tests of the dictation chip (the swelling blob, Max's pick 2026-12-16; the 2026-12-15 spec
//! section 2 as amended) and the dictation tab mark, at all eight scalings. The chip replaced the pill (M8 Task 23): it
//! is absolutely placed over the terminal and never takes layout, so the grid's pixels do not move when it appears.
//! The blob's numbers come from `flare_dictation::tape::blob_look`, as the frame clock hands them over.

use crate::dictation_widget::{TAB_LIFT, blob_cap, chip_blob};
use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{DictationTabMarkPreview, Motion, TapeChipPreview, Theme};
use flare_dictation::tape::{self, BlobLevel, ChipFace, blob_look};
use slint::ComponentHandle;

/// `Theme.ground` (the window behind the grid).
const GROUND: [u8; 4] = [23, 23, 23, 255];
/// `Theme.control`: the tab in front of the paste target.
const CONTROL: [u8; 4] = [30, 30, 29, 255];
/// `Theme.accent-hi`: the tab mark.
const ACCENT_HI: [u8; 4] = [246, 162, 91, 255];
/// The preview's grid rows (the stripes the chip must not move).
const STRIPE: [u8; 4] = [94, 92, 89, 255];

fn chip(scale: f32) -> Harness<TapeChipPreview> {
    Harness::new(scale, 400, 300, || TapeChipPreview::new().unwrap())
}

/// Shows `face` with the blob the frame clock would draw at `now_ms` for a level held at `level`.
fn show(h: &Harness<TapeChipPreview>, face: ChipFace, level: f32, now_ms: f64, face_ms: f64) {
    let reduced = h.comp.global::<Motion>().get_reduced();
    h.comp.set_face(face.number());
    h.comp.set_blob(chip_blob(
        &blob_look(
            face,
            h.comp.get_starting(),
            &BlobLevel::steady(level),
            now_ms,
            face_ms,
            reduced,
        ),
        h.comp.get_light(),
        h.scale(),
        blob_cap(TAB_LIFT),
    ));
}

/// A strongly coloured pixel: the blob's body (the glow is faint, the ground and the stripes are grey).
fn is_body(p: [u8; 4]) -> bool {
    let hi = p[0].max(p[1]).max(p[2]);
    let lo = p[0].min(p[1]).min(p[2]);
    hi > 120 && hi - lo > 40
}

/// Any ink that is not the preview's own ground or grid rows.
fn is_ink(p: [u8; 4]) -> bool {
    !Frame::near(p, GROUND, 3) && !Frame::near(p, STRIPE, 3)
}

/// Near-white: the check, the clipboard and the microphone.
fn is_white(p: [u8; 4]) -> bool {
    p[0] > 238 && p[1] > 238 && p[2] > 238
}

/// The blob's centre in device pixels, from its out properties.
fn centre(h: &Harness<TapeChipPreview>) -> (f32, f32) {
    (
        h.comp.get_blob_cx() * h.scale(),
        h.comp.get_blob_cy() * h.scale(),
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
            f.count_where(0, 0, f.w, f.h, is_ink),
            0,
            "scale {s}: the chip is drawn while idle"
        );
    }
}

/// The slot is a fixed 28 px square, bottom centre and 16 px up; the blob is round about its centre.
#[test]
fn the_blob_is_centred_on_the_slot_16px_up_at_all_eight_scales() {
    for s in SCALES {
        let h = chip(s);
        show(&h, ChipFace::Listening, 0.0, 0.0, 0.0);
        h.advance(500);
        assert_eq!(
            (h.comp.get_chip_w(), h.comp.get_chip_h()),
            (28.0, 28.0),
            "scale {s}"
        );
        assert_eq!(h.comp.get_chip_x(), 186.0, "scale {s}");
        assert_eq!(h.comp.get_chip_y(), 300.0 - 16.0 - 28.0, "scale {s}");
        assert_eq!(
            (h.comp.get_blob_cx(), h.comp.get_blob_cy()),
            (200.0, 300.0 - 16.0 - 14.0)
        );
        let f = h.render();
        let (x0, y0, x1, y1) = f
            .bbox_where(0, 0, f.w, f.h, is_body)
            .unwrap_or_else(|| panic!("scale {s}: no blob drawn"));
        let (cx, cy) = centre(&h);
        let mid = ((x0 + x1 + 1) as f32 / 2.0, (y0 + y1 + 1) as f32 / 2.0);
        assert!(
            (mid.0 - cx).abs() <= 1.5 && (mid.1 - cy).abs() <= 1.5,
            "scale {s}: drawn about {mid:?}, centre ({cx}, {cy})"
        );
        let d = (x1 + 1 - x0) as f32;
        let want = h.comp.get_blob_d() * s;
        assert!(
            (d - want).abs() <= 2.0 + s,
            "scale {s}: drawn {d} px wide, want {want}"
        );
        assert!(((y1 + 1 - y0) as f32 - d).abs() <= 2.0, "scale {s}: round");
    }
}

/// The first row of the chip's band (the glow included), in device pixels: rows above it are the grid.
fn band_top(f: &Frame, s: f32) -> u32 {
    f.h - ((16.0 + 14.0 + 30.0 + 1.0) * s).ceil() as u32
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
        show(&h, ChipFace::Listening, 1.0, 850.0, 0.0);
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

/// The blob grows with the level, between a 23 px pebble and a 48 px swell, and its glow never passes the box's foot.
#[test]
fn the_blob_size_follows_the_level_within_bounds() {
    for s in [1.0_f32, 2.0] {
        let h = chip(s);
        let mut last = 0.0;
        for k in 0..=4 {
            let level = k as f32 / 4.0;
            // On a breath's zero crossing, so the level alone decides.
            show(&h, ChipFace::Listening, level, 3400.0, 0.0);
            h.advance(500);
            let d = h.comp.get_blob_d();
            assert!(d > last, "scale {s}, level {level}: {d} after {last}");
            assert!(
                (2.0 * tape::R_MIN..=2.0 * tape::R_MAX).contains(&d),
                "scale {s}: {d}"
            );
            let f = h.render();
            let (x0, _, x1, _) = f.bbox_where(0, 0, f.w, f.h, is_body).unwrap();
            let drawn = (x1 + 1 - x0) as f32 / s;
            assert!(
                (drawn - d).abs() <= 2.0,
                "scale {s}, level {level}: drawn {drawn}, d {d}"
            );
            last = d;
        }
        assert!(last > 45.0, "a loud voice swells it to about 46 px: {last}");
    }
}

/// Silence breathes: 0.9 px of radius either way, over 3.4 s.
#[test]
fn silence_breathes() {
    let h = chip(1.0);
    show(&h, ChipFace::Listening, 0.0, 850.0, 0.0);
    h.advance(500);
    let big = h.comp.get_blob_d();
    show(&h, ChipFace::Listening, 0.0, 2550.0, 0.0);
    h.advance(16);
    let small = h.comp.get_blob_d();
    assert!(
        (big - small - 4.0 * tape::R_BREATH).abs() < 0.01,
        "{big} {small}"
    );
}

/// Brighter with the voice: the core and the glow lighten as the level rises, at any one size.
#[test]
fn the_blob_brightens_with_the_level() {
    let h = chip(2.0);
    h.comp.global::<Motion>().set_reduced(true);
    let light = |level: f32| {
        show(&h, ChipFace::Listening, level, 0.0, 0.0);
        h.advance(16);
        let f = h.render();
        let (cx, cy) = centre(&h);
        let (cx, cy) = (cx as u32, cy as u32);
        let r = h.phys(30.0);
        let mut sum = 0u64;
        for y in cy - r..cy + r {
            for x in cx - r..cx + r {
                let p = f.px(x, y);
                sum += u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]);
            }
        }
        sum
    };
    let quiet = light(0.0);
    let loud = light(1.0);
    assert!(loud > quiet + quiet / 20, "quiet {quiet}, loud {loud}");
}

/// Reduced motion: a steady blob. Whatever the clock and the level, it keeps one size and one turn.
#[test]
fn reduced_motion_holds_the_blob_still() {
    for s in [1.0_f32, 1.5] {
        let h = chip(s);
        h.comp.global::<Motion>().set_reduced(true);
        show(&h, ChipFace::Listening, 0.4, 0.0, 0.0);
        h.advance(0);
        assert_eq!(h.comp.get_chip_opacity(), 1.0, "no enter fade");
        assert_eq!(h.comp.get_blob_d(), 2.0 * tape::R_STILL, "no enter scale");
        let a = h.render();
        show(&h, ChipFace::Listening, 0.4, 1777.0, 0.0);
        h.advance(390);
        let b = h.render();
        assert_eq!(
            a.rgba, b.rgba,
            "scale {s}: the blob moved with reduced motion"
        );
        show(&h, ChipFace::Listening, 1.0, 2500.0, 0.0);
        h.advance(390);
        assert_eq!(
            h.comp.get_blob_d(),
            2.0 * tape::R_STILL,
            "the level does not swell it"
        );
        let c = h.render();
        assert_eq!(
            a.bbox_where(0, 0, a.w, a.h, is_body),
            c.bbox_where(0, 0, c.w, c.h, is_body),
            "scale {s}: the size held"
        );
    }
}

/// Rule 1395 in a tab: the slot and the blob's centre stay put across every face and level, at all eight scales.
#[test]
fn the_anchor_never_moves_across_faces_at_all_eight_scales() {
    for s in SCALES {
        let h = chip(s);
        show(&h, ChipFace::Listening, 0.0, 0.0, 0.0);
        h.advance(500);
        let home = (
            h.comp.get_chip_x(),
            h.comp.get_chip_y(),
            h.comp.get_blob_cx(),
            h.comp.get_blob_cy(),
        );
        let (hx, hy) = centre(&h);
        for (face, level, face_ms) in [
            (ChipFace::Listening, 1.0, 0.0),
            (ChipFace::Working, 0.0, 0.0),
            (ChipFace::Done, 0.0, 200.0),
            (ChipFace::Done, 0.0, 900.0),
            (ChipFace::Kept, 0.0, 900.0),
            (ChipFace::Error, 0.0, 1500.0),
            (ChipFace::Quiet, 0.0, 0.0),
        ] {
            show(&h, face, level, 1700.0, face_ms);
            h.advance(400);
            let now = (
                h.comp.get_chip_x(),
                h.comp.get_chip_y(),
                h.comp.get_blob_cx(),
                h.comp.get_blob_cy(),
            );
            assert_eq!(now, home, "scale {s}: {face:?} moved the chip");
            let f = h.render();
            let (x0, y0, x1, y1) = f
                .bbox_where(0, 0, f.w, f.h, is_body)
                .unwrap_or_else(|| panic!("scale {s}: {face:?} drew no blob"));
            let mid = ((x0 + x1 + 1) as f32 / 2.0, (y0 + y1 + 1) as f32 / 2.0);
            assert!(
                (mid.0 - hx).abs() <= 1.5 && (mid.1 - hy).abs() <= 1.5,
                "scale {s}: {face:?} drawn about {mid:?}, centre ({hx}, {hy})"
            );
        }
    }
}

/// Starting: a silent blob, dimmed.
#[test]
fn starting_draws_a_dim_silent_blob() {
    let h = chip(2.0);
    show(&h, ChipFace::Listening, 0.0, 0.0, 0.0);
    h.advance(500);
    let (cx, cy) = centre(&h);
    let lit = h.render().px(cx as u32, cy as u32);
    h.comp.set_starting(true);
    show(&h, ChipFace::Listening, 1.0, 0.0, 0.0);
    h.advance(16);
    assert_eq!(
        h.comp.get_blob_d(),
        2.0 * tape::R_REST,
        "the level is ignored"
    );
    let dim = h.render().px(cx as u32, cy as u32);
    let sum = |p: [u8; 4]| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
    assert!(sum(dim) + 60 < sum(lit), "lit {lit:?}, starting {dim:?}");
}

/// The blob's colours are the fixed Siri palette, never theme tokens (rule 1393 as amended): the same pixels in
/// pt-default, Peach and Tokyo Night over the same ground. The toast still wears the theme.
#[test]
fn the_blob_wears_the_siri_palette_in_every_theme() {
    // (side-flat, light)
    let themes: [([u8; 3], bool); 3] = [
        ([0x1f, 0x1f, 0x1e], false),
        ([0xf5, 0xe6, 0xdb], true),
        ([0x21, 0x22, 0x2e], false),
    ];
    let mut frames = Vec::new();
    for (flat, light) in themes {
        let h = chip(2.0);
        let t = h.comp.global::<Theme>();
        let c = |v: [u8; 3]| slint::Color::from_rgb_u8(v[0], v[1], v[2]);
        t.set_side_flat(c(flat));
        t.set_light(light);
        t.set_accent_hi(c([light as u8 * 200, 20, 20]));
        // One ground and one rim for all three, so only the theme differs.
        h.comp.set_ground(slint::Color::from_rgb_u8(20, 20, 20));
        h.comp.set_light(false);
        show(&h, ChipFace::Listening, 0.6, 1200.0, 0.0);
        h.comp.set_note("Not sent, copied".into());
        h.advance(500);
        let f = h.render();
        let (cx, cy) = centre(&h);
        let r = h.phys(30.0);
        let (cx, cy) = (cx as u32, cy as u32);
        let blob: Vec<[u8; 4]> = (cy - r..cy + r)
            .flat_map(|y| (cx - r..cx + r).map(move |x| (x, y)))
            .map(|(x, y)| f.px(x, y))
            .collect();
        let tx = h.phys(h.comp.get_toast_x() + 4.0);
        let ty = h.phys(h.comp.get_toast_y() + 4.0);
        assert!(
            Frame::near(f.px(tx, ty), [flat[0], flat[1], flat[2], 255], 3),
            "the toast is side-flat: {:?}",
            f.px(tx, ty)
        );
        frames.push(blob);
    }
    assert!(
        frames[0] == frames[1] && frames[1] == frames[2],
        "the blob changed with the theme"
    );
    // And it is the palette: lilac, pink, blue, coral and peach all show in the body.
    let f = &frames[0];
    let has = |c: [u8; 3]| {
        f.iter()
            .any(|p| Frame::near(*p, [c[0], c[1], c[2], 255], 40))
    };
    assert!(tape::SIRI.iter().filter(|c| has(**c)).count() >= 4);
}

#[test]
fn done_blooms_then_draws_a_white_check_on_a_dark_disc() {
    let h = chip(2.0);
    show(&h, ChipFace::Working, 0.0, 1000.0, 0.0);
    h.advance(600);
    let work_d = h.comp.get_blob_d();
    show(&h, ChipFace::Done, 0.0, 1200.0, tape::DONE_CYCLE_MS * 0.1);
    h.advance(16);
    assert!(h.comp.get_blob_d() > work_d + 15.0, "the bloom swells it");
    assert_eq!(
        h.comp.get_check_progress(),
        0.0,
        "the check waits for the bloom"
    );
    show(&h, ChipFace::Done, 0.0, 1800.0, tape::DONE_CYCLE_MS * 0.4);
    h.advance(16);
    assert_eq!(h.comp.get_check_progress(), 1.0);
    let f = h.render();
    let (cx, cy) = centre(&h);
    let r = h.phys(11.0);
    let (cx, cy) = (cx as u32, cy as u32);
    assert!(
        f.count_where(cx - r, cy - r, cx + r, cy + r, is_white) > 30,
        "no white check"
    );
    // The disc: dark pixels inside the blob, beside the check.
    let dark = |p: [u8; 4]| p[0] < 50 && p[1] < 50 && p[2] < 60;
    assert!(
        f.count_where(cx - r, cy - r, cx + r, cy + r, dark) > 100,
        "no dark disc"
    );
}

#[test]
fn kept_draws_a_white_clipboard_on_a_dark_disc() {
    let h = chip(2.0);
    show(&h, ChipFace::Kept, 0.0, 1800.0, 900.0);
    h.advance(600);
    let f = h.render();
    let (cx, cy) = centre(&h);
    let r = h.phys(11.0);
    let (cx, cy) = (cx as u32, cy as u32);
    assert!(f.count_where(cx - r, cy - r, cx + r, cy + r, is_white) > 30);
}

#[test]
fn an_error_drains_to_red_then_draws_a_struck_mic_on_a_dark_disc() {
    let h = chip(2.0);
    // Drained before the microphone shows: the whole body is red, nothing blue is left.
    show(
        &h,
        ChipFace::Error,
        0.0,
        1800.0,
        tape::ERROR_CYCLE_MS * 0.29,
    );
    h.advance(600);
    let f = h.render();
    let (cx, cy) = centre(&h);
    let (cx, cy) = (cx as u32, cy as u32);
    let red = |p: [u8; 4]| p[0] > 200 && p[1] < 150 && p[2] < 150;
    let r = h.phys(14.0);
    let body = f.count_where(cx - r, cy - r, cx + r, cy + r, red);
    assert!(body > 200, "the blob did not drain to red: {body}");
    assert!(
        f.count_where(0, 0, f.w, f.h, |p| is_body(p)
            && u16::from(p[2]) > u16::from(p[0]) + 20)
            == 0,
        "blue is left after the drain"
    );
    // Then the struck microphone, white on its dark disc, inside a red rim.
    show(&h, ChipFace::Error, 0.0, 1800.0, tape::ERROR_CYCLE_MS * 0.6);
    h.advance(16);
    let f = h.render();
    let r = h.phys(12.0);
    assert!(
        f.count_where(cx - r, cy - r, cx + r, cy + r, is_white) > 30,
        "no mic"
    );
    let dark = |p: [u8; 4]| p[0] < 50 && p[1] < 50 && p[2] < 60;
    assert!(
        f.count_where(cx - r, cy - r, cx + r, cy + r, dark) > 100,
        "no dark disc"
    );
}

#[test]
fn a_quiet_end_draws_no_glyph() {
    let h = chip(2.0);
    show(&h, ChipFace::Quiet, 0.0, 1800.0, 900.0);
    h.advance(600);
    let f = h.render();
    let (cx, cy) = centre(&h);
    let (cx, cy) = (cx as u32, cy as u32);
    let r = h.phys(8.0);
    let dark = |p: [u8; 4]| p[0] < 50 && p[1] < 50 && p[2] < 60;
    assert_eq!(
        f.count_where(cx - r, cy - r, cx + r, cy + r, dark),
        0,
        "a disc on a quiet end"
    );
}

#[test]
fn the_leave_shrinks_to_60_percent_sinks_6px_and_fades_in_330_ms() {
    let h = chip(1.0);
    show(&h, ChipFace::Done, 0.0, 1800.0, 900.0);
    h.advance(600);
    h.render();
    let d = h.comp.get_blob_d();
    let cy = h.comp.get_blob_cy();
    h.comp.set_leaving(true);
    h.advance(340);
    h.render();
    assert!(
        (h.comp.get_blob_d() - d * 0.6).abs() < 0.01,
        "{}",
        h.comp.get_blob_d()
    );
    assert_eq!(h.comp.get_chip_opacity(), 0.0);
    assert!(
        (h.comp.get_blob_cy() - (cy + 6.0)).abs() < 0.01,
        "the centre sank 6 px"
    );
}

#[test]
fn reduced_motion_swaps_faces_at_once() {
    let h = chip(1.0);
    h.comp.global::<Motion>().set_reduced(true);
    show(&h, ChipFace::Listening, 0.0, 0.0, 0.0);
    h.advance(0);
    assert_eq!(h.comp.get_chip_opacity(), 1.0);
    show(&h, ChipFace::Done, 0.0, 0.0, 0.0);
    h.advance(0);
    assert_eq!(h.comp.get_check_progress(), 1.0, "the check appears whole");
}

#[test]
fn the_enter_grows_from_86_percent() {
    let h = chip(1.0);
    h.render();
    show(&h, ChipFace::Listening, 0.0, 0.0, 0.0);
    h.advance(1);
    h.render();
    assert!(h.comp.get_blob_d() < 25.0 * 0.9, "{}", h.comp.get_blob_d());
    h.advance(400);
    assert!(
        (h.comp.get_blob_d() - 25.0).abs() < 0.01,
        "{}",
        h.comp.get_blob_d()
    );
    assert_eq!(h.comp.get_chip_opacity(), 1.0);
}

#[test]
fn the_toast_sits_8px_above_the_largest_blob_centred() {
    for s in [1.0_f32, 1.5, 2.0] {
        let h = chip(s);
        show(&h, ChipFace::Kept, 0.0, 0.0, 900.0);
        h.comp.set_note("That tab has closed, copied".into());
        h.advance(600);
        let toast_bottom = h.comp.get_toast_y() + h.comp.get_toast_h();
        assert!(
            (toast_bottom - (300.0 - 16.0 - 38.0 - 8.0)).abs() <= 1.0 / s,
            "scale {s}: toast bottom {toast_bottom}"
        );
        // Clear of the largest blob.
        assert!(toast_bottom + 8.0 <= h.comp.get_blob_cy() - tape::R_MAX + 0.5);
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

/// "Try again" on a failed recording: after the words, before the close button, inside the toast, and the chip stays on
/// its spot. A press on each button answers once, and with no action there is nothing to press.
#[test]
fn the_toasts_action_button_is_drawn_and_answers_at_all_eight_scales() {
    for s in SCALES {
        let h = chip(s);
        show(&h, ChipFace::Error, 0.0, 0.0, 1500.0);
        h.comp
            .set_note("The speech engine stopped. Try again.".into());
        h.advance(600);
        let plain = h.comp.get_toast_w();
        let slot = (h.comp.get_chip_x(), h.comp.get_chip_y());
        h.comp.set_action("Try again".into());
        h.comp.set_closable(true);
        h.advance(100);
        let (x, w) = (h.comp.get_toast_x(), h.comp.get_toast_w());
        let (y, tall) = (h.comp.get_toast_y(), h.comp.get_toast_h());
        let (ax, ay) = (h.comp.get_action_x(), h.comp.get_action_y());
        let (aw, ah) = (h.comp.get_action_w(), h.comp.get_action_h());
        assert!(
            x >= 0.0 && x + w <= 400.0,
            "scale {s}: the toast is cut off"
        );
        // The words end 10 px before the plain toast does, and the button starts 10 px after them.
        assert!(
            ax - x >= plain - 10.0 + 8.0,
            "scale {s}: the button is on the words: {ax} {x} {plain}"
        );
        assert!(
            ax + aw + 4.0 <= h.comp.get_close_x(),
            "scale {s}: the button is on the close button"
        );
        assert!(
            ay >= y + 2.0 && ay + ah <= y + tall - 2.0,
            "scale {s}: the button is higher than its toast"
        );
        assert_eq!(slot, (h.comp.get_chip_x(), h.comp.get_chip_y()));
        let f = h.render();
        let mid = h.phys(ay + ah / 2.0);
        let ground = f.px(h.phys(ax + 4.0), mid);
        let ink = f.count_where(
            h.phys(ax + 4.0),
            h.phys(ay + 2.0),
            h.phys(ax + aw - 4.0),
            h.phys(ay + ah - 2.0),
            |p| !Frame::near(p, ground, 60),
        );
        assert!(ink > 20, "scale {s}: the button has no label: {ink}");
        h.click(ax + aw / 2.0, ay + ah / 2.0);
        h.advance(16);
        assert_eq!((h.comp.get_actions(), h.comp.get_closes()), (1, 0));
        h.click(h.comp.get_close_x() + 8.0, h.comp.get_close_y() + 8.0);
        h.advance(16);
        assert_eq!((h.comp.get_actions(), h.comp.get_closes()), (1, 1));
        h.comp.set_action("".into());
        h.advance(16);
        h.click(ax + aw / 2.0, ay + ah / 2.0);
        assert_eq!(h.comp.get_actions(), 1, "scale {s}: nothing to press");
    }
}

/// The toast's buttons are named for a screen reader and take its default action. A labelled button has no tooltip.
/// (A scan: Slint shows accessible names only through a backend these tests do not run on.)
#[test]
fn the_toasts_buttons_have_their_role_name_and_default_action() {
    let squash = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    let chip = squash(include_str!("../../ui/tape_chip.slint"));
    for want in [
        "accessible-role: button; accessible-label: root.action; accessible-action-default => { root.action-clicked(); }",
        "accessible-role: button; accessible-label: root.close-label; accessible-action-default => { root.close(); }",
        "in property <string> close-label: \"Cancel and copy\";",
    ] {
        assert!(chip.contains(want), "the toast has {want}");
    }
    assert!(!chip.contains("tip("), "no tooltip");
    let app = squash(include_str!("../../ui/app.slint"));
    assert!(app.contains(
        "close-label: root.dict-note-action != \"\" ? \"Dismiss\" : \"Cancel and copy\";"
    ));
    let widget = squash(include_str!("../../ui/dictation_widget.slint"));
    assert!(widget.contains("close-label: \"Dismiss\";"));
}

/// The headless screenshots for the review (not a check): every face in pt-default, Peach and Tokyo Night, over a
/// dark and a light ground, at 2x. Written only when `FLARE_BLOB_SHOTS` names a folder.
#[test]
fn blob_screenshots() {
    let Some(dir) = std::env::var_os("FLARE_BLOB_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap(); // sync-ok: test screenshots
    // (name, ground, side-flat, light)
    let themes: [(&str, [u8; 3], [u8; 3], bool); 3] = [
        ("pt-default", [0x17, 0x17, 0x17], [0x1f, 0x1f, 0x1e], false),
        ("peach", [0xfb, 0xf1, 0xe9], [0xf5, 0xe6, 0xdb], true),
        ("tokyo-night", [0x1a, 0x1b, 0x26], [0x21, 0x22, 0x2e], false),
    ];
    type Ground = Option<([u8; 3], bool)>;
    let grounds: [(&str, Ground); 3] = [
        ("theme", None),
        ("dark", Some(([0x14, 0x14, 0x14], false))),
        ("light", Some(([0xff, 0xff, 0xff], true))),
    ];
    let faces: [(&str, ChipFace, bool, f32, f64); 9] = [
        ("1-silent", ChipFace::Listening, false, 0.0, 0.0),
        ("2-talk", ChipFace::Listening, false, 0.5, 0.0),
        ("3-loud", ChipFace::Listening, false, 1.0, 0.0),
        ("4-starting", ChipFace::Listening, true, 0.0, 0.0),
        ("5-working", ChipFace::Working, false, 0.0, 0.0),
        (
            "6-done-bloom",
            ChipFace::Done,
            false,
            0.0,
            tape::DONE_CYCLE_MS * 0.1,
        ),
        ("7-done", ChipFace::Done, false, 0.0, 900.0),
        ("8-kept", ChipFace::Kept, false, 0.0, 900.0),
        ("9-error", ChipFace::Error, false, 0.0, 1500.0),
    ];
    for (theme, ground, flat, light) in themes {
        for (gname, g) in grounds {
            for (fname, face, starting, level, face_ms) in faces {
                let h = chip(2.0);
                let t = h.comp.global::<Theme>();
                let c = |v: [u8; 3]| slint::Color::from_rgb_u8(v[0], v[1], v[2]);
                t.set_side_flat(c(flat));
                t.set_ground(c(ground));
                t.set_light(light);
                let (gc, gl) = g.unwrap_or((ground, light));
                h.comp.set_ground(c(gc));
                h.comp.set_light(gl);
                h.comp.set_starting(starting);
                show(&h, face, level, 1200.0, face_ms);
                h.advance(600);
                h.render()
                    .save_png(&dir.join(format!("{theme}-{gname}-{fname}.png")))
                    .unwrap();
            }
        }
    }
    // The widget's card (its window is see-through: the PNGs keep the alpha), each face in its window's size.
    use crate::dictation_widget::{face_of, set_face};
    use flare_dictation::service::{OverlayState, Tone};
    let states = [
        (
            "listening",
            OverlayState::Listening {
                text: "check the build".into(),
                level: 0.5,
                starting: false,
            },
        ),
        ("transcribing", OverlayState::Transcribing),
        ("sent", OverlayState::Sent { to: "Flare".into() }),
        (
            "warning",
            OverlayState::Note {
                message: "No agent tab to send to, copied".into(),
                tone: Tone::Warn,
            },
        ),
    ];
    for (name, state) in states {
        let f = face_of(&state);
        let (w, hgt) = if f.toast.is_empty() {
            (80, 72)
        } else {
            (320, 112)
        };
        let h = Harness::new(2.0, w, hgt, || crate::DictationWidget::new().unwrap());
        let model = std::rc::Rc::new(slint::VecModel::<crate::WidgetItem>::default());
        h.comp.set_items(slint::ModelRc::from(model.clone()));
        set_face(&h.comp, &model, &f);
        h.comp.set_win_w(w as f32);
        h.comp.set_win_h(hgt as f32);
        h.advance(600);
        h.render()
            .save_png(&dir.join(format!("widget-{name}.png")))
            .unwrap();
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Every look but the blob (rules 1690, 1691): the same chip at all eight scales, in the look's own slot
// ---------------------------------------------------------------------------------------------------------------------

/// Every look but the blob.
const FORMS: [tape::ChipLook; 8] = [
    tape::ChipLook::Lava,
    tape::ChipLook::Pill,
    tape::ChipLook::Triad,
    tape::ChipLook::Duotone,
    tape::ChipLook::Obsidian,
    tape::ChipLook::Halo,
    tape::ChipLook::Beads,
    tape::ChipLook::Ring,
];

/// Shows `face` in a form `look`, in the look's slot (the lift and reach the window hands the chip).
fn show_look(
    h: &Harness<TapeChipPreview>,
    look: tape::ChipLook,
    face: ChipFace,
    level: f32,
    now_ms: f64,
    face_ms: f64,
) {
    let reduced = h.comp.global::<Motion>().get_reduced();
    h.comp.set_lift(look.tab_lift());
    h.comp.set_reach(look.reach());
    h.comp.set_face(face.number());
    h.comp.set_blob(chip_blob(
        &tape::chip_look(
            look,
            face,
            h.comp.get_starting(),
            &BlobLevel::steady(level),
            now_ms,
            face_ms,
            reduced,
        ),
        h.comp.get_light(),
        h.scale(),
        blob_cap(look.tab_lift()),
    ));
}

/// The opaque body's centre of mass, in device pixels: its bright colour. Obsidian's middle is dark glass and its rim
/// is lit at the top and shaded at the bottom, so its opaque body is found instead as what a white ground does not
/// change.
fn body_centroid(h: &Harness<TapeChipPreview>, f: &Frame, look: tape::ChipLook) -> (f32, f32) {
    if look == tape::ChipLook::Obsidian {
        h.comp.set_ground(slint::Color::from_rgb_u8(255, 255, 255));
        let w = h.render();
        h.comp
            .set_ground(slint::Color::from_rgb_u8(GROUND[0], GROUND[1], GROUND[2]));
        let (mut sx, mut sy, mut n) = (0.0f64, 0.0f64, 0.0f64);
        for y in 0..f.h {
            for x in 0..f.w {
                let (a, b) = (f.px(x, y), w.px(x, y));
                let d: i32 = (0..3)
                    .map(|j| (i32::from(a[j]) - i32::from(b[j])).abs())
                    .sum();
                if d < 24 && !Frame::near(a, STRIPE, 3) {
                    sx += f64::from(x) + 0.5;
                    sy += f64::from(y) + 0.5;
                    n += 1.0;
                }
            }
        }
        return ((sx / n) as f32, (sy / n) as f32);
    }
    let (mut sx, mut sy, mut n) = (0.0f64, 0.0f64, 0.0f64);
    for y in 0..f.h {
        for x in 0..f.w {
            if is_body(f.px(x, y)) {
                sx += f64::from(x) + 0.5;
                sy += f64::from(y) + 0.5;
                n += 1.0;
            }
        }
    }
    ((sx / n) as f32, (sy / n) as f32)
}

/// Rule 1691: each form sits on its own fixed slot (its centre its `cap` css px above the foot, so the painted square
/// ends on it) and grows about that centre from a small drop to about 140 to 170 px (its bright colour alone, the deep
/// rim left out, measures 120 or more), at all eight scales.
#[test]
fn each_form_grows_about_its_fixed_centre_at_all_eight_scales() {
    for look in FORMS {
        for s in SCALES {
            let h = chip(s);
            let mut widths = Vec::new();
            for level in [0.0, 0.5, 1.0] {
                show_look(&h, look, ChipFace::Listening, level, 2000.0, 0.0);
                h.advance(500);
                assert_eq!(h.comp.get_chip_y(), 300.0 - look.tab_lift() - 28.0);
                assert_eq!(
                    (h.comp.get_blob_cx(), h.comp.get_blob_cy()),
                    (200.0, 300.0 - look.cap()),
                    "{look:?} scale {s}"
                );
                let f = h.render();
                let (cx, cy) = centre(&h);
                let (mx, my) = body_centroid(&h, &f, look);
                assert!(
                    (mx - cx).abs() <= 2.0 * s + 1.0 && (my - cy).abs() <= 2.0 * s + 1.0,
                    "{look:?} scale {s} level {level}: body about ({mx}, {my}), centre ({cx}, {cy})"
                );
                let (x0, _, x1, _) = f.bbox_where(0, 0, f.w, f.h, is_body).unwrap();
                widths.push((x1 + 1 - x0) as f32 / s);
            }
            // Round 5's bodies are a little wider (the page's `24 + 50 * level`, its aura bright at the ends).
            let most = if matches!(look, tape::ChipLook::Lava | tape::ChipLook::Pill) {
                170.0
            } else {
                185.0
            };
            assert!(
                widths[0] < 60.0 && widths[2] > 120.0 && widths[2] < most,
                "{look:?} scale {s}: widths {widths:?}"
            );
            assert!(widths[0] < widths[1] && widths[1] < widths[2], "{widths:?}");
        }
    }
}

/// A form's ink never reaches above its square (the grid there is untouched) and never runs past the foot.
#[test]
fn a_forms_ink_stays_in_its_square_at_all_eight_scales() {
    for look in FORMS {
        for s in SCALES {
            let h = chip(s);
            h.comp.set_face(0);
            h.advance(0);
            let without = h.render();
            show_look(&h, look, ChipFace::Listening, 1.0, 1234.0, 0.0);
            h.advance(500);
            let with = h.render();
            let top = with.h - (2.0 * look.cap() * s).ceil() as u32 - 1;
            for y in 0..top {
                for x in 0..with.w {
                    assert_eq!(
                        with.px(x, y),
                        without.px(x, y),
                        "{look:?} scale {s}: ink above the square at ({x}, {y})"
                    );
                }
            }
        }
    }
}

/// No white anywhere: the forms' glyphs are dark tinted glass painted into the body (Obsidian's, and an open Halo's,
/// a pale tint of the body), and the blob's white glyphs and their disc stay out (rule 1691). Done is mint, an error
/// ember red.
#[test]
fn the_forms_draw_tinted_glyphs_and_no_white_at_all_eight_scales() {
    for look in FORMS {
        for s in SCALES {
            let h = chip(s);
            for (face, face_ms) in [
                (ChipFace::Working, 0.0),
                (ChipFace::Done, 500.0),
                (ChipFace::Kept, 900.0),
                (ChipFace::Error, 1500.0),
            ] {
                show_look(&h, look, face, 0.0, 3000.0, face_ms);
                h.advance(400);
                let f = h.render();
                assert_eq!(
                    f.count_where(0, 0, f.w, f.h, is_white),
                    0,
                    "{look:?} scale {s}: white in {face:?}"
                );
                let (cx, cy) = centre(&h);
                let r = h.phys(10.0);
                let b = tape::chip_look(
                    look,
                    face,
                    false,
                    &BlobLevel::steady(0.0),
                    3000.0,
                    face_ms,
                    false,
                );
                let dark = flare_dictation::form::glyph_is_dark(&b);
                let ink = f.count_where(
                    cx as u32 - r,
                    cy as u32 - r,
                    cx as u32 + r,
                    cy as u32 + r,
                    |p| {
                        if dark {
                            p[0] < 90 && p[1] < 90 && p[2] < 90
                        } else {
                            p[0] > 85 && p[1] > 85 && p[2] > 85
                        }
                    },
                );
                assert!(ink > 4, "{look:?} scale {s}: no glyph in {face:?}");
            }
            // The body's colour a little inside its right edge on the centre row (Obsidian's middle is dark glass).
            let rim = |h: &Harness<TapeChipPreview>| {
                let f = h.render();
                let (_, cy) = centre(h);
                let y = cy as u32;
                let x = (0..f.w).rev().find(|&x| is_body(f.px(x, y))).unwrap();
                f.px(x - h.phys(3.0), y)
            };
            show_look(&h, look, ChipFace::Done, 0.0, 3000.0, 500.0);
            h.advance(400);
            let p = rim(&h);
            assert!(p[1] > p[0], "{look:?} scale {s}: done is mint, {p:?}");
            show_look(&h, look, ChipFace::Error, 0.0, 3000.0, 1500.0);
            h.advance(400);
            let p = rim(&h);
            assert!(p[0] > p[1] + 60, "{look:?} scale {s}: error is red, {p:?}");
        }
    }
}

/// The toast sits 8 px above the form's reach, clear of its loudest body.
#[test]
fn the_toast_sits_8px_above_a_forms_reach() {
    for look in FORMS {
        for s in [1.0_f32, 1.5, 2.0] {
            let h = chip(s);
            show_look(&h, look, ChipFace::Kept, 0.0, 0.0, 900.0);
            h.comp.set_note("That tab has closed, copied".into());
            h.advance(600);
            let toast_bottom = h.comp.get_toast_y() + h.comp.get_toast_h();
            let want = 300.0 - look.tab_lift() - look.reach() - 8.0;
            assert!(
                (toast_bottom - want).abs() <= 1.0 / s,
                "{look:?} scale {s}: toast bottom {toast_bottom} vs {want}"
            );
            // Clear of the loudest body.
            show_look(&h, look, ChipFace::Listening, 1.0, 777.0, 0.0);
            h.advance(100);
            let f = h.render();
            let (_, y0, _, _) = f.bbox_where(0, 0, f.w, f.h, is_body).unwrap();
            assert!(
                (toast_bottom * s) < y0 as f32,
                "{look:?} scale {s}: the toast overlaps the body"
            );
        }
    }
}

/// Reduced motion: a form holds still whatever the clock.
#[test]
fn reduced_motion_holds_each_form_still() {
    for look in FORMS {
        let h = chip(1.5);
        h.comp.global::<Motion>().set_reduced(true);
        show_look(&h, look, ChipFace::Listening, 0.6, 0.0, 0.0);
        h.advance(0);
        let a = h.render();
        show_look(&h, look, ChipFace::Listening, 0.6, 4321.0, 0.0);
        h.advance(390);
        assert_eq!(a.rgba, h.render().rgba, "{look:?} moved");
    }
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
            idle.count_where(left, below, idle.w, idle.h, is_body),
            0,
            "scale {s}: a chip is drawn while idle"
        );
        h.comp.set_dict_face(1);
        h.comp.set_dict_blob(chip_blob(
            &blob_look(
                ChipFace::Listening,
                false,
                &BlobLevel::new(),
                0.0,
                0.0,
                false,
            ),
            false,
            s,
            blob_cap(TAB_LIFT),
        ));
        h.advance(500);
        let on = h.render();
        let (x0, y0, x1, y1) = on
            .bbox_where(left, below, on.w, on.h, is_body)
            .unwrap_or_else(|| panic!("scale {s}: the window draws no chip"));
        let centre = (x0 + x1 + 1) as f32 / 2.0;
        let area_mid = (left + on.w) as f32 / 2.0;
        assert!(
            (centre - area_mid).abs() <= 2.0,
            "scale {s}: centre {centre}, area middle {area_mid}"
        );
        // The blob's centre is the slot's: 16 + 14 px above the terminal area's foot.
        let mid = (y0 + y1 + 1) as f32 / 2.0;
        let want = on.h as f32 - 30.0 * s;
        assert!(
            (mid - want).abs() <= 2.0,
            "scale {s}: centre row {mid}, want {want}"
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

/// A press on "Try again" and on the close button in the window reaches its callback, not the terminal under the toast.
#[test]
fn the_windows_toast_buttons_answer_a_press() {
    use crate::AppWindow;
    use std::cell::Cell;
    use std::rc::Rc;
    for s in [1.0_f32, 1.5, 3.0] {
        let h = Harness::new(s, 1000, 640, || {
            AppWindow::new().expect("the window builds")
        });
        let (again, closed, grid) = (
            Rc::new(Cell::new(0)),
            Rc::new(Cell::new(0)),
            Rc::new(Cell::new(0)),
        );
        let n = Rc::clone(&again);
        h.comp
            .on_dict_note_action_clicked(move || n.set(n.get() + 1));
        let n = Rc::clone(&closed);
        h.comp.on_dict_note_close(move || n.set(n.get() + 1));
        let n = Rc::clone(&grid);
        h.comp.on_grid_pointer(move |kind, _, _, _, _, _, _| {
            if kind == 0 {
                n.set(n.get() + 1);
            }
        });
        h.comp
            .set_dict_note("The speech engine stopped. Try again.".into());
        h.comp.set_dict_note_action("Try again".into());
        h.comp.set_dict_note_closable(true);
        h.advance(100);
        let y = h.comp.get_dict_note_action_my();
        h.click(h.comp.get_dict_note_action_mx(), y);
        h.advance(16);
        assert_eq!((again.get(), closed.get()), (1, 0), "scale {s}");
        h.click(h.comp.get_dict_note_close_mx(), y);
        h.advance(16);
        assert_eq!((again.get(), closed.get()), (1, 1), "scale {s}");
        assert_eq!(grid.get(), 0, "scale {s}: the terminal saw a press");
    }
}
