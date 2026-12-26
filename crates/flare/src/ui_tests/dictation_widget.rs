//! Tests of the dictation widget window at all eight scalings: the Tape chip and picker 09 (2026-12-15 spec,
//! sections 3, 7 and 9.2 to 9.3).
//!
//! Parity lines N18 (the window), N19 (the faces), N23 (clicks) and N32 (the inks). The window takes each face's size
//! (`widget_size`) and keeps the chip's bottom edge 22 css px above the work area's foot. Rendering is the headless
//! software renderer; the Win32 half (`win`) is tested on a plain popup window parked off every monitor.

use std::cell::RefCell;
use std::rc::Rc;

use flare_dictation::route::OverlayRow;
use flare_dictation::service::{OverlayState, Tone};
use slint::platform::PointerEventButton;
use slint::{ModelRc, VecModel};

use crate::dictation_widget::{
    ANCHOR, Bounds, Face, WidgetSize, agent_kind, bar_scale, bounds_for, face_of, items_of,
    picker_h, set_face, texts, wants_inks, widget_size,
};
#[cfg(windows)]
use crate::dictation_widget::{Display, win};
use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{DictationWidget, WidgetItem};

fn row(id: &str, n: u8, group: Option<&str>) -> OverlayRow {
    OverlayRow {
        id: id.into(),
        n,
        label: format!("tab {n}"),
        folder: "a/b".into(),
        state: None,
        agent: Some("claude".into()),
        lead: false,
        group: group.map(str::to_string),
    }
}

fn pick(rows: Vec<OverlayRow>) -> OverlayState {
    OverlayState::Pick {
        text: "check the build".into(),
        rows,
    }
}

fn listening(text: &str, level: f32) -> OverlayState {
    OverlayState::Listening {
        text: text.into(),
        level,
        starting: false,
    }
}

/// The window size a test card is drawn in: the face's own, and a roomy one for a toast (which the card measures).
fn css_of(state: &OverlayState) -> WidgetSize {
    let f = face_of(state);
    if f.phase == 3 {
        widget_size(Some(picker_h(&f.items)), None, false)
    } else if f.toast.is_empty() {
        widget_size(None, None, false)
    } else {
        WidgetSize {
            // The two buttons of a failed recording need more room.
            w: if f.retry { 480 } else { 320 },
            h: 112,
            foot: 22,
        }
    }
}

const STOPPED: &str = "The speech engine stopped. Try again.";

fn failed() -> OverlayState {
    OverlayState::Failed {
        message: STOPPED.into(),
    }
}

/// A card for a face, drawn at `scale`, in a window of the face's size.
fn card(scale: f32, state: &OverlayState) -> (Harness<DictationWidget>, Rc<VecModel<WidgetItem>>) {
    let f = face_of(state);
    let z = css_of(state);
    let h = Harness::new(scale, z.w, z.h, || DictationWidget::new().unwrap());
    let model = Rc::new(VecModel::<WidgetItem>::default());
    h.comp.set_items(ModelRc::from(model.clone()));
    set_face(&h.comp, &model, &f);
    h.comp.set_win_w(z.w as f32);
    h.comp.set_win_h(z.h as f32);
    h.comp.set_foot(z.foot as f32);
    h.advance(500);
    (h, model)
}

fn dev(scale: f32, css: f32) -> i64 {
    (css * scale).round() as i64
}

fn close(got: f32, want: f32, tol: f32, what: &str) {
    assert!((got - want).abs() <= tol, "{what}: {got} vs {want}");
}

fn rgb(c: slint::Color) -> [u8; 4] {
    [c.red(), c.green(), c.blue(), 255]
}

// ---------------------------------------------------------------------------------------------------------------------
// The words, the rows and the sizes
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn the_accessible_labels_keep_the_old_words() {
    use flare_dictation::tape::ChipFace;
    let f = face_of(&listening("hello", 0.2));
    assert_eq!(
        (f.phase, f.title.as_str(), f.chip),
        (1, texts::LISTENING, ChipFace::Listening)
    );
    let f = face_of(&OverlayState::Listening {
        text: String::new(),
        level: 0.0,
        starting: true,
    });
    assert_eq!((f.title.as_str(), f.starting), (texts::STARTING, true));
    let f = face_of(&OverlayState::Transcribing);
    assert_eq!((f.phase, f.chip), (2, ChipFace::Working));
    let f = face_of(&pick(vec![row("a", 1, None)]));
    assert_eq!(
        (f.phase, f.title.as_str(), f.chip),
        (3, texts::PICK_TITLE, ChipFace::Working)
    );
    let f = face_of(&OverlayState::Sending { to: "alpha".into() });
    assert_eq!(
        (f.phase, f.title.as_str(), f.chip),
        (4, "Sending to alpha", ChipFace::Working)
    );
    let f = face_of(&OverlayState::Sent { to: "alpha".into() });
    assert_eq!(
        (f.phase, f.title.as_str(), f.chip, f.toast.as_str()),
        (5, "Sent to alpha", ChipFace::Done, "")
    );
    // A note: the chip's end face and its toast (spec 4.1).
    let note = |m: &str, tone| {
        face_of(&OverlayState::Note {
            message: m.into(),
            tone,
        })
    };
    let f = note("Typed into the tab in front", Tone::Quiet);
    assert_eq!((f.chip, f.toast.as_str()), (ChipFace::Done, ""));
    let f = note("No agent tab to send to, copied", Tone::Warn);
    assert_eq!(
        (f.chip, f.toast.as_str()),
        (ChipFace::Kept, "No agent tab to send to, copied")
    );
    let f = note("The speech model is missing", Tone::Warn);
    assert_eq!(f.chip, ChipFace::Error);
    let f = note("Cancelled", Tone::Quiet);
    assert_eq!((f.chip, f.toast.as_str()), (ChipFace::Quiet, ""));
    // A recording that can be sent again is drawn like a warning, with its buttons.
    let f = face_of(&failed());
    let warning = note(STOPPED, Tone::Warn);
    assert!(f.retry && !warning.retry);
    assert_eq!((f.chip, f.toast.as_str()), (ChipFace::Error, STOPPED));
    assert_eq!(Face { retry: false, ..f }, warning);
    // The probe's meter number is unchanged (N19).
    assert_eq!(bar_scale(0.1), 0.3_f32.max(0.04));
    assert_eq!(bar_scale(f32::NAN), 0.04);
}

#[test]
fn pick_rows_are_numbered_with_headers_only_for_two_copies_and_carry_their_agent() {
    let one = items_of(&[row("a", 1, None), row("b", 2, None)]);
    assert!(one.iter().all(|i| !i.header));
    assert_eq!(one.iter().map(|i| i.n).collect::<Vec<_>>(), [1, 2]);
    let two = items_of(&[
        row("a", 1, Some("Flare")),
        row("b", 2, Some("Flare")),
        row("c", 3, Some("Flare (2)")),
    ]);
    let heads: Vec<_> = two
        .iter()
        .filter(|i| i.header)
        .map(|i| i.label.as_str())
        .collect();
    assert_eq!(heads, ["Flare", "Flare (2)"]);
    assert_eq!(two.len(), 5);
    assert_eq!(agent_kind(Some("claude")), 1);
    assert_eq!(agent_kind(Some("codex")), 2);
    assert_eq!(agent_kind(Some("agy")), 3);
    assert_eq!(agent_kind(None), 1);
}

/// Spec 7 as amended by the blob (2026-12-16): the blob's window is 80 x 72 (sized for the largest blob and its glow),
/// a toast widens and heightens it (at most 480 wide), the picker's is 312 wide and its box 2 + 12 + 30 per row + 20
/// per group line tall; nine rows of one copy make 284.
#[test]
fn the_window_takes_each_faces_size() {
    assert_eq!(
        widget_size(None, None, false),
        WidgetSize {
            w: 80,
            h: 72,
            foot: 22
        }
    );
    // The toast's foot 8 px above the largest blob (22 + 38 + 8), 14 px above it for its shadow.
    assert_eq!(
        widget_size(None, Some((60, 26)), false),
        WidgetSize {
            w: 96,
            h: 22 + 38 + 8 + 26 + 14,
            foot: 22
        }
    );
    assert_eq!(widget_size(None, Some((20, 26)), false).w, 80);
    assert_eq!(widget_size(None, Some((200, 26)), false).w, 236);
    assert_eq!(widget_size(None, Some((900, 26)), false).w, 480);
    let nine: Vec<_> = (1..=9).map(|n| row(&format!("r{n}"), n, None)).collect();
    assert_eq!(picker_h(&items_of(&nine)), 284);
    let grouped = items_of(&[row("a", 1, Some("A")), row("b", 2, Some("B"))]);
    assert_eq!(picker_h(&grouped), 2 + 12 + 60 + 40);
    assert_eq!(
        widget_size(Some(284), None, false),
        WidgetSize {
            w: 312,
            h: 334,
            foot: 22
        }
    );
    // A flat surface: the boxes alone, on the anchor.
    assert_eq!(
        widget_size(Some(284), None, true),
        WidgetSize {
            w: 256,
            h: 284,
            foot: 0
        }
    );
    assert_eq!(
        widget_size(None, None, true),
        WidgetSize {
            w: 52,
            h: 52,
            foot: 11
        }
    );
}

/// Rule 1690: a form's window is its own square, its `cap` each side of the centre (`flat_cap` flat; Lava and the
/// pill 96 and 80, the round 5 looks 112), the slot's foot half a slot below the centre (82 px up for Lava and the
/// pill, 66 flat), and its anchor is that foot, so the window stands on the work area's foot. A toast sits 8 px above
/// the form's reach (90 px for Lava and the pill); the picker keeps its own size.
#[test]
fn a_form_takes_its_own_square_and_anchor() {
    use crate::dictation_widget::{anchor_of, widget_size_for};
    use flare_dictation::tape::ChipLook;
    for look in ChipLook::ALL.into_iter().filter(|l| l.is_form()) {
        let cap = look.cap() as u32;
        let flat = look.flat_cap() as u32;
        let reach = look.reach() as u32;
        if matches!(look, ChipLook::Lava | ChipLook::Pill) {
            assert_eq!((cap, flat, reach), (96, 80, 90));
        } else {
            assert_eq!(cap, 112, "{look:?}");
        }
        assert_eq!(
            widget_size_for(look, None, None, false),
            WidgetSize {
                w: 2 * cap,
                h: 2 * cap,
                foot: cap - 14
            }
        );
        assert_eq!(anchor_of(look), cap - 14);
        assert_eq!(
            widget_size_for(look, None, Some((300, 26)), false),
            WidgetSize {
                w: 336,
                h: (cap - 14 + reach + 8 + 26 + 14).max(2 * cap),
                foot: cap - 14
            }
        );
        assert_eq!(
            widget_size_for(look, None, Some((20, 26)), false).w,
            2 * cap
        );
        assert_eq!(
            widget_size_for(look, None, None, true),
            WidgetSize {
                w: 2 * flat,
                h: 2 * flat,
                foot: flat - 14
            }
        );
        assert_eq!(
            widget_size_for(look, Some(284), None, false),
            widget_size(Some(284), None, false)
        );
        // The window's foot is the work area's: the anchor less the window's own foot.
        let work = Bounds {
            x: 0,
            y: 0,
            w: 1920,
            h: 1040,
        };
        for s in SCALES {
            let s = f64::from(s);
            let b = crate::dictation_widget::bounds_at(
                work,
                s,
                widget_size_for(look, None, None, false),
                anchor_of(look),
            );
            assert_eq!(b.y + b.h, 1040, "scale {s}");
        }
    }
    assert_eq!(anchor_of(ChipLook::Blob), 22);
    assert_eq!(
        widget_size_for(ChipLook::Blob, None, None, false),
        widget_size(None, None, false)
    );
}

#[test]
fn the_inks_are_handed_over_at_each_outside_start_only() {
    let transcribing = face_of(&OverlayState::Transcribing);
    let l = |t: &str| face_of(&listening(t, 0.0));
    // Hidden: always.
    assert!(wants_inks(false, None, &l("")));
    assert!(wants_inks(false, None, &transcribing));
    // A new start while the last outcome still shows.
    let sent = face_of(&OverlayState::Sent { to: "x".into() });
    assert!(wants_inks(true, Some(&sent), &l("")));
    // Words arriving on the listening card are not a start.
    assert!(!wants_inks(true, Some(&l("")), &l("hi")));
    assert!(!wants_inks(true, Some(&l("")), &transcribing));
}

// ---------------------------------------------------------------------------------------------------------------------
// Where it sits
// ---------------------------------------------------------------------------------------------------------------------

/// The chip's bottom edge stays 22 css px above the work area's foot for every face at every scale, centred on a
/// second monitor with its own origin. Rule 1395: the anchor is whole device pixels and the same for every face (the
/// window an even number of pixels wide, centred on the work area's middle pixel; the foot rounded like the card's).
#[test]
fn the_bounds_follow_the_scale_of_the_monitor() {
    use crate::dictation_widget::foot_css;
    let scales = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0_f64];
    for s in scales {
        for work in [
            Bounds {
                x: 2560,
                y: 0,
                w: 3840,
                h: 2100,
            },
            Bounds {
                x: -1915,
                y: 7,
                w: 1915,
                h: 1033,
            },
        ] {
            let mid = work.x + work.w.div_euclid(2);
            let anchor = work.y + work.h - (f64::from(ANCHOR) * s).round() as i32;
            for z in [
                widget_size(None, None, false),
                widget_size(None, Some((200, 26)), false),
                widget_size(None, Some((201, 27)), false),
                widget_size(Some(284), None, false),
                widget_size(Some(74), None, true),
                widget_size(None, None, true),
            ] {
                let b = bounds_for(work, s, z);
                let w = (f64::from(z.w) * s).round() as i32;
                assert_eq!(b.w, w + (w & 1), "scale {s}: an even width");
                assert_eq!(b.h, (f64::from(z.h) * s).round() as i32, "scale {s}");
                assert_eq!(b.x + b.w / 2, mid, "scale {s} {z:?}: the centre moved");
                // The card's foot, in device pixels, is whole and lands on the anchor.
                let foot = f64::from(foot_css(s, z)) * s;
                assert!(
                    (foot - foot.round()).abs() < 1e-3,
                    "scale {s} {z:?}: foot {foot}"
                );
                assert_eq!(
                    b.y + b.h - foot.round() as i32,
                    anchor,
                    "scale {s} {z:?}: the chip moved"
                );
            }
        }
    }
}

/// Rule 1344: a picker taller than the work area (9 rows in 3 groups on a short screen) is capped to it and its top
/// stays on the monitor, at every scale.
#[test]
fn a_tall_face_stays_on_a_short_monitor() {
    let tall = widget_size(Some(2 + 12 + 30 * 9 + 20 * 3), None, false);
    for s in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0_f64] {
        let work = Bounds {
            x: 0,
            y: 40,
            w: (1280.0 * s) as i32,
            h: (300.0 * s) as i32,
        };
        let b = bounds_for(work, s, tall);
        assert!(
            b.y >= work.y,
            "scale {s}: the top {} is above the work area {}",
            b.y,
            work.y
        );
        assert!(
            b.y + b.h <= work.y + work.h,
            "scale {s}: the foot runs off the work area"
        );
        assert_eq!(
            b.h, work.h,
            "scale {s}: the face is capped to the work area"
        );
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The chip in the widget
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn the_window_fits_each_face_at_all_eight_scales() {
    for s in SCALES {
        let (h, _m) = card(s, &listening("", 0.3));
        assert_eq!(h.comp.get_chip_w(), 28.0, "scale {s}");
        close(h.comp.get_chip_x(), 26.0, 0.5, "chip x");
        close(h.comp.get_chip_y(), 72.0 - 22.0 - 28.0, 0.5, "chip y");
        let f = h.render();
        // The blob fills its middle.
        let p = f.px(dev(s, 40.0) as u32, dev(s, 36.0) as u32);
        assert!(p[3] > 200, "scale {s}: no blob at its middle: {p:?}");
        // The window around it is clear (the shadow aside, far corners are empty).
        assert_eq!(f.px(0, 0)[3], 0, "scale {s}");
        // The picker's box fits its own window with room for its shadow: 28 each side and above, 22 below.
        let (h, _m) = card(s, &four());
        close(h.comp.get_box_x(), 28.0, 0.01, "picker x");
        close(h.comp.get_box_y(), 28.0, 0.01, "picker y");
        let z = css_of(&four());
        close(
            h.comp.get_box_y() + h.comp.get_box_h(),
            z.h as f32 - 22.0,
            0.01,
            "picker foot",
        );
        let f = h.render();
        assert_eq!(
            f.px(0, 0)[3],
            0,
            "scale {s}: the picker's window corner is clear"
        );
        let p = f.px(dev(s, 156.0) as u32, dev(s, 30.0) as u32);
        assert!(p[3] > 200, "scale {s}: no picker box: {p:?}");
    }
}

/// A surface with no per-pixel alpha: the window is the box's ground, painted in the surface ink.
#[test]
fn a_flat_surface_paints_the_ground_behind_the_card() {
    let (h, _m) = card(1.0, &listening("", 0.0));
    h.comp.set_flat(true);
    h.comp.set_surface(slint::Color::from_rgb_u8(10, 200, 30));
    h.advance(0);
    let f = h.render();
    assert!(
        Frame::near(f.px(1, 1), [10, 200, 30, 255], 4),
        "{:?}",
        f.px(1, 1)
    );
}

#[test]
fn a_kept_note_shows_its_toast_8_px_above_the_chip() {
    let state = OverlayState::Note {
        message: "No agent tab to send to, copied".into(),
        tone: Tone::Warn,
    };
    for s in [1.0_f32, 1.5, 2.25] {
        let (h, _m) = card(s, &state);
        assert_eq!(
            h.comp.get_toast().as_str(),
            "No agent tab to send to, copied"
        );
        let tw = h.comp.get_toast_w();
        let th = h.comp.get_toast_h();
        assert!(tw > 80.0 && th > 10.0, "scale {s}: {tw} x {th}");
        // The window a real run would use holds the toast.
        let z = widget_size(None, Some((tw.ceil() as u32, th.ceil() as u32)), false);
        assert!(
            z.w >= tw as u32 + 36 && z.h == 82 + th.ceil() as u32,
            "{z:?}"
        );
        // The toast's foot is 8 px above the largest blob's top.
        let toast_foot = 112.0 - 22.0 - 38.0 - 8.0;
        let f = h.render();
        let y = dev(s, toast_foot - th / 2.0) as u32;
        let x = dev(s, 160.0) as u32;
        assert!(f.px(x, y)[3] > 200, "scale {s}: no toast at its middle");
        let gap = dev(s, toast_foot + 4.0) as u32;
        assert!(
            f.px(dev(s, 160.0 - tw / 2.0 - 12.0).max(0) as u32, gap)[3] < 60,
            "scale {s}"
        );
    }
}

/// A failed recording's face: "Try again" and the close button are drawn inside the window, for the longest message
/// too, and a press on each answers once. The chip stays where a plain warning has it (rule 1395), and a plain warning
/// has nothing to press.
#[test]
fn a_failed_recordings_buttons_fit_the_window_and_answer_at_all_eight_scales() {
    let longest = "The speech engine is missing. Reinstall the app.";
    for s in SCALES {
        for message in [STOPPED, longest, "Choose a speech model in Settings"] {
            let (h, _m) = card(
                s,
                &OverlayState::Failed {
                    message: message.into(),
                },
            );
            let c = &h.comp;
            assert_eq!(c.get_action().as_str(), "Try again");
            let (tw, th) = (c.get_toast_w(), c.get_toast_h());
            // The window a real run takes: the whole toast with its shadow, under the widest it may be.
            assert!(tw + 36.0 <= 480.0, "scale {s}: {message}: {tw} is too wide");
            let z = widget_size(None, Some((tw.ceil() as u32, th.ceil() as u32)), false);
            assert!(
                z.w as f32 >= tw && z.h as f32 >= 22.0 + 38.0 + 8.0 + th,
                "{z:?}"
            );
            let (x, y) = (c.get_toast_x(), c.get_toast_y());
            let (ax, ay) = (c.get_action_x(), c.get_action_y());
            let (aw, ah) = (c.get_action_w(), c.get_action_h());
            assert!(ax > x && ay > y && ay + ah < y + th, "scale {s}: {message}");
            assert!(ax + aw < c.get_close_x(), "scale {s}: {message}");
            assert!(c.get_close_x() + 16.0 < x + tw, "scale {s}: {message}");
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
            let said = Rc::new(RefCell::new(Vec::<&str>::new()));
            let sink = Rc::clone(&said);
            c.on_action_clicked(move || sink.borrow_mut().push("again"));
            let sink = Rc::clone(&said);
            c.on_dismiss(move || sink.borrow_mut().push("dismiss"));
            h.click(ax + aw / 2.0, ay + ah / 2.0);
            h.click(c.get_close_x() + 8.0, c.get_close_y() + 8.0);
            assert_eq!(*said.borrow(), ["again", "dismiss"], "scale {s}: {message}");
            // The pointer over a button is told once, and not when it comes with the press.
            h.leave();
            h.advance(16);
            let overs = Rc::new(std::cell::Cell::new(0));
            let sink = Rc::clone(&overs);
            c.on_button_hovered(move || sink.set(sink.get() + 1));
            for (n, x, y) in [
                (1, ax + aw / 2.0, ay + ah / 2.0),
                (2, c.get_close_x() + 8.0, c.get_close_y() + 8.0),
            ] {
                h.move_to(x, y);
                h.advance(16);
                assert_eq!(overs.get(), n, "scale {s}: {message}");
                h.leave();
                h.advance(16);
                h.move_to(x, y);
                h.press(x, y, PointerEventButton::Left);
                h.advance(16);
                h.release(x, y, PointerEventButton::Left);
                h.leave();
                h.advance(16);
                assert_eq!(overs.get(), n, "with the press, scale {s}: {message}");
            }
        }
        let note = OverlayState::Note {
            message: STOPPED.into(),
            tone: Tone::Warn,
        };
        let (plain, _m) = card(s, &note);
        let (with, _m) = card(s, &failed());
        assert_eq!(plain.comp.get_action().as_str(), "");
        assert_eq!(plain.comp.get_action_w(), 0.0);
        let foot = |h: &Harness<DictationWidget>| {
            (
                h.comp.get_chip_x() - h.comp.get_win_w() / 2.0,
                h.comp.get_win_h() - h.comp.get_chip_y(),
            )
        };
        let (a, b) = (foot(&plain), foot(&with));
        close(b.0, a.0, 0.01, "chip x from the middle");
        close(b.1, a.1, 0.01, "chip y from the foot");
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Picker 09
// ---------------------------------------------------------------------------------------------------------------------

fn four() -> OverlayState {
    let mut rows = vec![
        row("a", 1, None),
        row("b", 2, None),
        row("c", 3, None),
        row("d", 4, None),
    ];
    rows[0].agent = Some("codex".into());
    rows[2].agent = Some("agy".into());
    rows[1].label = "docs-site".into();
    pick(rows)
}

/// The top of row `i` (no group lines) in a picker window: the box starts 28 down, then a hairline and 6 px.
fn row_top(s: f32, i: usize) -> f32 {
    28.0 + 1.0 / s + 6.0 + 30.0 * i as f32
}

#[test]
fn the_picker_is_256_wide_with_30_px_rows_and_its_digits() {
    for s in SCALES {
        let (h, _m) = card(s, &four());
        let ph = 2.0 + 12.0 + 4.0 * 30.0;
        assert_eq!(h.comp.get_box_w(), 256.0, "scale {s}");
        assert_eq!(h.comp.get_box_h(), ph, "scale {s}");
        close(h.comp.get_box_x(), 28.0, 0.01, "box x");
        close(h.comp.get_box_y(), 28.0, 0.01, "box y");
        assert_eq!(h.comp.get_rows_opacity(), 1.0);
        let f = h.render();
        let surface = rgb(h.comp.get_surface());
        // The box's surface, between two rows' words.
        let p = f.px(
            dev(s, 28.0 + 128.0) as u32,
            dev(s, row_top(s, 0) + 2.0) as u32,
        );
        assert!(
            Frame::near(p, surface, 30),
            "scale {s}: {p:?} vs {surface:?}"
        );
        // A digit's ink stands in its 8 px column, 10 px in from the box's right edge.
        let x0 = dev(s, 28.0 + 256.0 - 10.0 - 8.0 - 1.0) as u32;
        let x1 = dev(s, 28.0 + 256.0 - 10.0 + 1.0) as u32;
        for i in 0..4 {
            let y0 = dev(s, row_top(s, i) + 8.0) as u32;
            let y1 = dev(s, row_top(s, i) + 22.0) as u32;
            let ink = f.count_where(x0, y0, x1, y1, |p| !Frame::near(p, surface, 16));
            assert!(ink > 0, "scale {s}: row {i} has no digit");
        }
    }
}

/// Spec 9.3: the marks wear the theme's icon ink (not the agents' own colours), and the picked row's the accent ink.
#[test]
fn the_agent_marks_are_tinted_with_the_theme() {
    let green = slint::Color::from_rgb_u8(0, 255, 0);
    let blue = slint::Color::from_rgb_u8(0, 0, 255);
    for s in [1.0_f32, 2.0] {
        let (h, _m) = card(s, &four());
        h.comp.set_icon_ink(green);
        h.comp.set_accent_ink(blue);
        h.advance(0);
        let f = h.render();
        let mark = |i: usize, want: [u8; 4]| {
            let x0 = dev(s, 28.0 + 7.0 + 9.0) as u32;
            let x1 = dev(s, 28.0 + 7.0 + 9.0 + 15.0) as u32;
            let y0 = dev(s, row_top(s, i) + 7.0) as u32;
            let y1 = dev(s, row_top(s, i) + 23.0) as u32;
            f.count_where(x0, y0, x1, y1, |p| {
                Frame::near(p, want, 90) && p[1].max(p[2]) > 150
            })
        };
        for i in 0..4 {
            assert!(
                mark(i, [0, 255, 0, 255]) > 3,
                "scale {s}: row {i}'s mark is not in the icon ink"
            );
        }
        // The picked row: its mark turns to the accent ink.
        h.comp.set_chosen("b".into());
        h.advance(0);
        let f2 = h.render();
        let x0 = dev(s, 28.0 + 7.0 + 9.0) as u32;
        let x1 = dev(s, 28.0 + 7.0 + 9.0 + 15.0) as u32;
        let y0 = dev(s, row_top(s, 1) + 7.0) as u32;
        let y1 = dev(s, row_top(s, 1) + 23.0) as u32;
        let blue_ink = f2.count_where(x0, y0, x1, y1, |p| p[2] > 150 && p[1] < 120);
        assert!(
            blue_ink > 3,
            "scale {s}: the picked row's mark is not in the accent ink"
        );
    }
}

#[test]
fn the_picked_and_hovered_rows_wear_the_accent_border() {
    let s = 2.0;
    let (h, _m) = card(s, &four());
    let accent = rgb(h.comp.get_accent());
    let edge_at = |f: &Frame, i: usize| {
        // The row's left border, 1 px wide, at its middle.
        let x0 = dev(s, 28.0 + 7.0 - 0.5) as u32;
        let x1 = dev(s, 28.0 + 7.0 + 1.5) as u32;
        let y = dev(s, row_top(s, i) + 15.0) as u32;
        f.count_where(x0, y, x1, y + 1, |p| {
            p[0] > 120 && Frame::near(p, accent, 110)
        })
    };
    // The row's digit (8 px wide, 10 px from the row's right end) in accent-ink, only when picked (spec 3.1).
    let ink = rgb(h.comp.get_accent_ink());
    let digit_at = |f: &Frame, i: usize| {
        let x0 = dev(s, 28.0 + 6.0 + 226.0) as u32;
        let x1 = dev(s, 28.0 + 6.0 + 234.0) as u32;
        let y0 = dev(s, row_top(s, i) + 8.0) as u32;
        let y1 = dev(s, row_top(s, i) + 22.0) as u32;
        f.count_where(x0, y0, x1, y1, |p| Frame::near(p, ink, 40))
    };
    let f = h.render();
    assert_eq!(edge_at(&f, 2), 0, "no border at rest");
    assert_eq!(digit_at(&f, 2), 0, "a digit at rest is dim");
    h.comp.set_chosen("c".into());
    h.advance(0);
    let f = h.render();
    assert!(edge_at(&f, 2) > 0, "the picked row has its border");
    assert!(digit_at(&f, 2) > 0, "the picked row's digit is accent-ink");
    h.comp.set_chosen("".into());
    h.move_to(140.0, row_top(s, 3) + 15.0);
    h.advance(0);
    let f = h.render();
    assert!(edge_at(&f, 3) > 0, "the hovered row has its border");
}

#[test]
fn a_click_picks_any_row() {
    for s in [1.0_f32, 1.75, 3.0] {
        let (h, _m) = card(s, &four());
        let picked = Rc::new(RefCell::new(Vec::<String>::new()));
        let sink = Rc::clone(&picked);
        h.comp
            .on_pick(move |id| sink.borrow_mut().push(id.to_string()));
        h.click(140.0, row_top(s, 2) + 15.0);
        h.click(140.0, row_top(s, 0) + 15.0);
        assert_eq!(*picked.borrow(), ["c", "a"], "scale {s}");
    }
}

/// Picker 09's watermark: the Flare flame, 168 px, its right edge 58 px past the box's and its foot 30 px under it,
/// in the accent (accent-hi on a light theme) at 7 percent (9 on light).
#[test]
fn the_flame_watermark_is_theme_tinted_and_faint() {
    let (h, _m) = card(1.0, &four());
    close(h.comp.get_mark_x(), 28.0 + 256.0 - 110.0, 0.01, "mark x");
    close(
        h.comp.get_mark_y(),
        28.0 + h.comp.get_box_h() - 138.0,
        0.01,
        "mark y",
    );
    close(h.comp.get_mark_opacity(), 0.07, 0.001, "dark opacity");
    assert_eq!(h.comp.get_mark_fill(), h.comp.get_accent());
    h.comp.set_light(true);
    h.advance(0);
    close(h.comp.get_mark_opacity(), 0.09, 0.001, "light opacity");
    assert_eq!(h.comp.get_mark_fill(), h.comp.get_accent_hi());
    // It shows, faintly, in the box's lower right and never past it.
    h.comp.set_light(false);
    h.comp.set_surface(slint::Color::from_rgb_u8(0, 0, 0));
    h.comp.set_accent(slint::Color::from_rgb_u8(255, 255, 255));
    h.advance(0);
    let f = h.render();
    let bh = h.comp.get_box_h() as u32;
    let faint = f.count_where(28 + 146, 28, 28 + 256, 28 + bh, |p| p[0] > 8 && p[0] < 40);
    let bright = f.count_where(28, 28, 28 + 256, 28 + bh, |p| {
        p[0] >= 40 && p[1] >= 40 && p[2] >= 40
    });
    assert!(
        faint > 500,
        "the flame shows faintly in the lower right: {faint}"
    );
    // The left half of the box (the rows' words aside) carries no flame.
    let left = f.count_where(28 + 2, 28 + 12, 28 + 7, 28 + bh - 12, |p| p[0] > 8);
    assert_eq!(left, 0, "the flame reached the left edge");
    let _ = bright;
}

#[test]
fn group_lines_show_only_for_two_copies() {
    let rows = vec![row("a", 1, Some("Flare")), row("b", 2, Some("Flare (2)"))];
    let (h, _m) = card(1.0, &pick(rows));
    assert_eq!(h.comp.get_box_h(), 2.0 + 12.0 + 60.0 + 40.0);
    // A click on the first group line picks nothing; the row under it picks "a".
    let picked = Rc::new(RefCell::new(Vec::<String>::new()));
    let sink = Rc::clone(&picked);
    h.comp
        .on_pick(move |id| sink.borrow_mut().push(id.to_string()));
    h.click(140.0, 28.0 + 7.0 + 10.0);
    assert!(picked.borrow().is_empty());
    h.click(140.0, 28.0 + 7.0 + 20.0 + 15.0);
    assert_eq!(*picked.borrow(), ["a"]);
}

/// Spec 3: the chip's box grows into the picker about its bottom centre in 350 ms, and the rows fade in over the
/// last 45 percent; folding goes back to 44 x 28.
#[test]
fn the_chip_grows_into_the_picker_and_folds_back() {
    let (h, _m) = card(1.0, &four());
    let ph = h.comp.get_box_h();
    h.comp.set_open(false);
    h.advance(400);
    h.render();
    assert_eq!((h.comp.get_box_w(), h.comp.get_box_h()), (28.0, 28.0));
    assert_eq!(h.comp.get_rows_opacity(), 0.0);
    let foot = h.comp.get_box_y() + h.comp.get_box_h();
    h.comp.set_open(true);
    h.render();
    h.advance(150);
    h.render();
    let w = h.comp.get_box_w();
    assert!(w > 28.0 && w < 256.0, "mid grow: {w}");
    assert!(
        h.comp.get_rows_opacity() < 0.05,
        "the rows wait for the last 45 percent"
    );
    close(
        h.comp.get_box_y() + h.comp.get_box_h(),
        foot,
        0.01,
        "the foot stays",
    );
    close(
        h.comp.get_box_x() + h.comp.get_box_w() / 2.0,
        156.0,
        0.01,
        "the centre stays",
    );
    h.advance(300);
    h.render();
    assert_eq!((h.comp.get_box_w(), h.comp.get_box_h()), (256.0, ph));
    assert_eq!(h.comp.get_rows_opacity(), 1.0);
    h.comp.set_open(false);
    h.render();
    h.advance(400);
    h.render();
    assert_eq!((h.comp.get_box_w(), h.comp.get_box_h()), (28.0, 28.0));
}

#[test]
fn reduced_motion_opens_the_picker_at_once() {
    let (h, _m) = card(1.0, &four());
    slint::ComponentHandle::global::<crate::Motion>(&h.comp).set_reduced(true);
    h.comp.set_open(false);
    h.advance(0);
    h.render();
    h.comp.set_open(true);
    h.advance(1);
    assert_eq!(h.comp.get_box_w(), 256.0);
    assert_eq!(h.comp.get_rows_opacity(), 1.0);
}

#[test]
fn the_card_wears_the_inks_it_is_given() {
    let (h, _m) = card(1.0, &four());
    h.comp.set_surface(slint::Color::from_rgb_u8(250, 248, 240));
    h.advance(0);
    let f = h.render();
    let p = f.px(28 + 128, 28 + 8);
    assert!(Frame::near(p, [250, 248, 240, 255], 8), "{p:?}");
}

/// Rule 1344: in a window capped shorter than its picker the rows scroll, so the last row can still be clicked; a
/// picker at its own height does not scroll.
#[test]
fn a_capped_pick_card_scrolls_its_rows() {
    let rows: Vec<OverlayRow> = (1..=9)
        .map(|n| {
            row(
                &format!("r{n}"),
                n,
                Some(["A", "B", "C"][usize::from(n - 1) / 3]),
            )
        })
        .collect();
    for s in [1.0_f32, 2.25] {
        let f = face_of(&pick(rows.clone()));
        let h = Harness::new(s, 312, 200, || DictationWidget::new().unwrap());
        let model = Rc::new(VecModel::<WidgetItem>::default());
        h.comp.set_items(ModelRc::from(model.clone()));
        set_face(&h.comp, &model, &f);
        h.comp.set_win_w(312.0);
        h.comp.set_win_h(200.0);
        h.comp.set_foot(22.0);
        h.advance(500);
        assert!(h.comp.get_box_h() < 200.0, "scale {s}: the box is capped");
        let picked = Rc::new(RefCell::new(Vec::<String>::new()));
        let sink = Rc::clone(&picked);
        h.comp
            .on_pick(move |id| sink.borrow_mut().push(id.to_string()));
        for _ in 0..20 {
            h.wheel(156.0, 100.0, 0.0, -120.0);
            h.advance(0);
        }
        let scroll = h.comp.get_rows_scroll();
        assert!(scroll > 0.0, "scale {s}: the rows did not scroll");
        // The last row sits at the foot of the scrolled list.
        let last = 2.0 + 12.0 + 30.0 * 9.0 + 20.0 * 3.0 - 1.0 - 6.0 - 15.0;
        h.click(156.0, h.comp.get_box_y() + last - scroll);
        assert_eq!(*picked.borrow(), ["r9"], "scale {s}");
    }
    let (h, _m) = card(1.0, &four());
    h.wheel(156.0, 80.0, 0.0, -120.0);
    h.advance(0);
    assert_eq!(h.comp.get_rows_scroll(), 0.0);
}

// ---------------------------------------------------------------------------------------------------------------------
// Never takes focus (N18)
// ---------------------------------------------------------------------------------------------------------------------

#[test]
#[cfg(windows)]
fn the_style_is_never_active_off_the_taskbar_and_on_top() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    };
    let s = win::widget_ex_style(WS_EX_APPWINDOW);
    assert_ne!(s & WS_EX_NOACTIVATE, 0);
    assert_ne!(s & WS_EX_TOOLWINDOW, 0);
    assert_ne!(s & WS_EX_TOPMOST, 0);
    assert_eq!(s & WS_EX_APPWINDOW, 0);
}

/// Makes a plain popup Win32 window at the parking spot: no monitor ever shows it.
#[cfg(windows)]
fn parked_popup() -> isize {
    parked_window(windows_sys::Win32::UI::WindowsAndMessaging::WS_POPUP)
}

/// A window of the system's STATIC class at the parking spot with `style`: `WS_POPUP` for a plain popup, or winit's
/// undecorated style (`WS_CAPTION` kept), which Windows holds to its minimum tracking size. Never shown.
#[cfg(windows)]
fn parked_window(style: u32) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::CreateWindowExW;
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let (x, y) = flare_win::window_park::parked_origin();
    // SAFETY: creates a window of the system's STATIC class on this thread, at the parking spot; the test destroys
    // it before it ends.
    let h = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            style,
            x,
            y,
            480,
            200,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    assert!(!h.is_null(), "the popup window is made");
    h as isize
}

/// Drives the real widget (`dictation_widget::set`) against a stand-in popup whose handle appears only after a few
/// timer ticks, as the winit window does (it is made in the event loop, after `show()`).
#[cfg(windows)]
struct Rig {
    popup: isize,
    polls: Rc<std::cell::Cell<u32>>,
    /// The software window the card draws in (a real run's winit window follows the hwnd's size and scale).
    win: Rc<slint::platform::software_renderer::MinimalSoftwareWindow>,
}

#[cfg(windows)]
impl Rig {
    fn new(late_by: u32, displays: Rc<RefCell<Display>>) -> Rig {
        Rig::with(late_by, displays, parked_popup(), true)
    }

    /// A rig on the window `popup`, on a surface with or without alpha.
    fn with(late_by: u32, displays: Rc<RefCell<Display>>, popup: isize, alpha: bool) -> Rig {
        let polls = Rc::new(std::cell::Cell::new(0u32));
        let p = Rc::clone(&polls);
        crate::dictation_widget::test_sources(
            move |_| {
                p.set(p.get() + 1);
                (p.get() > late_by).then_some(popup)
            },
            move || Some(*displays.borrow()),
        );
        let win = crate::ui_harness::provide_window(80, 72);
        // A surface with alpha: the chip and the picker with room for their shadows (nextest runs each test alone).
        crate::dictation_widget::set_alpha_surface(alpha);
        Rig { popup, polls, win }
    }
}

#[cfg(windows)]
impl Drop for Rig {
    fn drop(&mut self) {
        crate::dictation_widget::close();
        // SAFETY: destroys the window this rig made, on the thread that made it.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(self.popup as _);
        }
    }
}

#[cfg(windows)]
fn monitor(x: i32, scale: f64) -> Display {
    Display {
        work: Bounds {
            x,
            y: 0,
            w: (1920.0 * scale) as i32,
            h: (1040.0 * scale) as i32,
        },
        scale,
    }
}

#[cfg(windows)]
fn show(state: &OverlayState) {
    crate::dictation_widget::set(Some(state), &|| None, true);
}

#[test]
#[cfg(windows)]
fn the_window_never_takes_focus() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };
    let displays = Rc::new(RefCell::new(monitor(0, 1.0)));
    let rig = Rig::new(3, displays);
    // SAFETY: reads the foreground window handle.
    let fg_before = unsafe { GetForegroundWindow() } as isize;
    show(&listening("", 0.0));
    // The window has no handle yet: the widget exists, wants to show, and waits.
    let s = crate::dictation_widget::snapshot();
    assert!(s.exists && !s.visible, "{s:?}");
    // The event loop makes the window a few ticks later; the widget picks it up and shows it without being asked again.
    for _ in 0..10 {
        crate::ui_harness::advance_clock(10);
    }
    assert!(rig.polls.get() > 3, "the handle was never fetched again");
    let s = crate::dictation_widget::snapshot();
    assert!(s.visible, "the card never appeared: {s:?}");
    assert!(!s.focusable && s.topmost, "{s:?}");
    let ex = win::ex_style(rig.popup);
    assert_ne!(
        ex & WS_EX_TRANSPARENT,
        0,
        "clicks must pass while listening"
    );
    // A pick face catches clicks, and the never-activate bits survive the toggle.
    show(&pick(vec![row("a", 1, None), row("b", 2, None)]));
    let ex = win::ex_style(rig.popup);
    assert_eq!(ex & WS_EX_TRANSPARENT, 0, "the picker must catch clicks");
    for bit in [WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST] {
        assert_ne!(ex & bit, 0, "style bit {bit:#x} lost on the pick toggle");
    }
    // So does a failed recording's face, for its buttons. The next face lets clicks through again.
    show(&listening("", 0.0));
    assert_ne!(win::ex_style(rig.popup) & WS_EX_TRANSPARENT, 0);
    show(&failed());
    let ex = win::ex_style(rig.popup);
    assert_eq!(ex & WS_EX_TRANSPARENT, 0, "\"Try again\" must be pressable");
    for bit in [WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST] {
        assert_ne!(ex & bit, 0, "style bit {bit:#x} lost on the failed face");
    }
    for state in [
        OverlayState::Transcribing,
        OverlayState::Note {
            message: STOPPED.into(),
            tone: Tone::Warn,
        },
    ] {
        show(&state);
        assert_ne!(
            win::ex_style(rig.popup) & WS_EX_TRANSPARENT,
            0,
            "clicks must pass: {state:?}"
        );
    }
    show(&pick(vec![row("a", 1, None), row("b", 2, None)]));
    // Something rewrote the style behind our back (winit does on a flag change): the next update puts it back.
    // SAFETY: sets the extended style of the rig's own window.
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
            rig.popup as _,
            windows_sys::Win32::UI::WindowsAndMessaging::GWL_EXSTYLE,
            0,
        );
    }
    show(&pick(vec![row("a", 1, None)]));
    assert_ne!(win::ex_style(rig.popup) & WS_EX_NOACTIVATE, 0);
    // SAFETY: reads the foreground window handle.
    let fg_after = unsafe { GetForegroundWindow() } as isize;
    assert_eq!(fg_before, fg_after, "the widget changed the foreground");
    assert_ne!(fg_after, rig.popup);
    crate::dictation_widget::hide();
    assert!(!win::is_visible(rig.popup));
    assert!(!crate::dictation_widget::snapshot().visible);
}

#[test]
#[cfg(windows)]
fn a_size_change_keeps_the_monitor_it_opened_on() {
    let chip = widget_size(None, None, false);
    let picker = widget_size(Some(2 + 12 + 60), None, false);
    let displays = Rc::new(RefCell::new(monitor(0, 1.0)));
    let rig = Rig::new(0, Rc::clone(&displays));
    show(&listening("", 0.0));
    let first = crate::dictation_widget::snapshot().bounds;
    assert_eq!(first, bounds_for(monitor(0, 1.0).work, 1.0, chip));
    // The pointer goes to a second monitor at another scale; the window grows for the picker.
    *displays.borrow_mut() = monitor(1920, 2.25);
    show(&pick(vec![row("a", 1, None), row("b", 2, None)]));
    let grown = crate::dictation_widget::snapshot().bounds;
    assert_eq!(
        grown,
        bounds_for(monitor(0, 1.0).work, 1.0, picker),
        "the card jumped monitors in the middle of a session"
    );
    // The next show goes where the pointer is.
    crate::dictation_widget::hide();
    show(&listening("", 0.0));
    let again = crate::dictation_widget::snapshot().bounds;
    assert_eq!(again, bounds_for(monitor(1920, 2.25).work, 2.25, chip));
    drop(rig);
}

/// Spec 3 and 7: the window takes the picker's size before the grow, and keeps it through the picked look (120 ms)
/// and the fold (350 ms); only then does the chip show the next face and the window shrink to it.
#[test]
#[cfg(windows)]
fn the_window_grows_before_the_picker_and_shrinks_after_the_fold() {
    let displays = Rc::new(RefCell::new(monitor(0, 1.0)));
    let rig = Rig::new(0, displays);
    show(&listening("", 0.0));
    crate::dictation_widget::force_motion();
    assert_eq!(crate::dictation_widget::snapshot().width, 80);
    show(&pick(vec![row("a", 1, None), row("b", 2, None)]));
    let s = crate::dictation_widget::snapshot();
    assert_eq!((s.width, s.height), (312, 74 + 50), "the window grew first");
    show(&OverlayState::Sending { to: "tab 2".into() });
    let s = crate::dictation_widget::snapshot();
    assert_eq!(s.width, 312, "the window waits for the fold");
    crate::ui_harness::advance_clock(130);
    crate::ui_harness::advance_clock(360);
    crate::ui_harness::advance_clock(20);
    let s = crate::dictation_widget::snapshot();
    assert_eq!((s.width, s.height, s.phase), (80, 72, 4), "{s:?}");
    assert_eq!(s.chip, flare_dictation::tape::ChipFace::Working.number());
    show(&OverlayState::Sent { to: "tab 2".into() });
    assert_eq!(
        crate::dictation_widget::snapshot().chip,
        flare_dictation::tape::ChipFace::Done.number()
    );
    drop(rig);
}

/// A new list while the picker is up (a second recording finished): the rows and the window follow it, and a fold
/// under way is called off.
#[test]
#[cfg(windows)]
fn a_new_list_while_picking_updates_the_rows_and_the_window() {
    let displays = Rc::new(RefCell::new(monitor(0, 1.0)));
    let rig = Rig::new(0, displays);
    show(&pick(vec![row("a", 1, None), row("b", 2, None)]));
    assert_eq!(crate::dictation_widget::snapshot().height, 74 + 50);
    show(&pick(vec![row("c", 1, None)]));
    let s = crate::dictation_widget::snapshot();
    assert_eq!(s.height, 44 + 50, "the window follows the new list");
    assert_eq!(
        s.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["c"]
    );
    // A list arriving during the fold calls it off: the picker stays.
    show(&OverlayState::Sending { to: "tab 1".into() });
    show(&pick(vec![row("d", 1, None), row("e", 2, None)]));
    for _ in 0..6 {
        crate::ui_harness::advance_clock(100);
    }
    let s = crate::dictation_widget::snapshot();
    assert_eq!((s.phase, s.width, s.height), (3, 312, 74 + 50), "{s:?}");
    drop(rig);
}

/// A note from another app: the window grows for its measured toast, and the chip stays beside the toast until the
/// service hides the widget; a note with no toast leaves after its hold.
#[test]
#[cfg(windows)]
fn a_note_sizes_the_window_for_its_toast_and_a_plain_end_leaves() {
    use flare_dictation::tape::ChipFace;
    let displays = Rc::new(RefCell::new(monitor(0, 1.0)));
    let rig = Rig::new(0, displays);
    show(&listening("", 0.0));
    show(&OverlayState::Note {
        message: "No agent tab to send to, copied".into(),
        tone: Tone::Warn,
    });
    let s = crate::dictation_widget::snapshot();
    assert!(s.width > 80, "the window is wider for the toast: {s:?}");
    assert!(s.height > 72 + 8 + 10, "and taller: {s:?}");
    assert_eq!(s.toast, "No agent tab to send to, copied");
    for _ in 0..20 {
        crate::ui_harness::advance_clock(100);
    }
    assert_eq!(
        crate::dictation_widget::snapshot().chip,
        ChipFace::Kept.number(),
        "the chip stays beside its toast"
    );
    // Sent: no toast, the check holds 920 ms then leaves in 330 ms.
    show(&listening("", 0.0));
    show(&OverlayState::Sent { to: "tab 1".into() });
    let s = crate::dictation_widget::snapshot();
    assert_eq!(
        (s.width, s.height, s.chip),
        (80, 72, ChipFace::Done.number())
    );
    for _ in 0..14 {
        crate::ui_harness::advance_clock(100);
    }
    assert_eq!(
        crate::dictation_widget::snapshot().chip,
        0,
        "the chip has left"
    );
    drop(rig);
}

/// A quiet end with a toast ("Heard nothing"): the chip has no glyph, so it leaves at once (spec 2.2) and the toast
/// stays on its own (review of #413: an empty 28 px box sat under the toast for 3 s).
#[test]
#[cfg(windows)]
fn a_quiet_note_leaves_the_chip_and_keeps_its_toast() {
    use flare_dictation::tape::ChipFace;
    let displays = Rc::new(RefCell::new(monitor(0, 1.0)));
    let rig = Rig::new(0, displays);
    show(&listening("", 0.0));
    show(&OverlayState::Note {
        message: "Heard nothing".into(),
        tone: Tone::Quiet,
    });
    let s = crate::dictation_widget::snapshot();
    assert_eq!(s.toast, "Heard nothing");
    for _ in 0..5 {
        crate::ui_harness::advance_clock(100);
    }
    let s = crate::dictation_widget::snapshot();
    assert_eq!(
        s.chip,
        ChipFace::None.number(),
        "the quiet chip has left: {s:?}"
    );
    assert_eq!(s.toast, "Heard nothing", "the toast stays");
    drop(rig);
}

/// Hidden, the widget runs no clock: not the chip's frame clock (hidden while listening), not an end face's leave,
/// not a picker's fold (2026-12-15 review: nothing ticks behind a hidden window).
#[test]
#[cfg(windows)]
fn a_hidden_widget_runs_no_clock() {
    let displays = Rc::new(RefCell::new(monitor(0, 1.0)));
    let rig = Rig::new(0, displays);
    show(&listening("", 0.4));
    crate::dictation_widget::force_motion();
    assert!(
        crate::dictation_widget::clocks().0,
        "the frame clock runs while listening"
    );
    crate::dictation_widget::hide();
    assert_eq!(
        crate::dictation_widget::clocks(),
        (false, false, false),
        "hidden while listening"
    );
    show(&listening("", 0.4));
    show(&OverlayState::Sent { to: "tab 1".into() });
    assert!(
        crate::dictation_widget::clocks().1,
        "the check's leave is timed"
    );
    crate::dictation_widget::hide();
    assert_eq!(
        crate::dictation_widget::clocks(),
        (false, false, false),
        "hidden during an end face"
    );
    show(&pick(vec![row("a", 1, None), row("b", 2, None)]));
    show(&OverlayState::Sending { to: "tab 1".into() });
    assert!(crate::dictation_widget::clocks().2, "the fold is timed");
    crate::dictation_widget::hide();
    assert_eq!(
        crate::dictation_widget::clocks(),
        (false, false, false),
        "hidden during the fold"
    );
    drop(rig);
}

/// Once an end face's chip has left (face 0), its frame clock stops at once, though the window stays up until the
/// service hides it (review of the swelling blob, 2026-12-16: the blob was painted at 60 fps, unseen, for up to 1.75 s
/// after "Sent to" left).
#[test]
#[cfg(windows)]
fn the_frame_clock_stops_when_the_chip_has_left() {
    use flare_dictation::tape::ChipFace;
    let displays = Rc::new(RefCell::new(monitor(0, 1.0)));
    let rig = Rig::new(0, displays);
    show(&listening("", 0.4));
    crate::dictation_widget::force_motion();
    show(&OverlayState::Sent { to: "tab 1".into() });
    assert!(
        crate::dictation_widget::clocks().0,
        "the check blooms on the frame clock"
    );
    for _ in 0..14 {
        crate::ui_harness::advance_clock(100);
    }
    let s = crate::dictation_widget::snapshot();
    assert_eq!(s.chip, ChipFace::None.number(), "the chip has left: {s:?}");
    assert_eq!(
        crate::dictation_widget::clocks(),
        (false, false, false),
        "nothing ticks for a chip that is gone"
    );
    // The next recording starts the clock again.
    show(&listening("", 0.4));
    assert!(crate::dictation_widget::clocks().0);
    drop(rig);
}

/// A failed recording's face stays for up to three minutes: once its glyph is drawn nothing ticks, the chip and the
/// button stay, and the next recording starts the clock again.
#[test]
#[cfg(windows)]
fn a_failed_recordings_face_stands_still_after_its_glyph() {
    use flare_dictation::tape::ChipFace;
    let displays = Rc::new(RefCell::new(monitor(0, 1.0)));
    let rig = Rig::new(0, displays);
    show(&listening("", 0.4));
    crate::dictation_widget::force_motion();
    show(&failed());
    assert!(crate::dictation_widget::clocks().0, "the glyph is drawn");
    for _ in 0..200 {
        crate::ui_harness::advance_clock(16);
    }
    assert_eq!(crate::dictation_widget::clocks(), (false, false, false));
    let s = crate::dictation_widget::snapshot();
    assert_eq!(s.chip, ChipFace::Error.number(), "{s:?}");
    assert_eq!(s.toast, STOPPED);
    show(&listening("", 0.4));
    assert!(crate::dictation_widget::clocks().0);
    drop(rig);
}

/// The card's window as Windows leaves it after a `place`: the hwnd's size, at the monitor's scale. The clock moves on
/// by `ms` (a timer may place the window again: the window follows at once), then the parts are read.
#[cfg(windows)]
fn settle_and_read(rig: &Rig, scale: f32, ms: u64) -> crate::dictation_widget::Geometry {
    let follow = || {
        let g = crate::dictation_widget::geometry().expect("the widget exists");
        rig.win
            .dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                scale_factor: scale,
            });
        rig.win.set_size(slint::PhysicalSize::new(
            g.bounds.w as u32,
            g.bounds.h as u32,
        ));
    };
    follow();
    crate::ui_harness::advance_clock(ms);
    follow();
    crate::ui_harness::advance_clock(0);
    crate::dictation_widget::geometry().expect("the widget exists")
}

/// Where a part's bottom centre lands on the screen, in device pixels: (2 x centre x, bottom y). The centre is doubled
/// so a half pixel shows.
#[cfg(windows)]
fn foot_on_screen(b: Bounds, scale: f32, r: (f32, f32, f32, f32)) -> (f64, f64) {
    let s = f64::from(scale);
    let (x, y, w, h) = (
        f64::from(r.0),
        f64::from(r.1),
        f64::from(r.2),
        f64::from(r.3),
    );
    (
        2.0 * f64::from(b.x) + s * (2.0 * x + w),
        f64::from(b.y) + s * (y + h),
    )
}

/// Rule 1395 (Max, 2026-12-16: "the recording widget and the done widget or sent widget, they're all in different
/// places, some sitting a bit higher than others"): from show to hide the chip's centre and bottom edge sit on the
/// same device pixel for every face, at all eight scales: listening (80 px), working (44 px), the end faces (28 px),
/// beside a toast of either width parity, the picker's closed box, and a show that follows a taller face. The toast
/// grows up above the chip and the picker grows up from it; nothing moves the chip.
#[test]
#[cfg(windows)]
fn the_chip_holds_one_spot_for_every_face_at_all_eight_scales() {
    one_spot_for_every_face(flare_dictation::tape::ChipLook::Blob);
}

/// Rule 1691 with rule 1395: every form holds one spot too, its slot's foot on the look's own anchor (its cap less
/// half a slot up, so the window stands on the work area's foot and the loudest body fits about the centre), and the
/// toast sits 8 px above the look's reach, at all eight scales.
#[test]
#[cfg(windows)]
fn each_form_holds_one_spot_for_every_face_at_all_eight_scales() {
    for look in flare_dictation::tape::ChipLook::ALL
        .into_iter()
        .filter(|l| l.is_form())
    {
        one_spot_for_every_face(look);
    }
}

#[cfg(windows)]
fn one_spot_for_every_face(look: flare_dictation::tape::ChipLook) {
    crate::dictation_widget::set_look(look);
    let lift = f64::from(crate::dictation_widget::anchor_of(look));
    let above = f64::from(look.reach()) + 8.0;
    for s in SCALES {
        let s64 = f64::from(s);
        // A second monitor with an odd work-area width.
        let work = Bounds {
            x: 2560,
            y: 0,
            w: (1920.0 * s64) as i32 | 1,
            h: (1040.0 * s64) as i32,
        };
        let displays = Rc::new(RefCell::new(Display { work, scale: s64 }));
        let rig = Rig::new(0, displays);
        let mut anchor: Option<(f64, f64)> = None;
        let mut check = |what: &str, ms: &[u64]| {
            for &t in ms {
                let g = settle_and_read(&rig, s, t);
                let at = format!("scale {s}, {what}, {t} ms");
                if g.picking {
                    let got = foot_on_screen(g.bounds, s, g.picker);
                    let a = anchor.expect("a chip face comes first");
                    assert!(
                        (got.0 - a.0).abs() < 0.02 && (got.1 - a.1).abs() < 0.02,
                        "{at}: the picker's box left the chip's spot: {got:?} vs {a:?} ({g:?})"
                    );
                    continue;
                }
                if g.face != 0 && !g.leaving {
                    let got = foot_on_screen(g.bounds, s, g.chip);
                    let a = *anchor.get_or_insert(got);
                    assert!(
                        (got.0 - a.0).abs() < 0.02 && (got.1 - a.1).abs() < 0.02,
                        "{at}: the chip moved: {got:?} vs {a:?} ({g:?})"
                    );
                }
                if let Some(r) = g.toast {
                    let a = anchor.expect("a chip face comes first");
                    let got = foot_on_screen(g.bounds, s, r);
                    // Doubled units: the toast is snapped to whole pixels, so its centre may be half a pixel off.
                    assert!(
                        (got.0 - a.0).abs() <= 1.0 + 1e-3,
                        "{at}: the toast is off the chip's centre: {got:?} vs {a:?}"
                    );
                    let want = a.1 - above * s64;
                    assert!(
                        (got.1 - want).abs() <= 1.0,
                        "{at}: the toast's foot is not 8 px above the largest blob: {} vs {want}",
                        got.1
                    );
                }
            }
        };
        let steps: &[u64] = &[0, 16, 50, 120, 400];
        // One dictation: starting, listening, working, the picker, the fold, sending and sent.
        show(&OverlayState::Listening {
            text: String::new(),
            level: 0.0,
            starting: true,
        });
        crate::dictation_widget::force_motion();
        check("starting", steps);
        show(&listening("hello", 0.6));
        check("listening", steps);
        show(&OverlayState::Transcribing);
        check("transcribing", steps);
        show(&pick(vec![
            row("a", 1, None),
            row("b", 2, None),
            row("c", 3, None),
        ]));
        check("the picker", &[0, 8, 16, 100, 400]);
        show(&OverlayState::Sending { to: "tab 2".into() });
        check("the fold", &[0, 130, 360, 20, 16, 100, 400]);
        show(&OverlayState::Sent { to: "tab 2".into() });
        check("sent", &[0, 16, 50, 120, 400]);
        crate::dictation_widget::hide();
        // The anchor is the monitor's, the same at the next show.
        for (i, msg) in [
            "No agent tab to send to, copied",
            "Typed into Web, press Enter there",
            "Not sent, copied!",
        ]
        .into_iter()
        .enumerate()
        {
            show(&listening("", 0.2));
            check("listening again", steps);
            show(&OverlayState::Note {
                message: msg.into(),
                tone: Tone::Warn,
            });
            check(&format!("note {i}"), steps);
            crate::dictation_widget::hide();
        }
        // A failed recording: its toast is taller and wider, with two buttons.
        show(&listening("", 0.2));
        check("listening before a failure", steps);
        show(&failed());
        check("a failed recording", steps);
        crate::dictation_widget::hide();
        // A show after a taller face: the chip does not slide in from where the last face had it.
        show(&listening("", 0.2));
        check("listening after a toast", steps);
        show(&OverlayState::Transcribing);
        check("transcribing after a toast", steps);
        show(&OverlayState::Note {
            message: "Heard nothing".into(),
            tone: Tone::Quiet,
        });
        check("a quiet note", steps);
        let a = anchor.expect("measured");
        // On a whole device pixel, within a pixel of the work area's centre and 22 css px above its foot.
        assert!(
            (a.0 - a.0.round()).abs() < 0.02 && (a.0.round() as i64) % 2 == 0,
            "scale {s}: centre {a:?}"
        );
        assert!((a.1 - a.1.round()).abs() < 0.02, "scale {s}: bottom {a:?}");
        let mid2 = 2.0 * f64::from(work.x) + f64::from(work.w);
        assert!(
            (a.0 - mid2).abs() <= 2.0,
            "scale {s}: {a:?} vs the centre {mid2}"
        );
        let foot = f64::from(work.y + work.h) - (lift * s64).round();
        assert!(
            (a.1 - foot).abs() < 0.02,
            "scale {s}: bottom {} vs {foot}",
            a.1
        );
        drop(rig);
    }
    crate::dictation_widget::set_look(flare_dictation::tape::ChipLook::Blob);
}

/// Rule 1395: winit's undecorated window keeps `WS_CAPTION`, so Windows holds it to its minimum tracking size and a
/// flat blob's 52 px window can come out bigger. The widget reads the rectangle back and grows its bounds
/// upward, so the chip's bottom edge stays on the anchor, at all eight scales.
#[test]
#[cfg(windows)]
fn a_window_windows_keeps_taller_grows_up_and_the_chip_stays() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        WS_BORDER, WS_CAPTION, WS_CLIPSIBLINGS, WS_SYSMENU,
    };
    let mut grown = 0;
    for s in SCALES {
        let s64 = f64::from(s);
        let display = monitor(0, s64);
        let displays = Rc::new(RefCell::new(display));
        let style = WS_CAPTION | WS_BORDER | WS_CLIPSIBLINGS | WS_SYSMENU;
        let rig = Rig::with(0, displays, parked_window(style), false);
        show(&listening("", 0.2));
        let want = bounds_for(display.work, s64, widget_size(None, None, true));
        let g = crate::dictation_widget::geometry().expect("shown");
        let real = win::rect(rig.popup).expect("a rect");
        // Under --e2e the window stays parked; the bounds it would have are what it reads back, grown about the anchor.
        assert_eq!(
            (real.w, real.h),
            (g.bounds.w, g.bounds.h),
            "scale {s}: the bounds are the window's"
        );
        assert_eq!(
            g.bounds.x + g.bounds.w / 2,
            want.x + want.w / 2,
            "scale {s}: the centre moved"
        );
        assert_eq!(
            g.bounds.y + g.bounds.h,
            want.y + want.h,
            "scale {s}: the foot moved"
        );
        if real.h > want.h || real.w > want.w {
            grown += 1;
        }
        let g = settle_and_read(&rig, s, 400);
        let foot = foot_on_screen(g.bounds, s, g.chip);
        let anchor = f64::from(display.work.y + display.work.h) - (22.0 * s64).round();
        assert!(
            (foot.1 - anchor).abs() < 0.02,
            "scale {s}: the chip's foot {} vs {anchor}",
            foot.1
        );
        crate::dictation_widget::hide();
        drop(rig);
    }
    // Since the blob (2026-12-16) the flat window is 52 x 52 css px, above Windows' minimum tracking size at every
    // scale, so it is usually kept as asked; the read-back still holds the anchor should Windows keep it bigger.
    let _ = grown;
}

// ---------------------------------------------------------------------------------------------------------------------
// macOS: the floating picker panel (rule 1139), with a stand-in playing the window: nothing is shown, no focus taken
// ---------------------------------------------------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod mac_panel {
    use super::*;
    use crate::dictation_widget::{Display, win};

    const HANDLE: isize = 0x5150;

    /// The real widget (`dictation_widget::set`) against a stand-in window whose handle appears a few timer ticks
    /// after `show()`, as winit's does, on a 1440 x 875 visible frame in points (scale 1, as the Mac panel is placed).
    struct Rig;

    impl Rig {
        fn new(late_by: u32) -> Rig {
            win::stand_in(Some(HANDLE));
            let polls = Rc::new(std::cell::Cell::new(0u32));
            crate::dictation_widget::test_sources(
                move |_| {
                    polls.set(polls.get() + 1);
                    (polls.get() > late_by).then_some(HANDLE)
                },
                || {
                    Some(Display {
                        work: Bounds {
                            x: 0,
                            y: 25,
                            w: 1440,
                            h: 875,
                        },
                        scale: 1.0,
                    })
                },
            );
            crate::ui_harness::provide_window(80, 72);
            crate::dictation_widget::set_alpha_surface(true);
            Rig
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            crate::dictation_widget::close();
            win::stand_in(None);
        }
    }

    fn show(state: &OverlayState) {
        crate::dictation_widget::set(Some(state), &|| None, false);
    }

    fn panel() -> win::StandIn {
        win::stand_in_state().expect("the stand-in")
    }

    #[test]
    fn the_panel_floats_never_activates_and_catches_clicks_only_while_picking() {
        let _rig = Rig::new(3);
        show(&listening("", 0.0));
        // No handle yet: the widget waits, then picks the window up on its own.
        assert!(!crate::dictation_widget::snapshot().visible);
        for _ in 0..10 {
            crate::ui_harness::advance_clock(10);
        }
        let s = crate::dictation_widget::snapshot();
        assert!(s.visible, "the card never appeared: {s:?}");
        assert!(!s.focusable && s.topmost, "{s:?}");
        let p = panel();
        assert!(
            p.prepared && p.through,
            "clicks pass while listening: {p:?}"
        );
        assert!(!p.watching_away);
        // Bottom centre of the visible frame, the chip's foot 22 pt up (the window's on the frame's foot), 80 x 72 pt.
        assert_eq!(
            p.placed,
            Some(Bounds {
                x: 680,
                y: 25 + 875 - 72,
                w: 80,
                h: 72
            })
        );
        // The picker catches clicks and grows; it watches for a click in another app.
        show(&pick(vec![row("a", 1, None), row("b", 2, None)]));
        let p = panel();
        assert!(!p.through, "the picker must catch clicks");
        assert!(p.watching_away);
        assert_eq!(p.placed.map(|b| (b.w, b.h)), Some((312, 74 + 50)));
        let s = crate::dictation_widget::snapshot();
        assert_eq!(s.phase, 3);
        assert_eq!(
            s.items.iter().map(|i| i.n).collect::<Vec<_>>(),
            vec![1, 2],
            "the rows keep their digits"
        );
        // Sending: clicks pass again and the watch ends.
        show(&OverlayState::Sending { to: "tab 1".into() });
        let p = panel();
        assert!(p.through && !p.watching_away, "{p:?}");
        crate::dictation_widget::hide();
        assert!(!panel().visible);
        assert!(!crate::dictation_widget::snapshot().visible);
    }

    #[test]
    fn hiding_while_picking_ends_the_click_away_watch() {
        let _rig = Rig::new(0);
        show(&pick(vec![row("a", 1, None)]));
        assert!(panel().watching_away);
        crate::dictation_widget::hide();
        assert!(!panel().watching_away);
    }

    #[test]
    fn a_row_click_leaves_the_app_in_front_or_gives_it_the_focus_back() {
        let _rig = Rig::new(0);
        win::with_stand_in(|s| s.front = Some(777));
        show(&pick(vec![row("a", 1, None)]));
        // The never-activate switch held: Flare is not active, nothing to hand back.
        crate::dictation_widget::on_row_click("a".into());
        assert!(panel().handed_back.is_empty());
        // A system without the switch: the click activated Flare, so the app in front gets the focus back.
        show(&pick(vec![row("a", 1, None)]));
        win::with_stand_in(|s| s.active = true);
        crate::dictation_widget::on_row_click("a".into());
        let p = panel();
        assert_eq!(p.handed_back, vec![777]);
        assert!(!p.active);
    }

    /// A failed recording's face catches clicks for its buttons, but a click in another app leaves it there. A press
    /// on a button gives the focus back like a row does.
    #[test]
    fn a_failed_recordings_face_catches_clicks_and_keeps_the_app_in_front() {
        for press in [
            crate::dictation_widget::on_retry_click as fn(),
            crate::dictation_widget::on_dismiss_click,
        ] {
            let _rig = Rig::new(0);
            win::with_stand_in(|s| s.front = Some(777));
            show(&listening("", 0.0));
            assert!(panel().through);
            show(&failed());
            let p = panel();
            assert!(!p.through, "the buttons catch clicks: {p:?}");
            assert!(!p.watching_away, "only the picker watches: {p:?}");
            press();
            assert!(panel().handed_back.is_empty(), "Flare was never active");
            win::with_stand_in(|s| s.active = true);
            press();
            assert_eq!(panel().handed_back, vec![777]);
            // The person went to Flare's own window meanwhile: the pointer over a button sees that, so the press
            // leaves Flare in front.
            win::with_stand_in(|s| {
                s.front = None;
                s.active = true;
            });
            crate::dictation_widget::on_button_hover();
            press();
            assert_eq!(panel().handed_back, vec![777], "Flare stays in front");
            // Back in another app, and the click takes the focus: that app gets it.
            win::with_stand_in(|s| {
                s.front = Some(888);
                s.active = false;
            });
            crate::dictation_widget::on_button_hover();
            win::with_stand_in(|s| s.active = true);
            press();
            assert_eq!(panel().handed_back, vec![777, 888]);
            show(&OverlayState::Transcribing);
            assert!(panel().through);
        }
    }
}

/// Rule 1690: the widget is made once and kept, so a look picked between dictations (or during one) must reach the
/// window already made: its square, its foot on the work area and the slot's anchor follow the look on the next show,
/// and on the next frame while it shows.
#[test]
#[cfg(windows)]
fn a_look_picked_after_the_widget_was_made_takes_its_own_square() {
    use crate::dictation_widget::{anchor_of, set_look};
    use flare_dictation::tape::ChipLook;
    let s = 1.5f32;
    let displays = Rc::new(RefCell::new(monitor(0, f64::from(s))));
    let work = displays.borrow().work;
    let rig = Rig::new(0, displays);
    let expect = |look: ChipLook, at: &str| {
        let g = settle_and_read(&rig, s, 120);
        let side = if look == ChipLook::Blob {
            (80, 72)
        } else {
            let s = 2 * look.cap() as i32;
            (s, s)
        };
        let want = (
            (f64::from(side.0) * f64::from(s)).round() as i32,
            (f64::from(side.1) * f64::from(s)).round() as i32,
        );
        assert!(
            (g.bounds.w - want.0).abs() <= 1 && (g.bounds.h - want.1).abs() <= 1,
            "{at}: {look:?} window {:?}, want {want:?}",
            g.bounds
        );
        assert_eq!(
            g.bounds.y + g.bounds.h,
            work.y + work.h,
            "{at}: the window stands on the work area's foot"
        );
        let foot = foot_on_screen(g.bounds, s, g.chip).1;
        let want = f64::from(work.y + work.h) - f64::from(anchor_of(look)) * f64::from(s);
        assert!(
            (foot - want).abs() <= 1.0,
            "{at}: {look:?} slot foot {foot}, want {want}"
        );
    };
    set_look(ChipLook::Blob);
    show(&listening("", 0.0));
    expect(ChipLook::Blob, "first show");
    crate::dictation_widget::set(None, &|| None, true);
    crate::ui_harness::advance_clock(800);
    set_look(ChipLook::Lava);
    show(&listening("", 0.0));
    expect(ChipLook::Lava, "shown again after the switch");
    // Switched while it shows: the next frame takes the pill's square (the same as Lava's) and back to the blob's.
    set_look(ChipLook::Blob);
    show(&listening("", 0.3));
    expect(ChipLook::Blob, "switched back while showing");
    set_look(ChipLook::Pill);
    show(&listening("", 0.3));
    expect(ChipLook::Pill, "switched to the pill while showing");
    // A round 5 look takes its own, larger square.
    set_look(ChipLook::Halo);
    show(&listening("", 0.3));
    expect(ChipLook::Halo, "switched to the halo while showing");
    set_look(ChipLook::Blob);
}

/// Rule 1690: a look picked while the widget shows reaches it at once, with no new state from the service: its window
/// takes the look's own square, a still end face (reduced motion, so no frame clock) is painted in the new look for
/// that square, and a chip that has already left beside its toast does not come back.
#[test]
#[cfg(windows)]
fn a_look_picked_while_the_widget_shows_reaches_it_at_once() {
    use crate::dictation_widget::set_look;
    use flare_dictation::service::Tone;
    use flare_dictation::tape::ChipLook;
    let s = 1.0f32;
    let displays = Rc::new(RefCell::new(monitor(0, f64::from(s))));
    let rig = Rig::new(0, displays);
    set_look(ChipLook::Blob);
    show(&listening("", 0.0));
    crate::dictation_widget::force_reduced();
    show(&OverlayState::Sent { to: "tab 2".into() });
    let g = settle_and_read(&rig, s, 120);
    assert!(!g.blob_form, "the blob first");
    assert_eq!(g.bounds.w, 80, "the blob's square: {:?}", g.bounds);
    let blob_side = g.blob_side;
    set_look(ChipLook::Lava);
    let g = settle_and_read(&rig, s, 120);
    assert!(g.blob_form, "Lava's body, painted at once");
    assert!(
        g.blob_side > blob_side,
        "Lava's square ({}) is the blob's ({blob_side}) or smaller",
        g.blob_side
    );
    assert_eq!(g.bounds.w, 192, "Lava's own square: {:?}", g.bounds);
    // A quiet end: the chip leaves at once and its toast stays; a new look leaves the chip gone.
    show(&OverlayState::Note {
        message: "Still transcribing".into(),
        tone: Tone::Quiet,
    });
    crate::ui_harness::advance_clock(800);
    assert_eq!(settle_and_read(&rig, s, 120).face, 0, "the quiet chip left");
    set_look(ChipLook::Pill);
    assert_eq!(settle_and_read(&rig, s, 120).face, 0, "the chip stays gone");
    set_look(ChipLook::Blob);
}
