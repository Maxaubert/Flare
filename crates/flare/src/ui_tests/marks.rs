//! Mark component tests at the eight scales (Tasks 24 and 25).

use flare_agent::mark_motion::run_bar_x;
use slint::{Color, ComponentHandle, ModelRc, VecModel};

use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{MarkMotion, MarkPreview, MenusPreview, TabRow, TabSidebarPreview, Theme};

const GROUND: [u8; 4] = [23, 23, 23, 255];
const INK: [u8; 4] = [0xde, 0xda, 0xcf, 255];
const WORKING: [u8; 4] = [0xfe, 0x8f, 0x34, 255];
const QUESTION: [u8; 4] = [0x3b, 0x82, 0xf6, 255];
const FAILED: [u8; 4] = [0xff, 0x61, 0x5a, 255];
const FINISHED: [u8; 4] = [0x22, 0xc5, 0x5e, 255];
const CLAWD: [u8; 4] = [0xd7, 0x77, 0x57, 255];
const RAINBOW: [[u8; 3]; 7] = [
    [0x12, 0xce, 0xe5],
    [0x21, 0x79, 0xfa],
    [0x94, 0x5a, 0xf5],
    [0xe8, 0x4f, 0xd2],
    [0xfb, 0x7f, 0x6c],
    [0xf0, 0xa9, 0x34],
    [0xe8, 0xd0, 0x21],
];

fn col(c: [u8; 4]) -> Color {
    Color::from_rgb_u8(c[0], c[1], c[2])
}

fn harness(scale: f32) -> Harness<MarkPreview> {
    let h = Harness::new(scale, 400, 36, || MarkPreview::new().unwrap());
    h.comp.set_ink(col(INK));
    h.comp.set_ground(col(GROUND));
    set_motion(&h, MotionSet::default());
    h
}

#[derive(Clone, Copy)]
struct MotionSet {
    still: bool,
    spin: f32,
    breathe: f32,
    run: f32,
    flow: f32,
}

impl Default for MotionSet {
    fn default() -> Self {
        Self {
            still: false,
            spin: 0.0,
            breathe: 1.0,
            run: 0.5,
            flow: 0.0,
        }
    }
}

fn set_motion(h: &Harness<MarkPreview>, m: MotionSet) {
    let g = h.comp.global::<MarkMotion>();
    g.set_still(m.still);
    g.set_spin(m.spin);
    g.set_breathe(m.breathe);
    g.set_run(m.run);
    g.set_flow(m.flow);
}

fn set_rainbow(h: &Harness<MarkPreview>) {
    let stops: Vec<Color> = RAINBOW
        .iter()
        .map(|c| Color::from_rgb_u8(c[0], c[1], c[2]))
        .collect();
    h.comp
        .global::<MarkMotion>()
        .set_rainbow(ModelRc::new(VecModel::from(stops)));
}

/// A bar of `kind` (2 line, 3 run) in `state` coloured `colour`.
fn bar(scale: f32, kind: i32, state: i32, colour: [u8; 4]) -> Harness<MarkPreview> {
    let h = harness(scale);
    h.comp.set_mark_kind(kind);
    h.comp.set_mark_state(state);
    h.comp.set_mark_color(col(colour));
    h
}

/// A ring in `state` in the 16 px end box.
fn ring(scale: f32, state: i32) -> Harness<MarkPreview> {
    let h = harness(scale);
    h.comp.set_mark_kind(1);
    h.comp.set_mark_state(state);
    h
}

fn differs(p: [u8; 4]) -> bool {
    p.iter()
        .zip(GROUND.iter())
        .take(3)
        .any(|(a, b)| a.abs_diff(*b) > 30)
}

/// Any pixel that is not exactly the ground, however faint (the tangent pixels of a circle carry almost no coverage).
fn faint(p: [u8; 4]) -> bool {
    p.iter().zip(GROUND.iter()).take(3).any(|(a, b)| a != b)
}

fn bar_rows(scale: f32) -> u32 {
    (3.0 * scale).round() as u32
}

/// The y of the middle row of the bar band.
fn band_mid(f: &Frame, scale: f32) -> u32 {
    f.h - bar_rows(scale).div_ceil(2)
}

/// The box (device px) of the 16 css px end box: x0, y0, x1, y1.
fn end_box(s: f32) -> (u32, u32, u32, u32) {
    (
        (100.0 * s) as u32 - 2,
        (10.0 * s) as u32 - 2,
        (116.0 * s) as u32 + 2,
        (26.0 * s) as u32 + 2,
    )
}

fn centre_of(b: (u32, u32, u32, u32)) -> (f32, f32) {
    ((b.0 + b.2 + 1) as f32 / 2.0, (b.1 + b.3 + 1) as f32 / 2.0)
}

fn track() -> [u8; 4] {
    let mix = |g: u8, i: u8| (f32::from(g) + 0.24 * (f32::from(i) - f32::from(g))).round() as u8;
    [
        mix(GROUND[0], INK[0]),
        mix(GROUND[1], INK[1]),
        mix(GROUND[2], INK[2]),
        255,
    ]
}

#[test]
fn the_line_is_three_css_pixels_snapped_at_every_scale() {
    let want = [3u32, 4, 5, 5, 6, 7, 8, 9];
    for (s, want) in SCALES.into_iter().zip(want) {
        let h = bar(s, 2, 3, FINISHED);
        let f = h.render();
        let x = (10.0 * s) as u32;
        let is_line = |p: [u8; 4]| Frame::near(p, FINISHED, 2);
        let rows = f.count_where(x, 0, x + 1, f.h, is_line);
        assert_eq!(rows as u32, want, "scale {s}");
        assert_eq!(bar_rows(s), want, "scale {s}");
        assert!(
            Frame::near(f.px(x, f.h - want - 1), GROUND, 2),
            "the row above the line is the ground at {s}"
        );
        assert!(
            is_line(f.px(x, f.h - 1)),
            "the line sits on the foot at {s}"
        );
    }
}

#[test]
fn the_line_spans_the_tab_edge_to_edge_in_its_exact_colour() {
    for s in [1.0f32, 1.5, 2.25] {
        let h = bar(s, 2, 3, FINISHED);
        let f = h.render();
        let y = band_mid(&f, s);
        let run = f.run_len_h(y, 0, |p| p == FINISHED);
        assert_eq!(run, (150.0 * s).round() as u32, "scale {s}");
    }
}

#[test]
fn failed_is_still_and_question_breathes() {
    let s = 2.0;
    // Failed does not move with the breath.
    let h = bar(s, 2, 4, FAILED);
    let f = h.render();
    let y = band_mid(&f, s);
    let before = f.px(40, y);
    set_motion(
        &h,
        MotionSet {
            breathe: 0.0,
            ..MotionSet::default()
        },
    );
    assert_eq!(h.render().px(40, y), before);
    assert!(Frame::near(before, FAILED, 1));

    let h = bar(s, 2, 2, QUESTION);
    let at = |b: f32| {
        set_motion(
            &h,
            MotionSet {
                breathe: b,
                ..MotionSet::default()
            },
        );
        let f = h.render();
        f.px(40, band_mid(&f, s))
    };
    assert!(Frame::near(at(0.0), GROUND, 2));
    let half = [
        ((u32::from(GROUND[0]) + u32::from(QUESTION[0])) / 2) as u8,
        ((u32::from(GROUND[1]) + u32::from(QUESTION[1])) / 2) as u8,
        ((u32::from(GROUND[2]) + u32::from(QUESTION[2])) / 2) as u8,
        255,
    ];
    assert!(Frame::near(at(0.5), half, 2), "half {:?}", at(0.5));
    assert!(Frame::near(at(1.0), QUESTION, 2));
}

#[test]
fn the_run_bar_is_42_percent_wide_round_ended_and_travels() {
    let s = 2.0;
    let h = bar(s, 3, 1, WORKING);
    set_motion(
        &h,
        MotionSet {
            run: 0.5,
            ..MotionSet::default()
        },
    );
    let f = h.render();
    let mid = band_mid(&f, s);
    let top = f.h - bar_rows(s);
    let is_c = |p: [u8; 4]| Frame::near(p, WORKING, 8);
    let (x0, _, x1, _) = f
        .bbox_where(0, mid, f.w, mid + 1, is_c)
        .expect("the bar shows");
    let width = x1 - x0 + 1;
    let want_w = (0.42f32 * 300.0).round() as i64;
    assert!((i64::from(width) - want_w).abs() <= 2, "width {width}");
    let want_x = run_bar_x(0.5, 150.0) * 2.0;
    assert!((x0 as f32 - want_x).abs() <= 2.0, "x {x0} vs {want_x}");
    assert!(
        !is_c(f.px(x0, top)),
        "the left end of the top row is rounded"
    );
    assert!(
        !is_c(f.px(x1, top)),
        "the right end of the top row is rounded"
    );

    for run in [0.0f32, 1.0] {
        set_motion(
            &h,
            MotionSet {
                run,
                ..MotionSet::default()
            },
        );
        let f = h.render();
        let n = f.count_where(0, f.h - bar_rows(s), f.w, f.h, differs);
        // Only the band is inspected: the ground elsewhere is the same colour anyway.
        assert_eq!(n, 0, "no colour in the band at run {run}");
    }
}

#[test]
fn a_still_run_is_a_full_line() {
    for s in [1.0f32, 1.5, 2.25] {
        let h = bar(s, 3, 1, WORKING);
        set_motion(
            &h,
            MotionSet {
                still: true,
                run: 0.3,
                ..MotionSet::default()
            },
        );
        let f = h.render();
        let y = band_mid(&f, s);
        let run = f.run_len_h(y, 0, |p| Frame::near(p, WORKING, 1));
        assert_eq!(run, (150.0 * s).round() as u32, "scale {s}");
    }
}

#[test]
fn the_rainbow_line_shows_the_seven_colours_and_flows_one_tab_per_lap() {
    let h = bar(1.0, 2, 3, FINISHED);
    h.comp.set_mark_rainbow(true);
    set_rainbow(&h);
    let f = h.render();
    let y = band_mid(&f, 1.0);
    for (x, stop) in [0u32, 16, 33, 49, 65, 81, 98].into_iter().zip(RAINBOW) {
        let p = f.px(x, y);
        assert!(
            Frame::near(p, [stop[0], stop[1], stop[2], 255], 12),
            "x {x}: {p:?} vs {stop:?}"
        );
    }
    set_motion(
        &h,
        MotionSet {
            flow: 57.0,
            ..MotionSet::default()
        },
    );
    let g = h.render();
    for x in (57u32..150).step_by(5) {
        let moved = g.px(x, y);
        let was = f.px(x - 57, y);
        assert!(Frame::near(moved, was, 8), "x {x}: {moved:?} vs {was:?}");
    }
    set_motion(
        &h,
        MotionSet {
            flow: 114.0,
            ..MotionSet::default()
        },
    );
    let lap = h.render();
    for x in (0u32..150).step_by(7) {
        assert!(Frame::near(lap.px(x, y), f.px(x, y), 3), "lap at {x}");
    }
}

#[test]
fn the_rainbow_off_is_the_finished_colour_still() {
    let h = bar(1.0, 2, 3, FINISHED);
    h.comp.set_mark_rainbow(false);
    set_rainbow(&h);
    for flow in [0.0f32, 40.0, 100.0] {
        set_motion(
            &h,
            MotionSet {
                flow,
                ..MotionSet::default()
            },
        );
        let f = h.render();
        let y = band_mid(&f, 1.0);
        assert_eq!(f.run_len_h(y, 0, |p| p == FINISHED), 150, "flow {flow}");
    }
}

#[test]
fn the_spinner_is_a_twelve_pixel_circle_centred_in_its_slot() {
    for s in SCALES {
        let h = ring(s, 1);
        let f = h.render();
        let b = end_box(s);
        let bb = f
            .bbox_where(b.0, b.1, b.2, b.3, faint)
            .expect("the spinner shows");
        let size = (12.0 * s) as i64;
        assert!(
            ((bb.2 - bb.0 + 1) as i64 - size).abs() <= 1,
            "wide at {s}: {bb:?}"
        );
        assert!(
            ((bb.3 - bb.1 + 1) as i64 - size).abs() <= 1,
            "high at {s}: {bb:?}"
        );
        let (cx, cy) = centre_of(bb);
        assert!((cx - 108.0 * s).abs() <= 1.0, "cx {cx} at {s}");
        assert!((cy - 18.0 * s).abs() <= 1.0, "cy {cy} at {s}");
    }
}

/// The pixel on the spinner's centreline at (dx, dy) in units of the radius (5 css px) from the
/// ring's centre, measured from the ring's own pixels: a ring sits at fractional device pixels at
/// some scales, so its centre is found, not computed.
fn on_ring(f: &Frame, s: f32, dx: f32, dy: f32) -> [u8; 4] {
    let b = end_box(s);
    let bb = f
        .bbox_where(b.0, b.1, b.2, b.3, faint)
        .expect("the ring shows");
    let (cx, cy) = centre_of(bb);
    f.px(
        (cx + dx * 5.0 * s - 0.5).round() as u32,
        (cy + dy * 5.0 * s - 0.5).round() as u32,
    )
}

#[test]
fn the_spinner_arc_is_the_top_quarter_and_turns() {
    let s = 2.25;
    let h = ring(s, 1);
    let f = h.render();
    assert!(Frame::near(on_ring(&f, s, 0.0, -1.0), INK, 8), "top solid");
    assert!(
        Frame::near(on_ring(&f, s, 0.0, 1.0), track(), 6),
        "bottom track"
    );
    assert!(
        Frame::near(on_ring(&f, s, 1.0, 0.0), track(), 6),
        "right track"
    );
    assert!(
        Frame::near(on_ring(&f, s, -1.0, 0.0), track(), 6),
        "left track"
    );
    set_motion(
        &h,
        MotionSet {
            spin: 90.0,
            ..MotionSet::default()
        },
    );
    let f = h.render();
    assert!(Frame::near(on_ring(&f, s, 1.0, 0.0), INK, 8), "right solid");
    assert!(
        Frame::near(on_ring(&f, s, 0.0, -1.0), track(), 6),
        "top track"
    );
}

#[test]
fn a_still_spinner_has_two_coloured_sides() {
    let s = 2.25;
    let h = ring(s, 1);
    set_motion(
        &h,
        MotionSet {
            still: true,
            spin: 200.0,
            ..MotionSet::default()
        },
    );
    let f = h.render();
    assert!(Frame::near(on_ring(&f, s, 0.0, -1.0), INK, 8), "top solid");
    assert!(Frame::near(on_ring(&f, s, 1.0, 0.0), INK, 8), "right solid");
    assert!(
        Frame::near(on_ring(&f, s, 0.0, 1.0), track(), 6),
        "bottom track"
    );
    assert!(
        Frame::near(on_ring(&f, s, -1.0, 0.0), track(), 6),
        "left track"
    );
}

#[test]
fn the_question_dot_is_seven_pixels_and_breathes() {
    for s in SCALES {
        let h = ring(s, 2);
        let f = h.render();
        let b = end_box(s);
        let bb = f
            .bbox_where(b.0, b.1, b.2, b.3, differs)
            .expect("the dot shows");
        let size = (7.0 * s) as i64;
        assert!(
            ((bb.2 - bb.0 + 1) as i64 - size).abs() <= 1,
            "wide at {s}: {bb:?}"
        );
        assert!(
            ((bb.3 - bb.1 + 1) as i64 - size).abs() <= 1,
            "high at {s}: {bb:?}"
        );
        let (cx, cy) = centre_of(bb);
        assert!((cx - 108.0 * s).abs() <= 1.0, "cx {cx} at {s}");
        assert!((cy - 18.0 * s).abs() <= 1.0, "cy {cy} at {s}");
        set_motion(
            &h,
            MotionSet {
                breathe: 0.0,
                ..MotionSet::default()
            },
        );
        let f = h.render();
        assert!(
            f.bbox_where(b.0, b.1, b.2, b.3, differs).is_none(),
            "the dot is gone at breathe 0 ({s})"
        );
    }
}

#[test]
fn the_check_and_the_cross_are_mono_in_the_names_ink() {
    for (state, palette, limit) in [(3, FINISHED, 12.0f32), (4, FAILED, 10.0)] {
        for s in [1.0f32, 1.5, 2.25] {
            let h = ring(s, state);
            h.comp.set_mark_color(col(palette));
            let f = h.render();
            let b = end_box(s);
            let bb = f
                .bbox_where(b.0, b.1, b.2, b.3, differs)
                .expect("the glyph shows");
            assert!(
                ((bb.2 - bb.0 + 1) as f32) <= limit * s + 1.0,
                "wide at {s}: {bb:?}"
            );
            assert!(
                ((bb.3 - bb.1 + 1) as f32) <= limit * s + 1.0,
                "high at {s}: {bb:?}"
            );
            let solid = f.count_where(b.0, b.1, b.2, b.3, |p| Frame::near(p, INK, 6));
            assert!(solid > 0, "state {state} has solid ink pixels at {s}");
            let palette_px = f.count_where(b.0, b.1, b.2, b.3, |p| Frame::near(p, palette, 20));
            assert_eq!(
                palette_px, 0,
                "state {state} never wears the palette at {s}"
            );
        }
    }
}

#[test]
fn every_mark_is_centred_in_its_slot_at_every_scale() {
    for state in 1..=4 {
        for s in SCALES {
            let h = ring(s, state);
            let f = h.render();
            let b = end_box(s);
            let bb = f
                .bbox_where(b.0, b.1, b.2, b.3, differs)
                .expect("the mark shows");
            let (cx, cy) = centre_of(bb);
            assert!(
                (cx - 108.0 * s).abs() <= 1.0,
                "state {state} cx {cx} at {s}"
            );
            assert!((cy - 18.0 * s).abs() <= 1.0, "state {state} cy {cy} at {s}");
        }
    }
}

#[test]
fn the_icon_tab_corner_disc_holds_the_ring() {
    for s in [1.0f32, 1.5, 2.25, 3.0] {
        let h = ring(s, 3);
        h.comp
            .global::<Theme>()
            .set_tabs(Color::from_rgb_u8(0x30, 0x30, 0x30));
        let f = h.render();
        // The disc's centre and the check inside it.
        let (dx0, dy0, dx1, dy1) = (
            (300.0 * s) as u32,
            (10.0 * s) as u32,
            (315.0 * s).ceil() as u32,
            (25.0 * s).ceil() as u32,
        );
        let disc = f.px(dx0 + 2, (dy0 + dy1) / 2);
        assert!(
            Frame::near(disc, [0x30, 0x30, 0x30, 255], 2),
            "the disc is Theme.tabs at {s}: {disc:?}"
        );
        let bb = f
            .bbox_where(dx0, dy0, dx1, dy1, |p| {
                (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) / 3 > 120
            })
            .expect("the check shows in the disc");
        let (cx, cy) = centre_of(bb);
        assert!((cx - 307.5 * s).abs() <= 1.5, "cx {cx} at {s}");
        assert!((cy - 17.5 * s).abs() <= 1.5, "cy {cy} at {s}");
    }
}

#[test]
fn agent_icons_are_eighteen_pixels() {
    for s in [1.0f32, 1.5, 2.25] {
        let region = (
            (330.0 * s) as u32,
            0u32,
            (380.0 * s) as u32,
            (36.0 * s) as u32,
        );
        for kind in 0..5 {
            let h = harness(s);
            h.comp.set_icon_kind(kind);
            let f = h.render();
            let bb = f
                .bbox_where(region.0, region.1, region.2, region.3, differs)
                .unwrap_or_else(|| panic!("icon {kind} shows at {s}"));
            let (bx0, bx1) = (340.0 * s - 1.0, 358.0 * s + 1.0);
            let (by0, by1) = (9.0 * s - 1.0, 27.0 * s + 1.0);
            assert!(
                bb.0 as f32 >= bx0 && (bb.2 + 1) as f32 <= bx1,
                "icon {kind} fits across at {s}: {bb:?}"
            );
            assert!(
                bb.1 as f32 >= by0 && (bb.3 + 1) as f32 <= by1,
                "icon {kind} fits down at {s}: {bb:?}"
            );
            let clawd_px = f.count_where(region.0, region.1, region.2, region.3, |p| {
                Frame::near(p, CLAWD, 4)
            });
            let ink_px = f.count_where(region.0, region.1, region.2, region.3, |p| {
                Frame::near(p, INK, 10)
            });
            if kind == 1 {
                assert!(clawd_px > 0, "Clawd is orange at {s}");
                assert_eq!(ink_px, 0, "Clawd wears no ink at {s}");
                let cb = f
                    .bbox_where(region.0, region.1, region.2, region.3, |p| {
                        Frame::near(p, CLAWD, 40)
                    })
                    .unwrap();
                let (w, hgt) = (cb.2 - cb.0 + 1, cb.3 - cb.1 + 1);
                assert!(w > hgt, "Clawd is wider than tall at {s}: {w} x {hgt}");
            } else if kind == 3 {
                // The agy arch: its own colours, never the ink. A cell is 18/11 px, so at 100 % two
                // one-cell columns fall across pixel edges and blend; from 150 % every colour shows pure.
                assert_eq!(ink_px, 0, "the agy arch wears no ink at {s}");
                let shown = flare_agent::icon::AGY_COLOURS
                    .iter()
                    .filter(|hex| {
                        let c = u32::from_str_radix(&hex[1..], 16).unwrap();
                        let want = [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255];
                        f.count_where(region.0, region.1, region.2, region.3, |p| {
                            Frame::near(p, want, 6)
                        }) > 0
                    })
                    .count();
                let want = if s < 1.5 { 8 } else { 10 };
                assert!(
                    shown >= want,
                    "the agy arch shows {shown} of its colours at {s}"
                );
            } else {
                assert_eq!(clawd_px, 0, "icon {kind} is never Clawd's orange at {s}");
                assert!(ink_px > 0, "icon {kind} is the ink at {s}");
            }
        }
    }
}

/// The icon's box at (340, 9), and what of it is near `want`: its bounding box and pixel count.
fn icon_ink(f: &Frame, s: f32, want: [u8; 4], tol: u8) -> (Option<(u32, u32, u32, u32)>, usize) {
    let r = (
        (330.0 * s) as u32,
        0u32,
        (380.0 * s) as u32,
        (36.0 * s) as u32,
    );
    let pick = |p: [u8; 4]| Frame::near(p, want, tol);
    (
        f.bbox_where(r.0, r.1, r.2, r.3, pick),
        f.count_where(r.0, r.1, r.2, r.3, pick),
    )
}

/// Owner decision 2026-10-26: the icon moves by the frame the mark clock pushes, only with a motion given, and a
/// still clock draws it as it stands. The hop lifts and squashes the box, H1 shuts Clawd's eyes, O6 and O4 fade, O4
/// shrinks, and A1 paints each path of agy's arch the colour it is given. (The software renderer leaves a turn out.)
#[test]
fn agent_icons_move_by_the_pushed_frame_and_stand_still_when_stilled() {
    use flare_agent::icon_motion::{AGY_RGB, IconMotion as M};
    let s = 2.0f32;
    let draw = |kind: i32, motion: M, set: &dyn Fn(&MarkMotion)| {
        let h = harness(s);
        h.comp.set_icon_kind(kind);
        h.comp.set_icon_motion(motion.code());
        set(&h.comp.global::<MarkMotion>());
        h.render()
    };
    let hop = |g: &MarkMotion| {
        g.set_hop_y(-0.22);
        g.set_hop_sx(0.96);
        g.set_hop_sy(1.06);
    };
    let (rest, rest_n) = icon_ink(&draw(1, M::None, &|_| {}), s, CLAWD, 40);
    let rest = rest.unwrap();
    // The hop: up by a fifth of the icon (18 css px * 0.22 = 4 at 200 %: 8 device px), taller and narrower.
    let (up, _) = icon_ink(&draw(1, M::HopBlink, &hop), s, CLAWD, 40);
    let up = up.unwrap();
    assert!(rest.1 - up.1 >= 6, "{rest:?} -> {up:?}");
    assert!(
        up.2 - up.0 < rest.2 - rest.0,
        "narrower: {rest:?} -> {up:?}"
    );
    assert!(up.3 - up.1 > rest.3 - rest.1, "taller: {rest:?} -> {up:?}");
    // The landing: squashed, wider and shorter (an even shrink would be narrower too).
    let land = |g: &MarkMotion| {
        g.set_hop_sx(1.08);
        g.set_hop_sy(0.88);
    };
    let (down, _) = icon_ink(&draw(1, M::HopBlink, &land), s, CLAWD, 40);
    let down = down.unwrap();
    assert!(
        down.2 - down.0 > rest.2 - rest.0,
        "wider: {rest:?} -> {down:?}"
    );
    assert!(
        down.3 - down.1 < rest.3 - rest.1,
        "shorter: {rest:?} -> {down:?}"
    );
    // The same frame with no motion given, or with the clock stood, is the icon at rest.
    assert_eq!(
        icon_ink(&draw(1, M::None, &hop), s, CLAWD, 40).0,
        Some(rest)
    );
    let stood = |g: &MarkMotion| {
        hop(g);
        g.set_still(true);
        g.set_blink(true);
    };
    assert_eq!(
        icon_ink(&draw(1, M::HopBlink, &stood), s, CLAWD, 40),
        (Some(rest), rest_n)
    );
    // The blink fills both eyes in Clawd's colour, only with H1.
    let shut = |g: &MarkMotion| g.set_blink(true);
    let (_, shut_n) = icon_ink(&draw(1, M::HopBlink, &shut), s, CLAWD, 40);
    let eye = (2.0 * 18.0 / 17.0 * s) as usize; // a cell is 1.02 x 2.04 of 17 units
    assert!(shut_n >= rest_n + 2 * eye, "{rest_n} -> {shut_n}");
    assert_eq!(icon_ink(&draw(1, M::Hop, &shut), s, CLAWD, 40).1, rest_n);
    // O6's fade: the ink is drawn at 0.55, so no pixel is the full ink any more.
    let faded = |g: &MarkMotion| g.set_fade(0.55);
    assert!(icon_ink(&draw(2, M::None, &faded), s, INK, 10).1 > 0);
    assert_eq!(icon_ink(&draw(2, M::SpinFade, &faded), s, INK, 10).1, 0);
    // O4: smaller and fainter.
    let small = |g: &MarkMotion| {
        g.set_grow(0.82);
        g.set_grow_alpha(0.7);
    };
    let (big, _) = icon_ink(&draw(2, M::None, &small), s, INK, 120);
    let (little, _) = icon_ink(&draw(2, M::Breathe, &small), s, INK, 120);
    let (big, little) = (big.unwrap(), little.unwrap());
    assert!(
        little.2 - little.0 + 4 <= big.2 - big.0,
        "{big:?} -> {little:?}"
    );
    // A1: every path wears the colour pushed for it; still, the arch is its own colours again.
    let one = AGY_RGB[5];
    let red = |g: &MarkMotion| {
        let c = Color::from_rgb_u8(one.0, one.1, one.2);
        g.set_agy_flow(ModelRc::new(VecModel::from(vec![c; 10])));
    };
    let want = [one.0, one.1, one.2, 255];
    let (_, flow_n) = icon_ink(&draw(3, M::RainbowFlow, &red), s, want, 6);
    let (_, own_n) = icon_ink(&draw(3, M::None, &red), s, want, 6);
    assert!(flow_n > 3 * own_n, "{own_n} -> {flow_n}");
    let red_still = |g: &MarkMotion| {
        red(g);
        g.set_still(true);
    };
    assert_eq!(
        icon_ink(&draw(3, M::RainbowFlow, &red_still), s, want, 6).1,
        own_n
    );
}

/// Owner 2026-11-13 ("keep squash, snap to pixels"): every frame of H1's hop at the shipped scales draws Clawd in a box
/// on whole device pixels. Two frames whose box has the same size draw the same pixels, only moved by whole device
/// pixels (a box on a fraction smears and wobbles), and the squash never makes Clawd narrower than it allows.
#[test]
fn every_frame_of_the_hop_draws_clawd_on_whole_device_pixels() {
    use flare_agent::icon::CLAWD_FEET;
    use flare_agent::icon_motion::{HOP_MS, IconMotion as M, hop_at, icon_box};
    use std::collections::HashMap;
    for s in [1.0f32, 1.25, 1.5, 2.0, 2.25] {
        let h = harness(s);
        h.comp.set_icon_kind(1);
        let (rest_bb, _) = icon_ink(&h.render(), s, CLAWD, 40);
        let rest_bb = rest_bb.unwrap_or_else(|| panic!("Clawd shows at {s}"));
        let rest_w = rest_bb.2 - rest_bb.0 + 1;
        h.comp.set_icon_motion(M::HopBlink.code());
        // The pixels the squash may take off the box's width, and one for the edge's blend.
        let give = ((18.0 * s).round() - (18.0 * s * 0.96).round()) as u32 + 1;
        // Each box size, with the first frame that drew it and its pixels.
        type Drawn = (u64, Vec<[u8; 4]>);
        let mut seen: HashMap<(u32, u32), Drawn> = HashMap::new();
        for ms in (0..HOP_MS).step_by(16) {
            let (rise, sx, sy) = hop_at(ms);
            let g = h.comp.global::<MarkMotion>();
            g.set_hop_y(rise);
            g.set_hop_sx(sx);
            g.set_hop_sy(sy);
            let f = h.render();
            let (bb, _) = icon_ink(&f, s, CLAWD, 40);
            let bb = bb.unwrap_or_else(|| panic!("Clawd shows at {ms} ms, {s}"));
            assert!(
                bb.2 - bb.0 + 1 + give >= rest_w,
                "{ms} ms at {s}: {bb:?}, rest {rest_bb:?}"
            );
            // On the ground the squash keeps Clawd's feet on the rest line (to the pixel the art's edge blends into).
            if rise == 0.0 {
                assert!(
                    bb.3.abs_diff(rest_bb.3) <= 1,
                    "{ms} ms at {s}: the feet stay put, {bb:?} {rest_bb:?}"
                );
            }
            let (left, top, w, hgt) =
                icon_box((340.0, 9.0), 18.0, s, (sx, sy, rise), Some(CLAWD_FEET));
            let (left, top, w, hgt) = (left as u32, top as u32, w as u32, hgt as u32);
            let mut crop = Vec::new();
            for y in top - 2..top + hgt + 2 {
                for x in left - 2..left + w + 2 {
                    crop.push(f.px(x, y));
                }
            }
            match seen.get(&(w, hgt)) {
                // The same pixels, to the renderer's rounding (one level of a channel at 150 % and 225 %).
                Some((first, want)) => assert!(
                    want.iter().zip(&crop).all(|(a, b)| Frame::near(*a, *b, 2)),
                    "{ms} ms at {s} draws a {w} x {hgt} box unlike {first} ms did"
                ),
                None => {
                    seen.insert((w, hgt), (ms, crop));
                }
            }
        }
        assert!(seen.len() > 2, "the hop squashes and stretches at {s}");
    }
}

#[test]
fn the_still_set_stills_everything() {
    let busy = MotionSet {
        still: true,
        spin: 200.0,
        breathe: 0.3,
        run: 0.7,
        flow: 40.0,
    };
    let calm = MotionSet {
        still: true,
        spin: 0.0,
        breathe: 1.0,
        run: 0.0,
        flow: 0.0,
    };
    let cases: [(i32, i32, bool); 8] = [
        (1, 1, false),
        (1, 2, false),
        (1, 3, false),
        (1, 4, false),
        (3, 1, false),
        (2, 2, false),
        (2, 3, true),
        (2, 4, false),
    ];
    for (kind, state, rainbow) in cases {
        let h = bar(2.0, kind, state, WORKING);
        h.comp.set_mark_rainbow(rainbow);
        set_rainbow(&h);
        set_motion(&h, busy);
        let a = h.render();
        set_motion(&h, calm);
        let b = h.render();
        assert_eq!(
            a.rgba, b.rgba,
            "kind {kind} state {state} rainbow {rainbow}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Task 25: the marks on the sidebar's rows, and the failed tip.
// ---------------------------------------------------------------------------------------------

const ACCENT: [u8; 4] = [0xfe, 0x8f, 0x34, 255];

#[derive(Clone, Copy)]
struct Tab {
    active: bool,
    kind: i32,
    state: i32,
    colour: [u8; 4],
    rainbow: bool,
    agent: i32,
    settings: bool,
    loading: bool,
}

impl Default for Tab {
    fn default() -> Self {
        Self {
            active: false,
            kind: 0,
            state: 0,
            colour: WORKING,
            rainbow: false,
            agent: 0,
            settings: false,
            loading: false,
        }
    }
}

fn tab_row(i: usize, t: &Tab) -> TabRow {
    TabRow {
        id: format!("t{i}").into(),
        label: format!("tab {i}").into(),
        tip: format!("C:\\work\\t{i}").into(),
        folder: format!("~\\work\\t{i}").into(),
        active: t.active,
        loading: t.loading,
        kept: true,
        mark_kind: t.kind,
        mark_color: col(t.colour),
        mark_state: t.state,
        mark_rainbow: t.rainbow,
        agent: t.agent,
        settings: t.settings,
        prog: -1.0,
        ..TabRow::default()
    }
}

macro_rules! set_any_motion {
    ($h:expr, $m:expr) => {{
        let m: MotionSet = $m;
        let g = $h.comp.global::<MarkMotion>();
        g.set_still(m.still);
        g.set_spin(m.spin);
        g.set_breathe(m.breathe);
        g.set_run(m.run);
        g.set_flow(m.flow);
    }};
}

fn is_bright(p: [u8; 4]) -> bool {
    (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) / 3 > 90
}

fn dv(s: f32, css: f32) -> u32 {
    (css * s).round() as u32
}

fn count_near(f: &Frame, b: (u32, u32, u32, u32), want: [u8; 4], tol: u8) -> usize {
    f.count_where(b.0, b.1, b.2, b.3, |p| Frame::near(p, want, tol))
}

// The sidebar -------------------------------------------------------------------------------

fn side(s: f32, tabs: &[Tab]) -> Harness<TabSidebarPreview> {
    let rows: Vec<TabRow> = tabs
        .iter()
        .enumerate()
        .map(|(i, t)| tab_row(i, t))
        .collect();
    let h = Harness::new(s, 700, 500, move || {
        let c = TabSidebarPreview::new().unwrap();
        c.set_rows(ModelRc::new(VecModel::from(rows)));
        c
    });
    set_any_motion!(h, MotionSet::default());
    h.advance(0);
    h
}

#[test]
fn the_sidebar_row_has_the_bar_clipped_by_its_corners_and_the_ring_at_its_end() {
    for s in [1.0f32, 1.5, 2.25] {
        let h = side(
            s,
            &[
                Tab {
                    kind: 3,
                    state: 1,
                    ..Tab::default()
                },
                Tab {
                    kind: 1,
                    state: 3,
                    colour: FINISHED,
                    ..Tab::default()
                },
            ],
        );
        // Still, the run is a full line: its ends meet the card's corners.
        set_any_motion!(
            h,
            MotionSet {
                still: true,
                ..MotionSet::default()
            }
        );
        let f = h.render();
        // Row 0: css y 50..96, x 8..212.
        let bottom = dv(s, 96.0);
        let rows = bar_rows(s);
        let xin = dv(s, 20.0);
        let inside = f.px(xin, bottom - 1);
        assert!(
            Frame::near(inside, WORKING, 3),
            "bar inside the card {inside:?} at {s}"
        );
        let top_of_band = f.px(xin, bottom - rows);
        assert!(
            Frame::near(top_of_band, WORKING, 3),
            "band is {rows} rows at {s}"
        );
        let above = f.px(xin, bottom - rows - 1);
        assert!(
            !Frame::near(above, WORKING, 20),
            "band stops at {rows} rows at {s}"
        );
        // The corner pixels are exactly what the same card shows without a mark.
        let bare = side(s, &[Tab::default(), Tab::default()]).render();
        for x in [dv(s, 8.0), dv(s, 9.0), dv(s, 212.0) - 1, dv(s, 211.0) - 1] {
            for y in [bottom - 1, bottom - rows] {
                assert_eq!(
                    f.px(x, y),
                    bare.px(x, y),
                    "no bar pixel outside the rounded corner at ({x}, {y}) at {s}"
                );
            }
        }
        // And the bar does reach the curve's end.
        let reach = f.px(dv(s, 8.0) + dv(s, 9.0), bottom - 1);
        assert!(
            Frame::near(reach, WORKING, 3),
            "the bar reaches {reach:?} at {s}"
        );
        // Row 1: css y 100..146; the check sits in the end box (css x 186..204).
        let b = (dv(s, 184.0), dv(s, 102.0), dv(s, 206.0), dv(s, 144.0));
        let bb = f
            .bbox_where(b.0, b.1, b.2, b.3, is_bright)
            .expect("the check shows at the end");
        let (cx, cy) = centre_of(bb);
        assert!((cx - 195.0 * s).abs() <= 1.5, "check cx {cx} at {s}");
        assert!((cy - 123.0 * s).abs() <= 1.5, "check cy {cy} at {s}");
    }
}

fn icon_counts(f: &Frame, r: (u32, u32, u32, u32)) -> (usize, usize) {
    (count_near(f, r, CLAWD, 4), count_near(f, r, INK, 10))
}

#[test]
fn the_agent_icon_follows_the_agent() {
    let tabs = [
        Tab {
            agent: 0,
            ..Tab::default()
        },
        Tab {
            agent: 1,
            ..Tab::default()
        },
        Tab {
            agent: 2,
            ..Tab::default()
        },
        Tab {
            settings: true,
            ..Tab::default()
        },
    ];
    for s in [1.0f32, 1.5, 2.25] {
        // The icon band, css x 8..54 of each 46 px row; the front tab's icon too.
        for active in [false, true] {
            let mut t = tabs;
            t[1].active = active;
            let f = side(s, &t).render();
            for i in 0..4usize {
                let y0 = 50.0 + 50.0 * i as f32;
                let reg = (dv(s, 20.0), dv(s, y0 + 4.0), dv(s, 42.0), dv(s, y0 + 42.0));
                let (clawd, ink) = icon_counts(&f, reg);
                if i == 1 {
                    assert!(clawd > 0, "Clawd stays orange (active {active}) at {s}");
                    assert_eq!(ink, 0, "Clawd wears no ink (active {active}) at {s}");
                } else {
                    assert_eq!(clawd, 0, "icon {i} is not Clawd at {s}");
                    assert!(ink > 0, "icon {i} wears the ink at {s}");
                }
            }
        }
    }
}

// The tip -------------------------------------------------------------------

#[test]
fn a_failed_tip_has_two_lines() {
    // Placement (beside the tab) is M3's TipHost rule and does not change; this is the box.
    let one = Harness::new(1.0, 400, 300, || MenusPreview::new().unwrap());
    one.comp.set_tip_text("C:\\a".into());
    one.comp.set_tip_visible(true);
    one.advance(200);
    let two = Harness::new(1.0, 400, 300, || MenusPreview::new().unwrap());
    two.comp.set_tip_text("C:\\a\nFailed: rate limit".into());
    two.comp.set_tip_visible(true);
    two.advance(200);
    let grow = two.comp.get_tip_h() - one.comp.get_tip_h();
    assert!(
        (10.0..=24.0).contains(&grow),
        "the box grows by about one line: {} vs {}",
        two.comp.get_tip_h(),
        one.comp.get_tip_h()
    );
    assert!(two.comp.get_tip_w() >= one.comp.get_tip_w());
    // Two lines are drawn: two runs of rows holding ink inside the bubble.
    let f = two.render();
    let (bx, by) = (20u32, 20u32);
    let (bw, bh) = (two.comp.get_tip_w() as u32, two.comp.get_tip_h() as u32);
    let mut lines = 0;
    let mut prev = false;
    for y in by + 3..by + bh - 3 {
        let ink = f.count_where(bx + 6, y, bx + bw - 6, y + 1, is_bright) > 0;
        if ink && !prev {
            lines += 1;
        }
        prev = ink;
    }
    assert_eq!(lines, 2, "two separate text lines");
}

// The one clock and the empty state ---------------------------------------------------------

fn accent_near(f: &Frame, x: f32, y: f32) -> bool {
    let (x, y) = (x.round() as i64, y.round() as i64);
    (-1..=1).any(|dy| {
        (-1..=1).any(|dx| {
            let (px, py) = (x + dx, y + dy);
            px >= 0
                && py >= 0
                && (px as u32) < f.w
                && (py as u32) < f.h
                && Frame::near(f.px(px as u32, py as u32), ACCENT, 40)
        })
    })
}

#[test]
fn the_loading_ring_uses_the_one_clock() {
    let s = 2.25;
    let h = side(
        s,
        &[
            Tab {
                active: true,
                ..Tab::default()
            },
            Tab {
                loading: true,
                ..Tab::default()
            },
        ],
    );
    // Row 1's end box: css x 186..204, y 114..132.
    let (cx, cy) = (195.0 * s, 123.0 * s);
    let rad = 3.75 * s;
    let probe = |m: MotionSet| {
        set_any_motion!(h, m);
        let f = h.render();
        (
            accent_near(&f, cx, cy - rad),
            accent_near(&f, cx + rad, cy),
            accent_near(&f, cx, cy + rad),
            accent_near(&f, cx - rad, cy),
        )
    };
    // (top, right, bottom, left)
    assert_eq!(
        probe(MotionSet::default()),
        (true, false, false, false),
        "spin 0 puts the arc on top"
    );
    assert_eq!(
        probe(MotionSet {
            spin: 90.0,
            ..MotionSet::default()
        }),
        (false, true, false, false),
        "spin 90 puts the arc on the right"
    );
    assert_eq!(
        probe(MotionSet {
            still: true,
            spin: 200.0,
            ..MotionSet::default()
        }),
        (true, true, false, false),
        "still gives the two-sided arc"
    );
}

#[test]
fn no_mark_is_drawn_for_an_empty_state() {
    for s in [1.0f32, 2.0] {
        let stale = Tab {
            state: 3,
            ..Tab::default()
        };
        // A stale state with kind 0 renders exactly what an unmarked tab renders.
        let a = side(s, &[Tab::default(), stale]).render();
        let b = side(s, &[Tab::default(), Tab::default()]).render();
        assert_eq!(a.rgba, b.rgba, "kind 0 draws nothing at {s}");
    }
}

#[test]
fn every_mark_works_at_the_eight_scales() {
    for s in SCALES {
        let h = side(
            s,
            &[
                Tab {
                    active: true,
                    ..Tab::default()
                },
                Tab {
                    kind: 1,
                    state: 1,
                    agent: 1,
                    ..Tab::default()
                },
                Tab {
                    kind: 2,
                    state: 3,
                    colour: FINISHED,
                    ..Tab::default()
                },
            ],
        );
        let f = h.render();
        // The ring: 12 css px, centred in row 1's end box (css x 186..204, y 114..132).
        let b = (dv(s, 185.0), dv(s, 104.0), dv(s, 205.0), dv(s, 140.0));
        let card = f.px(b.0, b.1);
        let bb = f
            .bbox_where(b.0, b.1, b.2, b.3, |p| !Frame::near(p, card, 3))
            .expect("the ring shows");
        let size = 12.0 * s;
        assert!(
            ((bb.2 - bb.0 + 1) as f32 - size).abs() <= 1.0,
            "ring wide at {s}: {bb:?}"
        );
        assert!(
            ((bb.3 - bb.1 + 1) as f32 - size).abs() <= 1.0,
            "ring high at {s}: {bb:?}"
        );
        let (cx, cy) = centre_of(bb);
        assert!((cx - 195.0 * s).abs() <= 1.5, "ring cx at {s}");
        assert!((cy - 123.0 * s).abs() <= 1.5, "ring cy at {s}");
        // The bar: bar_rows tall along the foot of row 2 (css y 150..196, a whole device pixel at every scale).
        let bottom = dv(s, 196.0);
        let top = bottom - bar_rows(s);
        let xm = dv(s, 110.0);
        assert_eq!(
            f.run_len_v(xm, top, |p| p == FINISHED),
            bottom - top,
            "bar rows at {s}"
        );
        assert!(
            !Frame::near(f.px(xm, top - 1), FINISHED, 2),
            "the row above the bar at {s}"
        );
        // Clawd: within 18 css px, centred in the icon band.
        let reg = (dv(s, 20.0), dv(s, 104.0), dv(s, 42.0), dv(s, 142.0));
        let cb = f
            .bbox_where(reg.0, reg.1, reg.2, reg.3, |p| Frame::near(p, CLAWD, 40))
            .expect("Clawd shows");
        assert!(
            ((cb.2 - cb.0 + 1) as f32) <= 18.0 * s + 1.0
                && ((cb.3 - cb.1 + 1) as f32) <= 18.0 * s + 1.0,
            "Clawd fits 18 css px at {s}: {cb:?}"
        );
        let (ccx, ccy) = centre_of(cb);
        assert!(
            (ccx - 31.0 * s).abs() <= 2.0 * s.max(1.0),
            "Clawd cx at {s}"
        );
        assert!(
            (ccy - 123.0 * s).abs() <= 2.0 * s.max(1.0),
            "Clawd cy at {s}"
        );
    }
}
