//! UI tests of the theme card, the editor and the switch question (M7 Task 37); headless only. The wall of
//! cards went with the theme menus (rule 1763); the card is left as the editor's preview.
//!
//! Every test runs on the headless harness (no window). Box geometry comes from the preview's out
//! properties (logical px); colours are read from the rendered frame. Keys and presses go through
//! the harness; nothing here reaches the real clipboard, registry or a visible window.

use slint::platform::Key;
use slint::{Color, ModelRc, VecModel};

use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{EditorWell, WallCard, WallPreview};

/// `Theme.accent-hi`, `Theme.accent` and `Theme.ground` (the pt-default values).
const ACCENT_HI: [u8; 4] = [0xf6, 0xa2, 0x5b, 255];
const ACCENT: [u8; 4] = [0xfe, 0x8f, 0x34, 255];
const GROUND: [u8; 4] = [23, 23, 23, 255];
const CHROME_TEXT: [u8; 4] = [0xde, 0xda, 0xcf, 255];

/// A card palette that shares no colour with the chrome.
const BG: [u8; 4] = [16, 24, 32, 255];
const FG: [u8; 4] = [190, 190, 255, 255];
const CURSOR: [u8; 4] = [255, 0, 200, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const YELLOW: [u8; 4] = [255, 255, 0, 255];
const BLUE: [u8; 4] = [60, 120, 255, 255];
const CYAN: [u8; 4] = [0, 255, 255, 255];
const RED: [u8; 4] = [255, 40, 40, 255];

const MAGENTA: [u8; 4] = [255, 0, 255, 255];

const CSS_W: u32 = 1000;
const CSS_H: u32 = 640;

fn colour(c: [u8; 4]) -> Color {
    Color::from_rgb_u8(c[0], c[1], c[2])
}

fn key(k: Key) -> String {
    char::from(k).to_string()
}

fn card(id: &str, name: &str, on: bool, edit: bool, x: f32, y: f32) -> WallCard {
    WallCard {
        id: id.into(),
        name: name.into(),
        on,
        edit,
        edit_name: format!("Edit {name}").into(),
        bg: colour(BG),
        fg: colour(FG),
        cursor: colour(CURSOR),
        green: colour(GREEN),
        yellow: colour(YELLOW),
        blue: colour(BLUE),
        cyan: colour(CYAN),
        red: colour(RED),
        x,
        y,
        // 0: the card's own 196 (no wall laid it out)
        w: 0.0,
    }
}

/// The ANSI and base names of the editor's twenty wells, in the order the plan draws them.
fn well_names() -> Vec<(&'static str, &'static str)> {
    let mut v = vec![
        ("bg", "Background"),
        ("fg", "Foreground"),
        ("cursor", "Cursor"),
        ("selection", "Selection"),
    ];
    for n in [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ] {
        v.push((n, n));
    }
    for n in [
        "brightBlack",
        "brightRed",
        "brightGreen",
        "brightYellow",
        "brightBlue",
        "brightMagenta",
        "brightCyan",
        "brightWhite",
    ] {
        v.push((n, n));
    }
    v
}

fn wells(wide: bool, open_at: Option<usize>) -> ModelRc<EditorWell> {
    let v: Vec<EditorWell> = well_names()
        .into_iter()
        .enumerate()
        .map(|(i, (k, label))| EditorWell {
            key: k.into(),
            label: label.into(),
            text: format!("#{:02x}{:02x}{:02x}", i * 10, 40, 200 - i * 5).into(),
            colour: Color::from_rgb_u8((i * 10) as u8, 40, (200 - i * 5) as u8),
            wide,
            open: open_at == Some(i),
        })
        .collect();
    ModelRc::new(VecModel::from(v))
}

fn harness(scale: f32) -> Harness<WallPreview> {
    let h = Harness::new(scale, CSS_W, CSS_H, || WallPreview::new().unwrap());
    h.comp.set_wells(wells(false, None));
    h.comp
        .set_preview(card("custom-preview", "Custom", true, false, 0.0, 0.0));
    h.advance(0);
    h
}

fn close(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

/// The device-pixel height of a hairline at `scale`, in logical px.
fn hair(scale: f32) -> f32 {
    scale.floor().max(1.0) / scale
}

fn near(p: [u8; 4], want: [u8; 4], tol: u8) -> bool {
    Frame::near(p, want, tol)
}

fn is_accent(p: [u8; 4]) -> bool {
    near(p, ACCENT_HI, 8) || near(p, ACCENT, 8)
}

fn metrics() -> serde_json::Value {
    serde_json::from_str(include_str!(
        "../../tests/fixtures/pt_settings_metrics.json"
    ))
    .unwrap()
}

fn center(x: f32, y: f32, w: f32, h: f32) -> (f32, f32) {
    (x + w / 2.0, y + h / 2.0)
}

#[test]
fn cards_are_196_wide_and_one_height_at_every_scale() {
    let m = metrics();
    for scale in SCALES {
        for chosen in [false, true] {
            let h = harness(scale);
            h.comp.set_solo(card("s", "Solo", chosen, true, 0.0, 0.0));
            h.advance(0);
            assert!(
                close(h.comp.get_solo_w(), 196.0, 0.01),
                "width {} at {scale}",
                h.comp.get_solo_w()
            );
            let want = 124.0 + 2.0 * hair(scale);
            assert!(
                close(h.comp.get_solo_h(), want, 0.01),
                "height {} want {want} at {scale} (chosen {chosen})",
                h.comp.get_solo_h()
            );
            assert!(close(h.comp.get_solo_label_h(), 32.0, 0.01));
        }
    }
    // Prism Terminal's own numbers, within one CSS px
    for (key, scale) in [("1", 1.0_f32), ("1.5", 1.5)] {
        let p = &m["scales"][key]["appearance"];
        let h = harness(scale);
        h.comp.set_solo(card("s", "Solo", true, true, 0.0, 0.0));
        h.advance(0);
        let num = |a: &str, b: &str| p[a][b].as_f64().unwrap() as f32;
        assert!(
            close(h.comp.get_solo_w(), num("termCard", "width"), 1.0),
            "card width at {scale}"
        );
        assert!(
            close(h.comp.get_solo_h(), num("termCard", "height"), 1.0),
            "card height {} vs {} at {scale}",
            h.comp.get_solo_h(),
            num("termCard", "height")
        );
        assert!(
            close(
                h.comp.get_solo_label_h(),
                num("termCardLabel", "height"),
                1.0
            ),
            "label height at {scale}"
        );
    }
}

#[test]
fn the_pencil_is_20_by_20_at_bottom_6_right_10() {
    for scale in SCALES {
        let h = harness(scale);
        h.comp.set_solo(card("s", "Solo", true, true, 0.0, 0.0));
        h.advance(0);
        let (sx, sy, sw, sh) = (
            h.comp.get_solo_x(),
            h.comp.get_solo_y(),
            h.comp.get_solo_w(),
            h.comp.get_solo_h(),
        );
        assert!(close(h.comp.get_solo_pencil_w(), 20.0, 0.01));
        assert!(close(h.comp.get_solo_pencil_h(), 20.0, 0.01));
        let right = sx + sw - (h.comp.get_solo_pencil_x() + 20.0);
        let bottom = sy + sh - (h.comp.get_solo_pencil_y() + 20.0);
        assert!(close(right, 10.0, 0.5), "right gap {right} at {scale}");
        assert!(close(bottom, 6.0, 0.5), "bottom gap {bottom} at {scale}");
    }
}

#[test]
fn the_pencil_only_appears_on_the_chosen_card() {
    let scale = 3.0;
    let h = harness(scale);
    // an unchosen card that is editable shows no pencil
    h.comp.set_solo(card("s", "Solo", false, true, 0.0, 0.0));
    h.advance(0);
    h.move_to(990.0, 630.0);
    let f = h.render();
    let px0 = ((h.comp.get_solo_x() + 160.0) * scale) as u32;
    let py0 = ((h.comp.get_solo_y() + 90.0) * scale) as u32;
    assert_eq!(f.count_where(px0, py0, px0 + 120, py0 + 100, is_accent), 0);
}

#[test]
fn the_preview_paints_the_cards_own_palette() {
    let scale = 3.0;
    let h = harness(scale);
    h.comp.set_solo(card("s", "Solo", false, false, 0.0, 0.0));
    h.advance(0);
    h.move_to(990.0, 630.0);
    let f = h.render();
    let x0 = (h.comp.get_solo_x() * scale) as u32;
    let y0 = (h.comp.get_solo_y() * scale) as u32;
    let (x1, y1) = (x0 + 196 * 3, y0 + 93 * 3);
    let count = |c: [u8; 4]| f.count_where(x0 + 3, y0 + 3, x1 - 3, y1, |p| near(p, c, 30));
    for (name, c) in [
        ("ground", BG),
        ("foreground", FG),
        ("green", GREEN),
        ("yellow", YELLOW),
        ("blue", BLUE),
        ("cyan", CYAN),
        ("red", RED),
    ] {
        assert!(count(c) > 4, "the {name} run is drawn ({})", count(c));
    }
    // the cursor block is 6 by 11
    let cur = count(CURSOR);
    let want = 6 * 11 * 9;
    assert!(
        cur >= want * 9 / 10 && cur <= want * 11 / 10,
        "cursor block {cur} px, want about {want}"
    );
    // the chrome's own ink and accent are nowhere in the preview
    assert_eq!(
        f.count_where(x0 + 3, y0 + 3, x1 - 3, y1, |p| near(p, CHROME_TEXT, 12)),
        0,
        "no chrome text colour in the preview"
    );
    assert_eq!(f.count_where(x0 + 3, y0 + 3, x1 - 3, y1, is_accent), 0);
}

#[cfg_attr(
    not(windows),
    ignore = "PT's baselines are Cascadia Mono's on Windows; the macOS twin is the_previews_text_sits_on_its_macos_baselines"
)]
#[test]
fn the_previews_text_sits_on_pts_baselines() {
    // Line 2 ("src docs run.sh") has no descenders, so the bottom of its ink is the baseline. Measured
    // on PT's own 05-settings-appearance frames, from the card's outer top edge: 35.0 css px at 100
    // percent, 34.67 at 150 and 35.67 at 225 (Chromium puts a baseline on a device pixel; 300 percent was not measured, its 35.5 is the middle). Flare's sat
    // 1.3 to 1.8 css px lower (audit V13, 2026-10-21): the same Cascadia Mono, a different centring
    // inside the 15.75 px line.
    baselines_hold(
        &[
            (1.0_f32, 35.0_f32, 0.2_f32),
            (1.5, 34.67, 0.2),
            // 225 percent sat 0.56 css px high under the old 0.6 tolerance (audit V13-preview, 2026-10-21)
            (2.25, 35.67, 0.2),
            // 300 percent was not measured: its 35.5 is the middle, so the band stays wide
            (3.0, 35.5, 0.6),
        ],
        "PT's",
    );
}

/// macOS twin of `the_previews_text_sits_on_pts_baselines`: the preview's face is Menlo there (no
/// Cascadia Mono), measured on the port (2026-11-08) with the same probe. A change in how the line
/// is centred moves these as it moved PT's.
#[cfg(not(windows))]
#[test]
fn the_previews_text_sits_on_its_macos_baselines() {
    baselines_hold(
        &[
            (1.0_f32, 35.0_f32, 0.2_f32),
            (1.5, 35.33, 0.2),
            (2.25, 35.56, 0.2),
            (3.0, 35.67, 0.2),
        ],
        "the macOS reference",
    );
}

fn baselines_hold(table: &[(f32, f32, f32)], whose: &str) {
    for &(scale, want, tol) in table {
        let h = harness(scale);
        h.comp.set_solo(card("s", "Solo", false, false, 0.0, 0.0));
        h.advance(0);
        h.move_to(990.0, 630.0);
        let f = h.render();
        let x0 = (h.comp.get_solo_x() * scale) as u32;
        let y0 = (h.comp.get_solo_y() * scale) as u32;
        let ink = |p: [u8; 4]| {
            (0..3)
                .map(|i| (i32::from(p[i]) - i32::from(BG[i])).abs())
                .sum::<i32>()
                > 60
        };
        // the band of line 2 only: from 1 px under line 1's descenders to line 3's ascenders
        let top = y0 + (26.0 * scale) as u32;
        let bottom = y0 + (42.0 * scale) as u32;
        let mut last = None;
        for py in top..bottom {
            if (x0 + 12 * scale as u32..x0 + 90 * scale as u32).any(|px| ink(f.px(px, py))) {
                last = Some(py);
            }
        }
        let last = last.expect("line 2 has ink");
        let baseline = (last + 1) as f32 / scale - h.comp.get_solo_y();
        assert!(
            close(baseline, want, tol),
            "line 2's baseline is {baseline} css px under the card's top at {scale}, {whose} is {want}"
        );
    }
}
fn open_editor(h: &Harness<WallPreview>) {
    h.comp.set_editor_open(true);
    h.advance(0);
    h.advance(5);
    h.advance(5);
    h.advance(5);
}

#[test]
fn the_editor_has_twenty_wells_in_order_and_a_preview() {
    for scale in [1.0_f32, 1.5, 2.25, 3.0] {
        for wide in [false, true] {
            let h = harness(scale);
            h.comp.set_wells(wells(wide, None));
            open_editor(&h);
            let col_w = h.comp.get_ed_col_w();
            let want_col = 86.0 + 8.0 + if wide { 214.0 } else { 118.0 };
            assert!(close(col_w, want_col, 0.01), "column {col_w} at {scale}");
            let gx = h.comp.get_ed_grid_x();
            let gy = h.comp.get_ed_grid_y();
            for (i, (k, _)) in well_names().into_iter().enumerate() {
                h.comp.set_swatch_key("".into());
                let col = (i % 2) as f32;
                let row = (i / 2) as f32;
                // the swatch is the right-hand 36 px of the field, flush right in the column
                let x = gx + col * (col_w + 24.0) + col_w - 10.0;
                let y = gy + row * 30.0 + 12.0;
                h.click(x, y);
                assert_eq!(
                    h.comp.get_swatch_key().as_str(),
                    k,
                    "well {i} at scale {scale} wide {wide}"
                );
            }
            // the preview card: 196 wide, beside the grid, named Custom and chosen
            assert!(close(h.comp.get_ed_card_w(), 196.0, 0.01));
            assert!(
                close(
                    h.comp.get_ed_card_x(),
                    gx + h.comp.get_ed_grid_w() + 24.0,
                    0.01
                ),
                "the card sits beside the grid"
            );
            assert!(close(
                h.comp.get_ed_card_h(),
                124.0 + 2.0 * hair(scale),
                0.01
            ));
        }
    }
    // pixels: the preview card wears the accent edge
    let scale = 3.0;
    let h = harness(scale);
    open_editor(&h);
    h.move_to(990.0, 630.0);
    let f = h.render();
    let cx = (h.comp.get_ed_card_x() * scale) as u32;
    let cy = (h.comp.get_ed_card_y() * scale) as u32;
    assert!(
        near(f.px(cx + 98 * 3, cy + 1), ACCENT_HI, 8),
        "the preview card is chosen"
    );
    // the box is the modal's: centred
    let bx = h.comp.get_ed_box_x();
    let bw = h.comp.get_ed_box_w();
    assert!(close(bx + bw / 2.0, 500.0, 0.5), "centred box");
    assert!(h.comp.get_ed_box_h() <= 640.0 * 0.85 + 0.5);
}

#[test]
fn the_first_well_takes_the_focus_on_open_and_the_focus_goes_back_on_close() {
    let h = harness(1.0);
    assert!(
        h.comp.get_page_has_focus(),
        "the page holds the focus first"
    );
    open_editor(&h);
    assert!(
        h.comp.get_ed_first_focused(),
        "the first well has the focus"
    );
    assert!(!h.comp.get_page_has_focus());
    h.comp.set_editor_open(false);
    h.advance(0);
    h.advance(0);
    assert_eq!(
        h.comp.get_restores(),
        1,
        "the host is told to restore the focus"
    );
    assert!(h.comp.get_page_has_focus(), "the focus went back");
}

#[test]
fn escape_cancels_the_editor_unless_a_picker_is_open_inside_it() {
    let h = harness(1.0);
    h.comp.set_wells(wells(false, Some(3)));
    open_editor(&h);
    h.key_text(&key(Key::Escape));
    assert_eq!(h.comp.get_cancels(), 0, "a picker is open: Escape is its");
    h.comp.set_wells(wells(false, None));
    h.advance(0);
    h.key_text(&key(Key::Escape));
    assert_eq!(h.comp.get_cancels(), 1);
}

#[test]
fn a_press_on_the_scrim_cancels_and_never_reaches_the_page() {
    let h = harness(1.0);
    open_editor(&h);
    h.click(20.0, 600.0);
    assert_eq!(h.comp.get_cancels(), 1);
    assert_eq!(h.comp.get_behind_clicks(), 0);
    // a press inside the box does not cancel
    let (bx, by) = (h.comp.get_ed_box_x(), h.comp.get_ed_box_y());
    h.click(bx + 8.0, by + 8.0);
    assert_eq!(h.comp.get_cancels(), 1);
}

#[test]
fn the_buttons_save_and_cancel() {
    let h = harness(1.0);
    open_editor(&h);
    let (sx, sy, sw, sh) = (
        h.comp.get_ed_save_x(),
        h.comp.get_ed_save_y(),
        h.comp.get_ed_save_w(),
        h.comp.get_ed_save_h(),
    );
    assert!(close(sh, 32.0, 0.01));
    let c = center(sx, sy, sw, sh);
    h.click(c.0, c.1);
    assert_eq!(h.comp.get_saves(), 1);
    let cx = h.comp.get_ed_cancel_x() + h.comp.get_ed_cancel_w() / 2.0;
    h.click(cx, c.1);
    assert_eq!(h.comp.get_cancels(), 1);
    // Cancel sits 8 px after Save
    assert!(close(h.comp.get_ed_cancel_x(), sx + sw + 8.0, 0.5));
}

#[test]
fn the_editor_traps_tab() {
    let h = harness(1.0);
    open_editor(&h);
    assert!(h.comp.get_ed_first_focused());
    let mut reached_cancel = false;
    let mut steps = 0;
    for _ in 0..80 {
        h.key_text(&key(Key::Tab));
        h.advance(0);
        steps += 1;
        assert!(
            !h.comp.get_page_has_focus(),
            "Tab left the editor after {steps} presses"
        );
        if h.comp.get_ed_cancel_focused() {
            reached_cancel = true;
            break;
        }
    }
    assert!(reached_cancel, "Tab reaches Cancel in {steps} presses");
    // one more wraps to the first well
    h.key_text(&key(Key::Tab));
    h.advance(0);
    assert!(h.comp.get_ed_first_focused(), "Tab wraps to the first well");
    assert!(!h.comp.get_page_has_focus());
    // and Shift+Tab from the first well wraps to Cancel
    h.key_with(true, false, &key(Key::Tab));
    h.advance(0);
    assert!(h.comp.get_ed_cancel_focused(), "Shift+Tab wraps to Cancel");
    assert!(!h.comp.get_page_has_focus());
    // Backtab as a key of its own does the same from the first well
    h.key_text(&key(Key::Tab));
    h.advance(0);
    assert!(h.comp.get_ed_first_focused());
    h.key_text(&key(Key::Backtab));
    h.advance(0);
    assert!(h.comp.get_ed_cancel_focused());
}

fn open_ask(h: &Harness<WallPreview>) {
    h.comp.set_ask_open(true);
    h.advance(0);
    h.advance(0);
}

#[test]
fn ask_three_answers_cancel_discard_save_and_escape_is_cancel() {
    let click = |which: usize| -> i32 {
        let h = harness(1.0);
        open_ask(&h);
        let (x, y, w, hh) = match which {
            0 => (
                h.comp.get_ask_cancel_x(),
                h.comp.get_ask_cancel_y(),
                h.comp.get_ask_cancel_w(),
                h.comp.get_ask_cancel_h(),
            ),
            1 => (
                h.comp.get_ask_discard_x(),
                h.comp.get_ask_discard_y(),
                h.comp.get_ask_discard_w(),
                h.comp.get_ask_discard_h(),
            ),
            _ => (
                h.comp.get_ask_save_x(),
                h.comp.get_ask_save_y(),
                h.comp.get_ask_save_w(),
                h.comp.get_ask_save_h(),
            ),
        };
        let c = center(x, y, w, hh);
        h.click(c.0, c.1);
        assert_eq!(h.comp.get_answers(), 1, "exactly one answer");
        assert_eq!(h.comp.get_behind_clicks(), 0);
        h.comp.get_answer()
    };
    assert_eq!(click(0), 0, "Cancel");
    assert_eq!(click(1), 1, "Discard");
    assert_eq!(click(2), 2, "Save as Custom");

    // Escape
    let h = harness(1.0);
    open_ask(&h);
    h.key_text(&key(Key::Escape));
    assert_eq!((h.comp.get_answers(), h.comp.get_answer()), (1, 0));
    // a press outside the box
    let h = harness(1.0);
    open_ask(&h);
    h.click(20.0, 600.0);
    assert_eq!((h.comp.get_answers(), h.comp.get_answer()), (1, 0));
    assert_eq!(h.comp.get_behind_clicks(), 0);
    // a press inside the box that misses every button answers nothing
    let h = harness(1.0);
    open_ask(&h);
    h.click(h.comp.get_ask_box_x() + 6.0, h.comp.get_ask_box_y() + 6.0);
    assert_eq!(h.comp.get_answers(), 0);
}

#[test]
fn ask_three_starts_on_save_as_custom_and_tab_cycles_the_three() {
    let h = harness(1.0);
    open_ask(&h);
    assert_eq!(h.comp.get_ask_idx(), 2);
    h.key_text(&key(Key::Tab));
    assert_eq!(h.comp.get_ask_idx(), 0);
    h.key_text(&key(Key::Tab));
    assert_eq!(h.comp.get_ask_idx(), 1);
    h.key_text(&key(Key::Tab));
    assert_eq!(h.comp.get_ask_idx(), 2);
    h.key_with(true, false, &key(Key::Tab));
    assert_eq!(h.comp.get_ask_idx(), 1, "Shift+Tab goes back");
    h.key_text(&key(Key::Return));
    assert_eq!(h.comp.get_answer(), 1, "Enter answers the focused button");
    // closing and opening again starts on Save as Custom
    h.comp.set_ask_open(false);
    h.advance(0);
    open_ask(&h);
    assert_eq!(h.comp.get_ask_idx(), 2);
    h.key_text(&key(Key::Return));
    assert_eq!(h.comp.get_answer(), 2);
}

#[test]
fn ask_three_draws_the_focus_ring_on_save_as_custom() {
    let scale = 3.0;
    let h = harness(scale);
    open_ask(&h);
    h.move_to(990.0, 630.0);
    let sx = (h.comp.get_ask_save_x() * scale) as u32;
    let sy = (h.comp.get_ask_save_y() * scale) as u32;
    let sh = (h.comp.get_ask_save_h() * scale) as u32;
    // focus-visible: opened by a click, the question rests with no ring at all
    let f = h.render();
    let rest = f.px(sx - 3, sy + sh / 2);
    assert!(!near(rest, ACCENT_HI, 8), "no ring at rest, got {rest:?}");
    // Tab round the three buttons: the keyboard brings the ring, and it lands on Save as Custom again
    for _ in 0..3 {
        h.key_text(&key(Key::Tab));
    }
    let f = h.render();
    // the 2 px ring sits just outside the button's left edge
    let left = f.px(sx - 3, sy + sh / 2);
    assert!(
        near(left, ACCENT_HI, 8),
        "ring pixel is accent-hi, got {left:?}"
    );
    // none beside Cancel, whose focus would be a lighter edge
    let cx = (h.comp.get_ask_cancel_x() * scale) as u32;
    let cy = (h.comp.get_ask_cancel_y() * scale) as u32;
    let none = f.px(cx - 3, cy + sh / 2);
    assert!(!is_accent(none), "no ring beside Cancel, got {none:?}");
    // after one more Tab the ring is gone from Save as Custom
    h.key_text(&key(Key::Tab));
    let f = h.render();
    let left = f.px(sx - 3, sy + sh / 2);
    assert!(!is_accent(left), "the ring moved away, got {left:?}");
}

#[test]
fn ask_three_casts_no_shadow() {
    let scale = 3.0;
    let h = harness(scale);
    open_ask(&h);
    h.move_to(990.0, 630.0);
    let f = h.render();
    // 12 px under the box the scrim is exactly the scrim over the ground
    let bx = (h.comp.get_ask_box_x() * scale) as u32;
    let by = ((h.comp.get_ask_box_y() + h.comp.get_ask_box_h() + 12.0) * scale) as u32;
    let below = f.px(bx + 60, by);
    let far = f.px(20, 600 * 3);
    assert!(
        near(below, far, 1),
        "no shadow under the question: {below:?} vs {far:?}"
    );
}

#[test]
fn the_modals_sit_above_the_page_and_below_a_colour_popover() {
    let scale = 1.0;
    let h = harness(scale);
    h.comp.set_solo(card("s", "Solo", false, false, 0.0, 0.0));
    h.comp.set_popover_shown(true);
    open_editor(&h);
    h.move_to(990.0, 630.0);
    let f = h.render();
    // the scrim dims the page under it
    let dim = f.px(20, 600);
    assert!(
        dim[0] < GROUND[0] - 6 && dim[0] > 2,
        "the page is under the scrim: {dim:?}"
    );
    // the popover stand-in is above the editor box
    let p = f.px(360, 240);
    assert!(near(p, MAGENTA, 1), "the popover is on top: {p:?}");
    // a click on the popover reaches only the popover
    h.click(360.0, 240.0);
    assert_eq!(h.comp.get_popover_clicks(), 1);
    assert_eq!(h.comp.get_behind_clicks(), 0);
    assert_eq!(h.comp.get_cancels(), 0, "the scrim did not see it");
    assert_eq!(h.comp.get_swatch_key().as_str(), "");
    // a click on the page through the scrim cancels and is not the page's
    h.click(20.0, 600.0);
    assert_eq!(h.comp.get_cancels(), 1);
    assert_eq!(h.comp.get_behind_clicks(), 0);
    // a card is under the scrim too
    h.click(h.comp.get_solo_x() + 30.0, h.comp.get_solo_y() + 40.0);
    assert_eq!(h.comp.get_picked_id().as_str(), "");

    // the question sits above the editor: a press on the editor's Save reaches the question's scrim
    h.comp.set_popover_shown(false);
    open_ask(&h);
    let c = center(
        h.comp.get_ed_save_x(),
        h.comp.get_ed_save_y(),
        h.comp.get_ed_save_w(),
        h.comp.get_ed_save_h(),
    );
    h.click(c.0, c.1);
    assert_eq!(
        h.comp.get_saves(),
        0,
        "the editor's Save is under the question"
    );
    assert_eq!(h.comp.get_answers(), 1);
    assert_eq!(h.comp.get_answer(), 0);
}

#[test]
fn a_well_reports_its_typing_and_its_commit() {
    let h = harness(1.0);
    open_editor(&h);
    // the first well has the focus: type into it
    h.key_text("a");
    assert_eq!(h.comp.get_edit_key().as_str(), "bg");
    assert!(h.comp.get_edit_text().as_str().contains('a'));
    h.key_text(&key(Key::Return));
    assert_eq!(h.comp.get_committed_key().as_str(), "bg");
}
