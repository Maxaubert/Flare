//! component and flow tests for the start screen (Tasks 22 and 31).
//!
//! The screen is measured through the headless harness: rows are found by their rendered
//! colour, text runs by the pixels that change when a label is drawn, and the entrance by the
//! list's y and the word's steps over the clock. Every geometry test runs at 1.0 and 2.25.

use std::cell::RefCell;
use std::rc::Rc;

use flare_tabs::keymap::{ChordId, key_label};
use slint::{Color, ComponentHandle, ModelRc, VecModel};

use crate::start_word::LAST_STEP;
use crate::ui_harness::{Frame, Harness};
use crate::{Motion, Place, Px, StartScreenPreview, StartWord, Theme};

/// The window's size in CSS pixels for these tests.
const W: u32 = 600;
const H: u32 = 400;
/// The footer's GitHub button sits at the bottom left (see start.slint).
const GITHUB_AT: (f32, f32) = (40.0, H as f32 - 18.0);

/// `Theme.ground` and `Theme.divider` over the ground, as rendered.
const GROUND: [u8; 4] = [0x17, 0x17, 0x17, 255];
/// The word on Flare's own look with the shipped icon: the text colour, and the icon's orange and gold.
const LETTERS: [u8; 4] = [0xde, 0xda, 0xcf, 255];
const ORANGE: [u8; 4] = [0xff, 0x48, 0x00, 255];
const GOLD: [u8; 4] = [0xff, 0xc5, 0x00, 255];
/// The word's place over the New row: 40 px of air under its 83.
const WORD_H: f32 = 83.0;
const WORD_GAP: f32 = 40.0;
const DIVIDER: [u8; 4] = [39, 39, 39, 255];

/// The start screen's nav geometry in CSS pixels, relative to the New row's top: a row is
/// 36 tall, the rows are 2 apart, a divider block is 17 tall, the first place is 57 down and
/// each place 38 further on (start.slint lays the nav out this way).
const ROW_H: f32 = 36.0;
const PLACE_0: f32 = 57.0;
const PLACE_STEP: f32 = 38.0;
const NAV_W: f32 = 340.0;

fn place(path: &str, pinned: bool) -> Place {
    Place {
        path: path.into(),
        name: path.rsplit('\\').next().unwrap_or(path).into(),
        near: "C:\\work".into(),
        label: "".into(),
        pinned,
    }
}

/// The preview with its key labels from the chord table, as AppCtl sets them.
fn preview() -> StartScreenPreview {
    let c = StartScreenPreview::new().unwrap();
    crate::start_word::wire(&c.global::<StartWord>());
    c.set_new_key(key_label(ChordId::NewTab, true).into());
    c.set_settings_key(key_label(ChordId::Settings, true).into());
    c
}

fn screen(scale: f32, places: Vec<Place>) -> Harness<StartScreenPreview> {
    let h = Harness::new(scale, W, H, preview);
    h.comp.set_places(ModelRc::new(VecModel::from(places)));
    h.comp.set_shown(true);
    h.advance(500);
    h
}

/// Top of the place row `i` in CSS pixels, from the New row's top.
fn place_top(new_y: f32, i: usize) -> f32 {
    new_y + PLACE_0 + i as f32 * PLACE_STEP
}

/// Top of the Settings row for `n` places (no places: one divider only).
fn settings_top(new_y: f32, n: usize) -> f32 {
    if n == 0 {
        new_y + 57.0
    } else {
        new_y + 76.0 + n as f32 * PLACE_STEP
    }
}

/// Every device pixel that differs between two frames of the same size, as (x, y).
fn differing(a: &Frame, b: &Frame) -> Vec<(u32, u32)> {
    assert_eq!((a.w, a.h), (b.w, b.h));
    let mut out = Vec::new();
    for y in 0..a.h {
        for x in 0..a.w {
            if a.px(x, y) != b.px(x, y) {
                out.push((x, y));
            }
        }
    }
    out
}

/// Asserts every difference lies in the device-pixel band [y0, y1) (one pixel of slack).
fn assert_only_in_band(diff: &[(u32, u32)], y0: u32, y1: u32, what: &str) {
    assert!(!diff.is_empty(), "{what}: nothing was drawn");
    for &(_, y) in diff {
        assert!(
            y + 1 >= y0 && y < y1 + 1,
            "{what}: a difference at y {y} lies outside the band {y0}..{y1}"
        );
    }
}

#[test]
fn the_rows_are_36_tall_and_340_wide_and_centred() {
    for s in [1.0_f32, 2.25] {
        let h = screen(s, vec![]);
        let new_y = h.comp.get_new_y();
        h.move_to(300.0, new_y + 18.0);
        h.advance(0);
        let f = h.render();
        // The hovered row's own fill, sampled in its left padding (no glyph or text there).
        let fill = f.px(h.phys(134.0), h.phys(new_y + 18.0));
        assert_ne!(fill, GROUND, "scale {s}: the hovered row has no fill");
        // Searched in the nav's band only.
        let (x0, y0, x1, y1) = f
            .bbox_where(
                h.phys(128.0),
                h.phys(new_y) - 2,
                h.phys(472.0),
                h.phys(new_y + ROW_H) + 2,
                |p| Frame::near(p, fill, 1),
            )
            .expect("the hover fill is drawn");
        let tall = (y1 - y0 + 1) as i64;
        let wide = (x1 - x0 + 1) as i64;
        assert!(
            (tall - h.phys(ROW_H) as i64).abs() <= 1,
            "scale {s}: {tall} device px tall"
        );
        assert!(
            (wide - h.phys(NAV_W) as i64).abs() <= 1,
            "scale {s}: {wide} device px wide"
        );
        let centre2 = (x0 + x1 + 1) as i64; // twice the centre
        assert!(
            (centre2 - f.w as i64).abs() <= 2,
            "scale {s}: the row is off centre by more than 1 px"
        );
    }
}

#[test]
fn new_terminal_places_and_settings_report() {
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    for s in [1.0_f32, 2.25] {
        log.borrow_mut().clear();
        let h = screen(s, vec![place("C:\\a\\dir", false)]);
        let l = log.clone();
        h.comp
            .on_new_terminal(move || l.borrow_mut().push("new".into()));
        let l = log.clone();
        h.comp
            .on_place_picked(move |p| l.borrow_mut().push(format!("place:{p}")));
        let l = log.clone();
        h.comp
            .on_settings(move || l.borrow_mut().push("settings".into()));
        let l = log.clone();
        h.comp
            .on_github(move || l.borrow_mut().push("github".into()));

        let new_y = h.comp.get_new_y();
        h.click(300.0, new_y + 18.0);
        h.click(300.0, place_top(new_y, 0) + 18.0);
        h.click(300.0, settings_top(new_y, 1) + 18.0);
        h.click(GITHUB_AT.0, GITHUB_AT.1);
        assert_eq!(
            log.borrow().as_slice(),
            ["new", "place:C:\\a\\dir", "settings", "github"],
            "scale {s}"
        );
    }
}

/// Rule 1346: a window too short for the block keeps the word at the top (never above it) and the nav scrolls, so
/// the Settings row can still be reached. A window that fits does not scroll.
#[test]
fn a_short_window_keeps_the_mark_and_scrolls_the_nav() {
    let five: Vec<Place> = (0..5)
        .map(|i| place(&format!("C:\\a\\dir{i}"), false))
        .collect();
    for s in [1.0_f32, 2.25] {
        let picked = Rc::new(RefCell::new(0));
        let h = Harness::new(s, W, H, preview);
        h.comp
            .set_places(ModelRc::new(VecModel::from(five.clone())));
        h.comp.set_shown(true);
        h.advance(500);
        let p = picked.clone();
        h.comp.on_settings(move || *p.borrow_mut() += 1);
        let new_y = h.comp.get_new_y();
        // The room for the fall (45), the word (83) and its air (40) sit above the nav: the block starts at or under the top.
        assert!(
            new_y >= 168.0 - 0.5,
            "scale {s}: the block starts above the window, new row at {new_y}"
        );
        // The nav stops at the footer.
        assert!(
            new_y + h.comp.get_nav_view_h() <= H as f32 - 36.0 + 0.5,
            "scale {s}: the nav runs into the footer"
        );
        // The wheel brings the Settings row into view, and it takes a click.
        for _ in 0..4 {
            h.wheel(300.0, new_y + 40.0, 0.0, -120.0);
            h.advance(0);
        }
        let scroll = h.comp.get_nav_scroll();
        assert!(scroll > 0.0, "scale {s}: the nav did not scroll");
        h.click(300.0, settings_top(new_y, 5) - scroll + 18.0);
        assert_eq!(*picked.borrow(), 1, "scale {s}: Settings was not reached");
    }
    // A window that fits the block keeps the nav whole and still.
    let h = screen(1.0, vec![place("C:\\a\\dir", false)]);
    h.wheel(300.0, h.comp.get_new_y() + 20.0, 0.0, -120.0);
    h.advance(0);
    assert_eq!(h.comp.get_nav_scroll(), 0.0);
}

/// Rule 1470: "Recent folders shown" at 30 gives the start screen 30 places. In the 600 by 400 preview at 100% and 150%
/// the word stays, the nav ends at the footer, and the wheel reaches the last place and Settings.
/// `FLARE_SAVE_RECENT_PNG=<dir>` saves the screen before and after the scroll.
#[test]
fn thirty_places_scroll_under_the_mark_to_the_last_one() {
    let thirty: Vec<Place> = (0..30)
        .map(|i| place(&format!("C:\\work\\project{i:02}"), i < 2))
        .collect();
    let (w, ht) = (W, H);
    for s in [1.0_f32, 1.5] {
        let picked: Rc<RefCell<Vec<String>>> = Rc::default();
        let settings = Rc::new(RefCell::new(0));
        let h = Harness::new(s, w, ht, preview);
        h.comp
            .set_places(ModelRc::new(VecModel::from(thirty.clone())));
        h.comp.set_shown(true);
        h.advance(500);
        let p = picked.clone();
        h.comp
            .on_place_picked(move |path| p.borrow_mut().push(path.to_string()));
        let c = settings.clone();
        h.comp.on_settings(move || *c.borrow_mut() += 1);
        let new_y = h.comp.get_new_y();
        assert!(
            new_y >= 168.0 - 0.5,
            "scale {s}: the word stays above the nav"
        );
        assert!(
            new_y + h.comp.get_nav_view_h() <= ht as f32 - 36.0 + 0.5,
            "scale {s}: the nav runs into the footer"
        );
        let save = |tag: &str| {
            if let Ok(dir) = std::env::var("FLARE_SAVE_RECENT_PNG") {
                let name = format!("start-30-{tag}-{}.png", (s * 100.0) as u32);
                h.render()
                    .save_png(&std::path::Path::new(&dir).join(name))
                    .unwrap();
            }
        };
        save("top");
        for _ in 0..40 {
            h.wheel(300.0, new_y + 40.0, 0.0, -120.0);
            h.advance(0);
        }
        let scroll = h.comp.get_nav_scroll();
        assert!(scroll > 0.0, "scale {s}: the nav did not scroll");
        save("end");
        h.click(300.0, place_top(new_y, 29) - scroll + 18.0);
        assert_eq!(
            picked.borrow().as_slice(),
            ["C:\\work\\project29"],
            "scale {s}: the last place was not reached"
        );
        h.click(300.0, settings_top(new_y, 30) - scroll + 18.0);
        assert_eq!(*settings.borrow(), 1, "scale {s}: Settings was not reached");
    }
}

#[test]
fn only_pinned_places_say_pinned() {
    // A pinned tag is drawn only in the row that is pinned: compare the frame with the tag
    // on against the frame with no tag at all, and the differences must sit in that row's band.
    let h = screen(
        1.0,
        vec![place("C:\\a\\one", false), place("C:\\a\\two", false)],
    );
    let new_y = h.comp.get_new_y();
    let none = h.render();

    h.comp.set_places(ModelRc::new(VecModel::from(vec![
        place("C:\\a\\one", true),
        place("C:\\a\\two", false),
    ])));
    h.advance(0);
    let first = h.render();
    let band = |i: usize| {
        (
            h.phys(place_top(new_y, i)),
            h.phys(place_top(new_y, i) + ROW_H),
        )
    };
    let (y0, y1) = band(0);
    assert_only_in_band(&differing(&none, &first), y0, y1, "the first place pinned");

    h.comp.set_places(ModelRc::new(VecModel::from(vec![
        place("C:\\a\\one", false),
        place("C:\\a\\two", true),
    ])));
    h.advance(0);
    let second = h.render();
    let (y0, y1) = band(1);
    assert_only_in_band(
        &differing(&none, &second),
        y0,
        y1,
        "the second place pinned",
    );
}

#[test]
fn no_places_means_one_divider_before_settings() {
    let h = screen(1.0, vec![]);
    let new_y = h.comp.get_new_y();
    let f = h.render();
    let x = h.phys(134.0);
    let from = h.phys(new_y + ROW_H);
    let to = h.phys(settings_top(new_y, 0));
    let mut runs = 0;
    let mut inside = false;
    for y in from..to {
        let on = Frame::near(f.px(x, y), DIVIDER, 2);
        if on && !inside {
            runs += 1;
        }
        inside = on;
    }
    assert_eq!(runs, 1, "dividers between the New row and Settings");
}

#[test]
fn the_list_rises_once_when_the_screen_opens() {
    let h = Harness::new(1.0, W, H, preview);
    h.comp.set_places(ModelRc::new(VecModel::from(vec![])));
    // The first rest is the fade-out from the default `shown: true`: let it finish (each step
    // is drawn, so the animation is evaluated where the test expects it).
    h.comp.set_shown(false);
    h.advance(0);
    let _ = h.render();
    h.advance(500);
    let _ = h.render();
    h.comp.set_shown(true);
    h.advance(0);
    let _ = h.render();
    let y_start = h.comp.get_new_y();
    h.advance(420);
    let _ = h.render();
    let y_rest = h.comp.get_new_y();
    // The list rises 6 px into its place.
    assert!(
        ((y_start - y_rest) - 6.0).abs() < 0.5,
        "start {y_start} rest {y_rest}"
    );
}

/// Lets the word's timer run `n` steps (33 ms each).
fn steps(h: &Harness<StartScreenPreview>, n: i32) {
    for _ in 0..n {
        h.advance(33);
    }
}

/// The word's pixels: the box from its three rows of room down to its foot.
fn word_of(h: &Harness<StartScreenPreview>) -> Vec<[u8; 4]> {
    let f = h.render();
    let foot = h.comp.get_new_y() - WORD_GAP;
    let (y0, y1) = (h.phys(foot - WORD_H - 36.0), h.phys(foot));
    (y0..y1)
        .flat_map(|y| (0..f.w).map(move |x| (x, y)))
        .map(|(x, y)| f.px(x, y))
        .collect()
}

fn count(px: &[[u8; 4]], c: [u8; 4]) -> usize {
    px.iter().filter(|p| **p == c).count()
}

/// The screen with the word at rest.
fn at_rest(scale: f32) -> Harness<StartScreenPreview> {
    let h = screen(scale, vec![]);
    // The app's window tells the UI its scale; the preview leaves it at 1.
    h.comp.global::<Px>().set_scale(scale);
    steps(&h, LAST_STEP);
    h
}

/// Issue #59: the blocks fall in and pile up once, from the foot, and end in the word. Then no frame is asked for.
/// `FLARE_SAVE_START_PNG=<dir>` saves some of its steps as `fall-<step>.png`.
#[test]
fn the_blocks_fall_in_once_and_then_nothing_is_drawn() {
    let h = Harness::new(1.0, W, H, preview);
    h.advance(0);
    assert_eq!(h.comp.get_word_step(), 0);
    assert!(
        word_of(&h).iter().all(|p| *p == GROUND),
        "nothing has fallen yet"
    );
    // The list's own rise runs on the clock beside it.
    let save = std::env::var("FLARE_SAVE_START_PNG").ok();
    for step in 1..=30 {
        steps(&h, 1);
        if let Some(dir) = save.as_ref().filter(|_| step % 6 == 0) {
            let name = format!("fall-{step:02}.png");
            h.render()
                .save_png(&std::path::Path::new(dir).join(name))
                .unwrap();
        }
    }
    let mid = word_of(&h);
    let ink = |px: &[[u8; 4]]| px.iter().filter(|p| **p != GROUND).count();
    assert_eq!(h.comp.get_word_step(), 30);
    steps(&h, 12);
    if let Some(dir) = &save {
        h.render()
            .save_png(&std::path::Path::new(dir).join("fall-42.png"))
            .unwrap();
    }
    steps(&h, LAST_STEP - 42);
    let done = word_of(&h);
    assert_eq!(ink(&done), 124 * 9 * 11, "124 whole blocks");
    assert!(
        ink(&mid) > 0 && ink(&mid) < ink(&done),
        "half of it halfway"
    );
    assert_eq!(h.comp.get_word_step(), LAST_STEP);
    // At rest: no step and no frame for two seconds.
    let _ = h.wants_frame();
    for i in 0..60 {
        h.advance(33);
        assert!(!h.wants_frame(), "a frame was asked for at rest, tick {i}");
    }
    assert_eq!(h.comp.get_word_step(), LAST_STEP);
}

/// Another size, scale, theme or icon paints the word again where it is; none of them makes it fall again.
#[test]
fn only_an_opening_of_the_screen_plays_the_fall() {
    let mut h = at_rest(1.0);
    h.set_scale(1.5);
    h.comp.global::<Px>().set_scale(1.5);
    h.advance(33);
    assert_eq!(h.comp.get_word_step(), LAST_STEP, "another scale");
    h.comp.global::<StartWord>().set_icon("jade-glass".into());
    h.advance(33);
    assert_eq!(h.comp.get_word_step(), LAST_STEP, "another icon");
    // Settings comes in front of the start screen and closes again: it is the same opening.
    h.comp.set_aside(true);
    h.comp.set_shown(false);
    h.advance(33);
    h.comp.set_shown(true);
    h.comp.set_aside(false);
    h.advance(33);
    assert_eq!(h.comp.get_word_step(), LAST_STEP, "back from Settings");
    // A tab opens and closes: the screen opens anew.
    h.comp.set_shown(false);
    h.advance(33);
    assert_eq!(h.comp.get_word_step(), 0, "ready for the next opening");
    h.comp.set_shown(true);
    h.advance(0);
    steps(&h, 5);
    assert_eq!(h.comp.get_word_step(), 5, "it falls again");
}

#[test]
fn with_reduced_motion_the_word_is_there_at_once() {
    let h = Harness::new(1.0, W, H, preview);
    h.comp.global::<Motion>().set_reduced(true);
    h.advance(0);
    let first = word_of(&h);
    assert_eq!(first.iter().filter(|p| **p != GROUND).count(), 124 * 9 * 11);
    // One step ends the fall, and it paints nothing.
    h.advance(500);
    let _ = h.render();
    let _ = h.wants_frame();
    for i in 0..30 {
        h.advance(33);
        assert!(!h.wants_frame(), "a frame was asked for, tick {i}");
    }
    assert_eq!(h.comp.get_word_step(), LAST_STEP);
    // Motion comes back while the word is there: it does not fall. The next opening does.
    h.comp.global::<Motion>().set_reduced(false);
    steps(&h, 3);
    assert_eq!(h.comp.get_word_step(), LAST_STEP, "the word stays");
    assert_eq!(word_of(&h), first);
    h.comp.set_shown(false);
    h.advance(33);
    h.comp.set_shown(true);
    h.advance(0);
    steps(&h, 3);
    assert!(h.comp.get_word_step() <= 3, "the next opening falls");
}

/// The word is 339 by 83 css px over the list's left edge, its blocks flat colours on whole device pixels: the letters
/// in the text colour, the feet in the icon's orange and gold, nothing between them.
#[test]
fn the_word_sits_over_the_list_in_whole_pixels_and_the_icons_colours() {
    for s in [1.0_f32, 1.25, 1.5, 2.0, 2.25] {
        let h = at_rest(s);
        let f = h.render();
        if let Ok(dir) = std::env::var("FLARE_SAVE_START_PNG") {
            let name = format!("word-{}.png", (s * 100.0) as u32);
            f.save_png(&std::path::Path::new(&dir).join(name)).unwrap();
        }
        let px = word_of(&h);
        let known = [GROUND, LETTERS, ORANGE, GOLD];
        let odd = px.iter().find(|p| !known.contains(p));
        assert_eq!(odd, None, "scale {s}: a blended pixel");
        for c in [LETTERS, ORANGE, GOLD] {
            assert!(count(&px, c) as f32 > 1500.0 * s * s, "scale {s}: {c:?}");
        }
        let new_y = h.comp.get_new_y();
        let (x0, y0, x1, y1) = f
            .bbox_where(0, 0, f.w, h.phys(new_y - WORD_GAP + 2.0), |p| p != GROUND)
            .expect("the word is drawn");
        assert!(x0.abs_diff(h.phys(130.0)) <= 1, "scale {s}: left at {x0}");
        let (w, ht) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
        assert!((w - 339.0 * s).abs() <= 1.5, "scale {s}: {w} wide");
        assert!((ht - 83.0 * s).abs() <= 1.5, "scale {s}: {ht} tall");
    }
}

/// A pick of another icon or theme colours the word in the next frame.
#[test]
fn another_icon_or_theme_colours_the_word_at_once() {
    let h = at_rest(1.0);
    h.comp
        .global::<StartWord>()
        .set_icon("safety-orange".into());
    let px = word_of(&h);
    assert!(count(&px, [0xff, 0x59, 0x15, 255]) > 1500, "orange letters");
    assert_eq!(count(&px, LETTERS), 0);
    // Yellow and black on paper: the feet stay yellow and wear an edge in the text colour, the letters stay black.
    let theme = h.comp.global::<Theme>();
    let (paper, ink) = ([0xf6, 0xf4, 0xee, 255], [0x11, 0x11, 0x11, 255]);
    let colour = |c: [u8; 4]| Color::from_rgb_u8(c[0], c[1], c[2]);
    theme.set_ground(colour(paper));
    theme.set_ground_solid(colour(paper));
    theme.set_text(colour(ink));
    theme.set_light(true);
    h.comp.global::<StartWord>().set_icon("high-voltage".into());
    let px = word_of(&h);
    assert!(count(&px, [0xff, 0xff, 0x00, 255]) > 500, "yellow feet");
    assert!(count(&px, [0x09, 0x09, 0x09, 255]) > 1500, "black letters");
    assert!(count(&px, ink) > 500, "the edges");
    assert_eq!(count(&px, GROUND), 0);
}

/// Every icon of the picker on a dark and a light look: the word is drawn in the colours worked out for them.
/// `FLARE_SAVE_START_PNG=<dir>` saves each as `sheet-<look>-<icon>.png`.
#[test]
fn every_icon_colours_the_word_on_a_dark_and_a_light_look() {
    for look_id in ["pt-default", "paper"] {
        let look = crate::chrome_apply::look_named(look_id);
        let h = Harness::new(1.0, W, H, preview);
        h.comp.set_places(ModelRc::new(VecModel::from(vec![place(
            "C:\\a\\api",
            true,
        )])));
        steps(&h, LAST_STEP + 1);
        let c = |k: &str| crate::chrome_apply::colour(&look.chrome.vars[k]);
        let theme = h.comp.global::<Theme>();
        theme.set_ground(c("--p-bg"));
        theme.set_ground_solid(c("--p-bg-solid"));
        theme.set_text(c("--p-text"));
        theme.set_text_soft(c("--p-text-soft"));
        theme.set_dim(c("--p-dim"));
        theme.set_icon(c("--p-icon"));
        theme.set_divider(c("--p-divider"));
        theme.set_light(look.light);
        for icon in flare_settings::app_icon::APP_ICONS {
            h.comp.global::<StartWord>().set_icon(icon.id.into());
            let ink =
                crate::start_word::ink_of(icon.id, c("--p-bg-solid"), c("--p-text"), look.light);
            let px = word_of(&h);
            for part in [&ink.body, &ink.low, &ink.high] {
                let want = crate::chrome_apply::colour(part);
                let n = count(&px, [want.red(), want.green(), want.blue(), 255]);
                assert!(n > 500, "{look_id}, {}: {n} pixels of {part}", icon.id);
            }
            if let Ok(dir) = std::env::var("FLARE_SAVE_START_PNG") {
                let name = format!("sheet-{look_id}-{}.png", icon.id);
                h.render()
                    .save_png(&std::path::Path::new(&dir).join(name))
                    .unwrap();
            }
        }
    }
}

#[test]
fn the_step_the_fall_ends_at_is_the_same_in_the_window_and_the_painter() {
    let h = Harness::new(1.0, W, H, preview);
    assert_eq!(h.comp.global::<StartWord>().get_last(), LAST_STEP);
}

/// The title bar's mark is the artwork's flame, tinted by the theme.
#[test]
fn the_title_bars_mark_is_the_artworks_flame() {
    let slint = include_str!("../../ui/mark.slint");
    let svg = include_str!("../../../../assets/icon/flare-color.svg");
    let at = svg.find("id=\"flame\"").unwrap();
    let d = svg[at..].find(" d=\"").unwrap() + at + 4;
    let end = svg[d..].find('"').unwrap() + d;
    let from = slint.find("commands: \"").unwrap() + "commands: \"".len();
    let to = slint[from..].find('"').unwrap() + from;
    assert_eq!(
        slint[from..to].replace(',', " "),
        svg[d..end].replace(',', " ")
    );
}

#[test]
fn a_long_place_name_elides_and_never_pushes_pinned_out() {
    let long = format!("C:\\{}", "n".repeat(90));
    let h = screen(1.0, vec![place(&long, false)]);
    let new_y = h.comp.get_new_y();
    let none = h.render();
    h.comp
        .set_places(ModelRc::new(VecModel::from(vec![place(&long, true)])));
    h.advance(0);
    let pinned = h.render();
    let diff = differing(&none, &pinned);
    let (y0, y1) = (
        h.phys(place_top(new_y, 0)),
        h.phys(place_top(new_y, 0) + ROW_H),
    );
    assert_only_in_band(&diff, y0, y1, "the pinned tag of a long name");
    // The tag stays inside the row's right edge.
    let right = h.phys(130.0 + NAV_W);
    assert!(
        diff.iter().all(|&(x, _)| x < right),
        "the pinned tag is pushed past the row"
    );
}

#[test]
fn the_start_screen_has_no_greeting_and_no_explanation() {
    // The words the screen draws as literals are the pinned tag and the footer link (the word FLARE is blocks).
    // Place names, key labels and the version come from the app, never from the screen's own text.
    let src = include_str!("../../ui/start.slint");
    let mut drawn: Vec<&str> = src
        .lines()
        // A property's default ("Version 0.1.0" in the preview) is the app's text, set at run time.
        .filter(|l| !l.contains("property"))
        .filter_map(|l| l.split_once("text: \"").map(|(_, rest)| rest))
        .filter_map(|rest| rest.split_once('"').map(|(words, _)| words))
        .collect();
    drawn.sort_unstable();
    assert_eq!(
        drawn,
        ["GitHub", "Pinned"],
        "the screen draws no greeting or explanation of its own"
    );
}

/// The ink in a device-pixel box, by column, grouped into runs that `gap` empty columns
/// split: each run's (x0, y0, x1, y1).
fn ink_runs(
    f: &Frame,
    (x0, y0, x1, y1): (u32, u32, u32, u32),
    gap: u32,
) -> Vec<(u32, u32, u32, u32)> {
    let ink = |p: [u8; 4]| !Frame::near(p, GROUND, 12);
    let mut runs: Vec<(u32, u32, u32, u32)> = Vec::new();
    let mut last: Option<u32> = None;
    for x in x0..x1 {
        let Some((_, b, _, d)) = f.bbox_where(x, y0, x + 1, y1, ink) else {
            continue;
        };
        match (last, runs.last_mut()) {
            (Some(l), Some(r)) if x - l <= gap => {
                r.1 = r.1.min(b);
                r.2 = x;
                r.3 = r.3.max(d);
            }
            _ => runs.push((x, b, x, d)),
        }
        last = Some(x);
    }
    runs
}

#[test]
fn every_row_starts_at_the_left_with_its_glyph_centred_on_the_row() {
    // Visual review (Task 33): each row was centred on its own and its glyph sat at the
    // row's top. PT lays every row out from the left: the glyph 10 px in, centred on the
    // row, the name 12 px after it, so the glyphs make one column.
    for s in [1.0_f32, 1.5, 2.25] {
        let h = screen(
            s,
            vec![
                place("C:\\a\\api", true),
                place("C:\\a\\a-much-longer-name", false),
            ],
        );
        let new_y = h.comp.get_new_y();
        let f = h.render();
        let left = (W as f32 - NAV_W) / 2.0;
        let tops = [
            new_y,
            place_top(new_y, 0),
            place_top(new_y, 1),
            settings_top(new_y, 2),
        ];
        for (i, top) in tops.iter().enumerate() {
            let boxed = (
                h.phys(left),
                h.phys(*top),
                h.phys(left + NAV_W),
                h.phys(top + ROW_H),
            );
            let runs = ink_runs(&f, boxed, h.phys(5.0));
            let (gx0, gy0, gx1, gy1) = *runs.first().expect("the row draws a glyph");
            assert!(
                gx0 + 1 >= h.phys(left + 10.0) && gx1 <= h.phys(left + 26.0) + 1,
                "scale {s} row {i}: the glyph spans {gx0}..{gx1}, not inside {}..{}",
                h.phys(left + 10.0),
                h.phys(left + 26.0)
            );
            let mid2 = i64::from(gy0 + gy1 + 1);
            let row2 = i64::from(h.phys(*top) + h.phys(top + ROW_H));
            assert!(
                (mid2 - row2).abs() <= 2 * i64::from(h.phys(1.5)),
                "scale {s} row {i}: the glyph's centre is off the row's by {} device px",
                (mid2 - row2) / 2
            );
            let (nx0, ..) = runs.get(1).copied().expect("the row draws a name");
            let want = i64::from(h.phys(left + 38.0));
            assert!(
                (i64::from(nx0) - want).abs() <= i64::from(h.phys(2.0)),
                "scale {s} row {i}: the name starts at {nx0}, want about {want}"
            );
            // The key (New, Settings) and the Pinned tag end at the row's right padding.
            if i != 2 {
                let (.., rx1, _) = *runs.last().expect("the row draws its end");
                let want = i64::from(h.phys(left + NAV_W - 10.0));
                assert!(
                    (i64::from(rx1) - want).abs() <= i64::from(h.phys(2.0)),
                    "scale {s} row {i}: the row's end text ends at {rx1}, want about {want}"
                );
            }
        }
    }
}
