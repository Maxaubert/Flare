//! The update window (issue #502) on the headless harness. Geometry comes from the preview's out properties (css
//! pixels); colours are read from the rendered frame.

use std::rc::Rc;

use flare_theme::ansi::contrast_ratio;
use flare_update::geom;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::chrome_apply::colour;
use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{NoteRow, Theme, UpdateWindowPreview};

/// `Theme.ground` (the backdrop) and `Theme.accent-solid` (the fill).
const GROUND: [u8; 4] = [0x17, 0x17, 0x17, 255];
const ACCENT_SOLID: [u8; 4] = [0xfe, 0x8f, 0x34, 255];

fn rows(list: &[(i32, &str)]) -> ModelRc<NoteRow> {
    ModelRc::from(Rc::new(VecModel::from(
        list.iter()
            .map(|(kind, text)| NoteRow {
                kind: *kind,
                text: (*text).into(),
            })
            .collect::<Vec<_>>(),
    )))
}

/// Lets the repeaters build and the layout run (the harness lays out when it draws).
fn settle(h: &Harness<UpdateWindowPreview>) {
    h.advance(0);
    let _ = h.render();
    let _ = h.render();
}

fn sized(scale: f32, w: u32, hh: u32) -> Harness<UpdateWindowPreview> {
    let h = Harness::new(scale, w, hh, || {
        UpdateWindowPreview::new().expect("the preview builds")
    });
    h.comp
        .set_counts(rows(&[(0, "2 new"), (1, "1 faster"), (2, "1 fixed")]));
    h.comp.set_rows(rows(&[
        (0, "Open in Flare from the Explorer"),
        (0, "Search it all"),
        (1, "A faster start"),
        (2, "The tab strip no longer jumps"),
    ]));
    h.comp.set_notes_max_h(geom::notes_max_h(hh as f32));
    h.comp.invoke_focus_terminal();
    settle(&h);
    h
}

fn opened(scale: f32) -> Harness<UpdateWindowPreview> {
    let h = sized(scale, 1000, 640);
    h.comp.set_open(true);
    settle(&h);
    h
}

/// The window at a stage, with the buttons that stage has.
fn stage(h: &Harness<UpdateWindowPreview>, n: i32) {
    let (left, main) = match n {
        0 => ("Later", "Download"),
        1 | 2 => ("Cancel", ""),
        3 => ("Later", "Restart to update"),
        4 => ("", ""),
        5 => ("Close", "Try again"),
        _ => ("", "OK"),
    };
    h.comp.set_left_label(left.into());
    h.comp.set_main_label(main.into());
    h.comp.set_stage(n);
    settle(h);
}

fn on_grid(v: f32, s: f32) -> bool {
    let d = v * s;
    (d - d.round()).abs() < 1e-3
}

#[test]
fn closed_it_draws_nothing_and_takes_no_input() {
    let h = sized(1.0, 1000, 640);
    let f = h.render();
    for (x, y) in [(5, 5), (500, 320), (995, 635)] {
        assert!(Frame::near(f.px(x, y), GROUND, 1));
    }
    h.click(500.0, 320.0);
    assert_eq!(h.comp.get_behind_clicks(), 1);
    assert_eq!(h.comp.get_closes(), 0);
}

/// 440 wide, centred on whole device pixels, 24 from the edges of a small window, in every stage and at every scale.
#[test]
fn the_box_is_centred_on_the_grid_in_every_stage() {
    for s in SCALES {
        for (win_w, box_w) in [(1000_u32, 440.0_f32), (400, 352.0)] {
            let h = sized(s, win_w, 640);
            h.comp.set_open(true);
            for n in 0..=6 {
                stage(&h, n);
                let (x, y, w, bh) = (
                    h.comp.get_box_x(),
                    h.comp.get_box_y(),
                    h.comp.get_box_w(),
                    h.comp.get_box_h(),
                );
                assert!((w - box_w).abs() * s <= 1.0, "scale {s} stage {n}: {w}");
                assert!((x - (win_w as f32 - w) / 2.0).abs() * s <= 1.0);
                assert!((y - (640.0 - bh) / 2.0).abs() * s <= 1.0);
                for v in [x, y, w, bh] {
                    assert!(on_grid(v, s), "scale {s} stage {n}: {v} is off the grid");
                }
            }
        }
    }
}

/// Rule 2029: the keys. On offer Enter downloads. A stage that comes by itself takes no Enter: neither the cancel of a
/// download that was just asked for, nor the restart when the last byte comes in.
#[test]
fn enter_never_presses_a_button_of_a_stage_that_came_by_itself() {
    let h = opened(1.0);
    assert!(h.comp.get_chrome_has_focus());
    h.key_text("\n");
    assert_eq!(h.comp.get_mains(), 1);
    for n in [1, 2, 3] {
        stage(&h, n);
        h.key_text("\n");
        assert_eq!((h.comp.get_mains(), h.comp.get_lefts()), (1, 0), "{n}");
    }
    // Tab reaches the buttons all the same.
    h.key_text("\t");
    h.key_text("\t");
    h.key_text("\n");
    assert_eq!(h.comp.get_mains(), 2, "Restart to update");
    // A cancelled download (back to stage 0) and a failure: a second Enter on Cancel starts nothing.
    for n in [0, 5] {
        stage(&h, 1);
        stage(&h, n);
        h.key_text("\n");
        assert_eq!(h.comp.get_mains(), 2, "{n}");
    }
    // Opening the window at "ready" is a press of its own.
    stage(&h, 3);
    h.comp.set_open(false);
    settle(&h);
    h.comp.set_open(true);
    settle(&h);
    assert_eq!(h.comp.get_focus_idx(), 1);
    assert_eq!(h.comp.get_term_keys(), 0, "no key reached the terminal");
}

/// Escape and a press outside put the window away in every stage; a press inside does nothing.
#[test]
fn escape_and_a_press_outside_close_it() {
    let h = opened(1.0);
    for n in 0..=6 {
        stage(&h, n);
        let before = h.comp.get_closes();
        h.key_text("\u{1b}");
        h.click(5.0, 5.0);
        h.click(h.comp.get_box_x() + 220.0, h.comp.get_box_y() + 6.0);
        assert_eq!(h.comp.get_closes(), before + 2, "stage {n}");
    }
    assert_eq!(h.comp.get_behind_clicks(), 0);
    assert_eq!(h.comp.get_term_keys(), 0);
}

#[test]
fn tab_stays_inside_and_skips_what_cannot_be_pressed() {
    let walk = |h: &Harness<UpdateWindowPreview>| {
        (0..3)
            .map(|_| {
                h.key_text("\t");
                h.comp.get_focus_idx()
            })
            .collect::<Vec<_>>()
    };
    let h = opened(1.0);
    assert_eq!(walk(&h), [0, 1, 0]);
    h.key_with(true, false, "\t");
    assert_eq!(h.comp.get_focus_idx(), 1);
    stage(&h, 1);
    assert_eq!(walk(&h), [0, 0, 0]);
    h.comp.set_left_enabled(false);
    stage(&h, 2);
    assert_eq!(walk(&h), [-1, -1, -1], "a cancel that is under way");
    assert_eq!(h.comp.get_term_keys(), 0);
}

#[test]
fn the_buttons_are_right_aligned_8_apart_and_take_a_press() {
    for s in SCALES {
        let h = opened(s);
        for n in [0, 3, 5] {
            stage(&h, n);
            let right = h.comp.get_box_x() + h.comp.get_box_w() - 20.0;
            assert!((h.comp.get_main_x() + h.comp.get_main_w() - right).abs() < 0.01);
            let gap = h.comp.get_main_x() - (h.comp.get_left_x() + h.comp.get_left_w());
            assert!((gap - 8.0).abs() < 0.01, "scale {s}: {gap}");
        }
        // One button alone ends at the same edge.
        stage(&h, 1);
        let right = h.comp.get_box_x() + h.comp.get_box_w() - 20.0;
        assert!((h.comp.get_left_x() + h.comp.get_left_w() - right).abs() < 0.01);
        h.click(h.comp.get_left_x() + 10.0, h.comp.get_left_y() + 10.0);
        assert_eq!(h.comp.get_lefts(), 1);
        stage(&h, 3);
        h.click(h.comp.get_main_x() + 10.0, h.comp.get_main_y() + 10.0);
        assert_eq!(h.comp.get_mains(), 1);
    }
}

/// The list scrolls inside its cap, and at the smallest window the box and its buttons stay on the screen.
#[test]
fn a_long_list_scrolls_and_the_buttons_stay_on_the_screen() {
    let long =
        "a line long enough that it wraps onto a second line inside this window of the update";
    let list: Vec<(i32, &str)> = (0..25).map(|i| (i % 4, long)).collect();
    for s in SCALES {
        for hh in [420_u32, 640] {
            let h = sized(s, 1000, hh);
            h.comp.set_sub(long.into());
            h.comp.set_rows(rows(&list));
            h.comp.set_open(true);
            settle(&h);
            assert!(h.comp.get_notes_h() <= geom::notes_max_h(hh as f32) + 0.01);
            assert!(h.comp.get_notes_content_h() > h.comp.get_notes_h());
            assert!(h.comp.get_box_y() >= 24.0 - 1.0, "scale {s} height {hh}");
            let foot = h.comp.get_main_y() + h.comp.get_main_h();
            assert!(foot <= hh as f32 - 24.0, "scale {s} height {hh}: {foot}");
        }
    }
}

/// Every line of the list gets the room of the lines it wraps to: the last one is not cut (M9 Task 41).
#[test]
fn a_wrapped_line_takes_the_height_of_its_lines() {
    let h = opened(1.0);
    h.comp.set_rows(rows(&[(0, "short")]));
    settle(&h);
    let one = h.comp.get_notes_content_h();
    h.comp.set_rows(rows(&[(
        0,
        "a line that is so long that it cannot be drawn in one row of this window and wraps to the next",
    )]));
    settle(&h);
    assert!(h.comp.get_notes_content_h() > one + 10.0);
}

/// The fill ends on a device pixel, never runs back, and is the whole track at 100.
#[test]
fn the_fill_follows_the_percentage() {
    for s in SCALES {
        let h = opened(s);
        stage(&h, 1);
        let mut last = 0.0;
        for pct in (0..=100).step_by(5) {
            h.comp.set_pct(pct);
            settle(&h);
            let w = h.comp.get_fill_w();
            assert!(on_grid(w, s), "scale {s} pct {pct}: {w}");
            assert!(w >= last);
            last = w;
        }
        assert_eq!(last, h.comp.get_track_w());
        let px = |v: f32| (v * s).round() as u32;
        let p = h.render().px(
            px(h.comp.get_track_x() + 100.0),
            px(h.comp.get_track_y() + 3.0),
        );
        assert!(Frame::near(p, ACCENT_SOLID, 2), "scale {s}: {p:?}");
    }
}

/// While the file is checked a part of the bar goes to and fro; with animations off the bar stands full.
#[test]
fn the_check_moves_and_stands_still_with_animations_off() {
    let h = opened(1.0);
    h.comp.set_pct(100);
    stage(&h, 2);
    let y = h.comp.get_track_y() as u32 + 3;
    let (x0, x1) = (
        h.comp.get_track_x() as u32,
        (h.comp.get_track_x() + h.comp.get_track_w()) as u32,
    );
    let filled = |h: &Harness<UpdateWindowPreview>| {
        h.render()
            .bbox_where(x0, y, x1, y + 1, |p| Frame::near(p, ACCENT_SOLID, 3))
            .map(|b| (b.0, b.2))
            .expect("a filled part")
    };
    let first = filled(&h);
    h.advance(550);
    let second = filled(&h);
    assert_ne!(first, second);
    assert!(second.1 - second.0 < (x1 - x0) / 2, "only a part");
    h.comp.global::<crate::Motion>().set_reduced(true);
    settle(&h);
    let still = filled(&h);
    assert!(still.1 - still.0 > (x1 - x0) * 9 / 10, "{still:?}");
}

/// The words read at 4.5 to 1 on every theme Flare ships, the header's warm ground included.
#[test]
fn the_words_read_on_every_theme() {
    let hex = |c: [u8; 4]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    let h = opened(1.0);
    let mut low = Vec::new();
    for id in flare_theme::preset::presets()
        .iter()
        .map(|p| p.id.to_string())
    {
        let l = crate::chrome_apply::look_named(&id);
        let token = |name: &str| l.chrome.vars[name].clone();
        let t = h.comp.global::<Theme>();
        t.set_light(l.light);
        t.set_side_flat(colour(&token("--p-side-flat")));
        t.set_update_hero(colour(&l.chrome.extra["--f-update-hero"]));
        h.advance(0);
        let f = h.render();
        let (x, y) = (
            h.comp.get_box_x() as u32 + 436,
            h.comp.get_box_y() as u32 + 24,
        );
        let hero = hex(f.px(x, y));
        for (what, ink, ground) in [
            ("the title on the header", "--p-text", &hero),
            ("the line on the header", "--p-text-soft", &hero),
            ("a line", "--p-text-soft", &token("--p-side-flat")),
        ] {
            let c = contrast_ratio(&token(ink), ground);
            if c < 4.5 {
                low.push(format!("{id}: {what} {c:.2}"));
            }
        }
    }
    assert!(low.is_empty(), "{low:#?}");
}
