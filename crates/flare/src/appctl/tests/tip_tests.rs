//! The tooltip in the real window (rule 1591): raised grey, with an arrow at the item's centre on all four sides and at the
//! window's edges, and never in the pointer's way. With `FLARE_TIP_SHOTS=<folder>` the screenshot test saves one tip on
//! each side and one held in at the window's edge, in the default dark theme, in a light one (`paper-`) and in a dark one
//! whose ground is close to the fill (`nord-`).

use super::launcher_tests::{more_mid, web_page};
use super::quickview_tests::{StripAt, lit, live_strip, rest};
use super::*;
use crate::ui_harness::{Frame, SCALES};

const FILL: [u8; 4] = [0x2e, 0x2d, 0x2b, 0xff];
const INK: [u8; 4] = [0xf0, 0xed, 0xe8, 0xff];
/// Half of the step from the default ground (`Theme.ground`) up to the fill: nearer than this is the bubble, not the window.
const HALF_STEP: u8 = 11;

/// A window with one live tab and the sidebar collapsed (a full-width terminal).
fn window(scale: f32) -> Fx {
    let f = fx_with(Opts {
        saved: vec![("C:\\a", None)],
        scale,
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.wait_made("C:\\a");
    f.ctl.borrow_mut().refresh();
    f
}

/// The middle and the width of the fill's run across the arrow, `out` css px out of the bubble toward the item, in css
/// px along the bubble's edge. None when none of the fill is there.
fn arrow_run(f: &Fx, frame: &Frame, out: f32) -> Option<(f32, f32)> {
    let c = &f.h.comp;
    let s = f.h.scale();
    let (x, y, w, h) = (c.get_tip_x(), c.get_tip_y(), c.get_tip_w(), c.get_tip_h());
    let upright = c.get_tip_side() < 2;
    let across = match c.get_tip_side() {
        0 => y - out,
        1 => y + h + out,
        2 => x - out,
        _ => x + w + out,
    };
    let across = (across * s).floor() as u32;
    let (from, to) = if upright { (x, x + w) } else { (y, y + h) };
    let hits: Vec<u32> = ((from * s) as u32..(to * s) as u32)
        .filter(|p| {
            let px = if upright {
                frame.px(*p, across)
            } else {
                frame.px(across, *p)
            };
            Frame::near(px, FILL, HALF_STEP)
        })
        .collect();
    let (a, b) = (*hits.first()? as f32, *hits.last()? as f32 + 1.0);
    Some(((a + b) / 2.0 / s, (b - a) / s))
}

/// Rule 1591: the bubble is raised grey with light words, and its arrow, 6 px out and 12 px at its base, points at the item's
/// centre on every side, with the item in the middle of the window and at each of its edges, at every scale.
#[test]
fn the_arrow_points_at_the_item_on_every_side_at_every_scale() {
    use flare_tabs::tip_place::TipSide::{Above, Below, Left, Right};
    for scale in SCALES {
        let f = window(scale);
        let win = f.h.comp.window().size();
        let (vw, vh) = (win.width as f32 / scale, win.height as f32 / scale);
        let (w, h) = (32.0, 28.0);
        let places = [
            (Below, 0, (400.0, 300.0)),
            (Above, 1, (400.0, 300.0)),
            (Right, 2, (400.0, 300.0)),
            (Left, 3, (400.0, 300.0)),
            // Held in by the window's edges: the bubble's middle is not the item's.
            (Below, 0, (vw - w, 60.0)),
            (Below, 0, (0.0, 60.0)),
            (Above, 1, (vw - w, 300.0)),
            (Right, 2, (300.0, 0.0)),
            (Left, 3, (500.0, vh - h)),
        ];
        for (prefer, side, (x, y)) in places {
            f.ctl.borrow_mut().tip_request_toward(
                "A name long enough",
                x,
                y,
                w,
                h,
                TipKind::Name,
                Some(prefer),
            );
            rest(&f);
            let c = &f.h.comp;
            assert!(c.get_tip_visible());
            assert_eq!(c.get_tip_side(), side);
            let frame = f.h.render();
            let at = |x: f32, y: f32| frame.px((x * scale) as u32, (y * scale) as u32);
            let what = format!("{scale} {prefer:?} {x} {y}");
            let (tx, ty) = (c.get_tip_x(), c.get_tip_y());
            assert!(
                Frame::near(at(tx + c.get_tip_w() / 2.0, ty + 2.5), FILL, 1),
                "{what}: the fill"
            );
            let ink = frame.count_where(
                f.h.phys(tx + 8.0),
                f.h.phys(ty + 4.0),
                f.h.phys(tx + c.get_tip_w() - 8.0),
                f.h.phys(ty + c.get_tip_h() - 4.0),
                |p| Frame::near(p, INK, 40),
            );
            assert!(ink > 20, "{what}: light words ({ink})");
            let centre = if side < 2 { x + w / 2.0 } else { y + h / 2.0 };
            let (near, base) = arrow_run(&f, &frame, 0.6).expect("the arrow's base");
            let (mid, half) = arrow_run(&f, &frame, 3.0).expect("the arrow's middle");
            assert!((near - centre).abs() <= 1.0, "{what}: {near} for {centre}");
            assert!((mid - centre).abs() <= 1.0, "{what}: {mid} for {centre}");
            assert!((9.0..=12.5).contains(&base), "{what}: base {base}");
            assert!((4.0..=8.0).contains(&half), "{what}: middle {half}");
            assert!(
                arrow_run(&f, &frame, 8.0).is_none(),
                "{what}: 4 px of air before the item"
            );
            f.ctl.borrow_mut().clear_tip();
            f.h.advance(200);
        }
    }
}

/// Rule 1591: a tip never slides in from where the last one was. Its first frames, while it still fades in, change the
/// same pixels as the settled tip, all of them at the new item.
#[test]
fn a_tip_appears_at_its_item_and_never_slides_from_the_last_one() {
    use flare_tabs::tip_place::TipSide::{Above, Below, Left, Right};
    for scale in [1.0_f32, 1.5] {
        for prefer in [Below, Above, Right, Left] {
            let f = window(scale);
            let c = &f.h.comp;
            let show = |text: &str, x: f32, y: f32| {
                f.ctl.borrow_mut().tip_request_toward(
                    text,
                    x,
                    y,
                    32.0,
                    28.0,
                    TipKind::Name,
                    Some(prefer),
                );
                f.clock.set(f.clock.get() + 1001);
                f.ctl.borrow_mut().tick();
                assert!(c.get_tip_visible());
            };
            show("The first name", 200.0, 120.0);
            f.h.advance(300);
            f.h.render();
            f.ctl.borrow_mut().clear_tip();
            f.h.advance(300);
            let empty = f.h.render();
            // The box of the pixels that differ from the window without a tip, in device px. The fill is only some 20
            // levels off the ground, so the early frames of the fade differ by very little: any change counts.
            let drawn = |frame: &Frame| {
                let mut b: Option<(u32, u32, u32, u32)> = None;
                for y in 0..frame.h {
                    for x in 0..frame.w {
                        if !Frame::near(frame.px(x, y), empty.px(x, y), 0) {
                            let (l, t, r, o) = b.unwrap_or((x, y, x, y));
                            b = Some((l.min(x), t.min(y), r.max(x), o.max(y)));
                        }
                    }
                }
                b
            };
            show("Another", 520.0, 330.0);
            let mut early = Vec::new();
            for _ in 0..3 {
                f.h.advance(16);
                early.push(drawn(&f.h.render()));
            }
            f.h.advance(300);
            let settled = drawn(&f.h.render()).expect("the tip");
            assert!(early.iter().any(Option::is_some), "a frame in the fade");
            for (n, b) in early.into_iter().enumerate() {
                let Some(b) = b else { continue };
                let off = [
                    b.0.abs_diff(settled.0),
                    b.1.abs_diff(settled.1),
                    b.2.abs_diff(settled.2),
                    b.3.abs_diff(settled.3),
                ];
                assert!(
                    off.iter().all(|d| *d <= 1),
                    "{scale} {prefer:?} frame {n}: {b:?}, settled {settled:?}"
                );
            }
        }
    }
}

/// Rules 1590 and 1591: a tip drawn right over the strip takes no hover and no press: the logo under it is lit and is
/// picked.
#[test]
fn the_tip_never_takes_the_pointer() {
    let f = live_strip(1.0);
    let s = StripAt::of(&f);
    let plain = s.fill(&f, &f.h.render(), 1);
    let c = &f.h.comp;
    let over = || {
        c.set_tip_text("A tip over the whole strip and its logos".into());
        c.set_tip_x(s.x);
        c.set_tip_y(s.y);
        c.set_tip_side(1);
        c.set_tip_arrow(s.w / 2.0);
        c.set_tip_visible(true);
        f.h.advance(200);
    };
    over();
    assert!(c.get_tip_w() > s.w, "it covers the strip");
    let (x, y) = (s.left(1) + s.cell / 2.0, s.y + 11.0);
    f.h.move_to(x, y);
    f.h.advance(0);
    // The request of the logo under the tip took the tip away: the pointer got through. The logo is lit. A logo is an
    // icon, so since rule 1770 its own tip may already show in its place.
    assert!(
        !c.get_tip_visible()
            || c.get_tip_text().as_str() != "A tip over the whole strip and its logos"
    );
    f.h.advance(200);
    assert!(lit(s.fill(&f, &f.h.render(), 1), plain));
    over();
    f.h.click(x, y);
    f.h.advance(0);
    assert_eq!(f.ctl.borrow().quick_ai().as_str(), "codex");
}

/// Rule 2085: a recent folder's tip stands beside its row and covers no other row.
#[test]
fn a_recent_folders_tip_is_right_of_its_row() {
    for scale in [1.0, 1.5] {
        let f = fx_with(Opts {
            scale,
            ..Opts::default()
        });
        f.start_restore_and_wait();
        for path in ["C:\\a", "C:\\b", "C:\\c"] {
            let id = f.ctl.borrow_mut().open_folder(path);
            f.ctl.borrow_mut().request_close(&id);
        }
        let c = &f.h.comp;
        assert_eq!(c.get_front_kind(), 2, "the start screen");
        assert!(c.get_places().row_count() >= 3);
        // The list has risen into its place.
        f.h.advance(500);
        // `ui/start.slint`: the rows are 36 px high, 38 px apart, in a column of 340 px in the middle.
        let mid = c.get_start_x() + c.get_start_w() / 2.0;
        let top = |i: f32| c.get_start_new_y() + 57.0 + i * 38.0;
        for i in [0.0, 1.0] {
            f.h.move_to(mid, top(i) + 18.0);
            f.h.advance(0);
            rest(&f);
            assert!(c.get_tip_visible(), "row {i} at {scale}");
            assert_eq!(c.get_tip_side(), 2, "right of row {i} at {scale}");
            assert!(c.get_tip_x() >= mid + 170.0, "clear of the list");
            let (y, h) = (c.get_tip_y(), c.get_tip_h());
            assert!(
                (y + h / 2.0 - (top(i) + 18.0)).abs() <= 1.5,
                "level with row {i}: {y} {h}"
            );
        }
    }
}

/// The tips that show in real places (rule 1591), for a person to look at.
#[test]
fn screenshots_of_the_tips() {
    let Ok(dir) = std::env::var("FLARE_TIP_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the folder"); // sync-ok: test code only, never the app
    let shot = |f: &Fx, at: (f32, f32), side: i32, name: &str| {
        f.h.move_to(at.0, at.1);
        f.h.advance(0);
        rest(f);
        assert!(f.h.comp.get_tip_visible(), "{name}");
        assert_eq!(f.h.comp.get_tip_side(), side, "{name}");
        f.h.render()
            .save_png(&dir.join(format!("{name}.png")))
            .unwrap();
    };
    // The window in a preset's colours.
    let wear = |f: &Fx, theme_id: &str| {
        let look = crate::chrome_apply::look_named(theme_id);
        crate::chrome_apply::apply_chrome(&f.h.comp, &look);
    };
    for (theme, pre) in [
        (flare_theme::preset::HOST_DEFAULT_THEME, ""),
        ("paper", "paper-"),
        ("nord", "nord-"),
    ] {
        let f = live_strip(2.0);
        wear(&f, theme);
        let s = StripAt::of(&f);
        for (k, name) in [(0, "above-claude"), (1, "above-codex"), (2, "above-agy")] {
            let at = (s.left(k) + s.cell / 2.0, s.y + 11.0);
            shot(&f, at, 1, &format!("{pre}{name}"));
        }
        shot(&f, (100.0, 112.0), 2, &format!("{pre}right-sidebar-row"));
        let f = window(2.0);
        wear(&f, theme);
        let vw = f.h.comp.window().size().width as f32 / 2.0;
        shot(&f, (vw - 130.0, 18.0), 0, &format!("{pre}below-cog"));
        // The cog's place again, with words too long for the room the edge leaves.
        f.ctl.borrow_mut().tip_request_toward(
            "Settings, with a name too long to be centred here",
            vw - 146.0,
            4.0,
            32.0,
            28.0,
            TipKind::Name,
            None,
        );
        rest(&f);
        f.h.render()
            .save_png(&dir.join(format!("{pre}below-held-in-at-the-edge.png")))
            .unwrap();
        let (f, _h, _) = live(Opts {
            scale: 2.0,
            ..Opts::default()
        });
        wear(&f, theme);
        let _ = web_page(&f, "https://flare-test.local/index.html");
        shot(&f, more_mid(&f), 3, &format!("{pre}left-more"));
    }
}
