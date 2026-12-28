//! The folder window (rule 1282, mockup W3 of 2026-12-26), headless: its three parts in a dark and a light look at every
//! scale, what the pointer and the keys report with nothing behind it reached, the states with no folder to show, and that
//! a long path, long names and long lists stay inside it.

use std::rc::Rc;

use slint::platform::Key;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{FolderWindowPreview, RemoteCrumb, SessionPart, SessionSearchRow, SidePlace};

type H = Harness<FolderWindowPreview>;

const SCALES2: [f32; 2] = [1.0, 2.25];
const ROW: f32 = 40.0;
const CARD: f32 = 68.0;

fn rgb(c: slint::Color) -> [f32; 3] {
    [c.red(), c.green(), c.blue()].map(f32::from)
}

fn near(p: [u8; 4], w: [f32; 3], tol: f32) -> bool {
    (0..3).all(|c| (f32::from(p[c]) - w[c]).abs() <= tol)
}

/// A look's chrome tokens written into the preview's Theme (the ones the window draws with).
fn paint(h: &H, id: &str) {
    use crate::chrome_apply::colour;
    let l = crate::chrome_apply::look_named(id);
    let tok = |n: &str| colour(&l.chrome.vars[n]);
    let t = h.comp.global::<crate::Theme>();
    t.set_light(l.light);
    t.set_ground(tok("--p-bg"));
    t.set_side_flat(tok("--p-side-flat"));
    t.set_text(tok("--p-text"));
    t.set_text_soft(tok("--p-text-soft"));
    t.set_dim(tok("--p-dim"));
    t.set_hover(tok("--p-hover"));
    t.set_divider(tok("--p-divider"));
    t.set_line(tok("--p-line"));
    t.set_accent(tok("--p-accent"));
    t.set_accent_hi(tok("--p-accent-hi"));
    t.set_on_accent(tok("--p-on-accent"));
    h.advance(0);
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(Rc::new(VecModel::from(v)))
}

fn names(list: &[&str]) -> ModelRc<slint::SharedString> {
    model(list.iter().map(|n| (*n).into()).collect())
}

fn crumbs(list: &[&str]) -> ModelRc<RemoteCrumb> {
    let last = list.len() - 1;
    let crumb = |(i, l): (usize, &&str)| RemoteCrumb {
        label: (*l).into(),
        live: i < last,
        last: i == last,
    };
    model(list.iter().enumerate().map(crumb).collect())
}

fn place(name: &str, kind: i32) -> SidePlace {
    SidePlace {
        name: name.into(),
        kind,
        ..SidePlace::default()
    }
}

/// Three pinned folders, the third one shown, then the computer (row 3) and its two drives.
fn places() -> ModelRc<SidePlace> {
    let pinned = |name, kind, on| SidePlace {
        pinned: true,
        on,
        ..place(name, kind)
    };
    let drive = |name| SidePlace {
        child: true,
        ..place(name, 8)
    };
    model(vec![
        pinned("Downloads", 4, false),
        pinned("Documents", 3, false),
        pinned("Projects", 0, true),
        SidePlace {
            rule: true,
            fold: 1,
            ..place("This PC", 9)
        },
        drive("Local Disk (C:)"),
        drive("USB (D:)"),
    ])
}

fn part(t: &str) -> ModelRc<SessionPart> {
    model(vec![SessionPart {
        text: t.into(),
        hit: false,
    }])
}

fn card(title: &str, line: &str, place: &str) -> SessionSearchRow {
    SessionSearchRow {
        title: part(title),
        name: title.into(),
        line: part(line),
        when: "5 h ago".into(),
        kind: 1,
        place: place.into(),
        ..SessionSearchRow::default()
    }
}

fn settle(h: &H) {
    h.advance(16);
    h.render();
    h.advance(400);
}

/// The open window of the mockup: five folders, two sessions of its own and one of a folder inside.
fn open_at(s: f32, w: u32, tall: u32) -> H {
    let h = Harness::new(s, w, tall, || FolderWindowPreview::new().unwrap());
    h.activate();
    h.comp.set_places(places());
    h.comp.set_crumbs(crumbs(&["Projects", "Flare"]));
    h.comp
        .set_folders(names(&["assets", "crates", "docs", "scripts", "tools"]));
    h.comp.set_sessions(model(vec![
        card("Make the window calmer", "It has more room now.", ""),
        card("Run the tests", "They run hidden now.", ""),
        card("Try three ways", "All three are on one page.", "docs"),
    ]));
    h.comp.set_own(2);
    h.comp.set_open(true);
    settle(&h);
    h
}

fn open(s: f32) -> H {
    open_at(s, 1280, 800)
}

fn said(h: &H) -> String {
    let s = h.comp.get_said().to_string();
    h.comp.set_said("".into());
    s
}

fn key(h: &H, k: Key) {
    h.key_text(&char::from(k).to_string());
    h.advance(16);
}

fn px(h: &H, f: &Frame, x: f32, y: f32) -> [u8; 4] {
    f.px(h.phys(x), h.phys(y))
}

#[test]
fn the_three_parts_stand_apart_at_every_scale_in_both_looks() {
    for look in ["pt-default", "paper"] {
        for s in SCALES {
            let what = format!("{look} at {s}");
            let h = open(s);
            paint(&h, look);
            let f = h.render();
            let c = &h.comp;
            let theme = c.global::<crate::Theme>();
            let (bx, by, bw, bh) = (c.get_box_x(), c.get_box_y(), c.get_box_w(), c.get_box_h());
            assert!(
                (bw - 1072.0).abs() < 1.0 && (bh - 668.0).abs() < 1.0,
                "{what}: {bw} {bh}"
            );
            assert!(
                (bx + bw / 2.0 - 640.0).abs() <= 1.0,
                "{what}: in the middle"
            );
            assert!(
                (by + bh / 2.0 - 400.0).abs() <= 1.0,
                "{what}: in the middle"
            );
            // The path and New tab here stand over the folders and the cards.
            let head = c.get_open_y() + c.get_open_h() / 2.0;
            assert!((c.get_up_y() + 14.0 - head).abs() <= 1.0, "{what}");
            assert!(c.get_open_y() > by + 10.0, "{what}");
            assert!(
                c.get_open_y() + c.get_open_h() < c.get_list_y() - 9.0,
                "{what}"
            );
            // The parts, left to right: the places, the folders, the cards.
            let (px0, lx, cx) = (c.get_places_x(), c.get_list_x(), c.get_cards_x());
            assert!(px0 > bx && lx > px0 + c.get_places_w(), "{what}");
            assert!(cx > lx + c.get_list_w(), "{what}");
            assert!(cx + c.get_cards_w() < bx + bw, "{what}");
            // The folders are on their own ground, the places on another.
            let foot = by + bh - 30.0;
            let main = px(&h, &f, lx + 40.0, foot);
            assert!(
                near(main, rgb(theme.get_side_flat()), 3.0),
                "{what}: {main:?}"
            );
            let side = px(&h, &f, px0 + 40.0, foot);
            assert_ne!(side, main, "{what}: the places are on another ground");
            // A line stands between the folders and the cards all the way down.
            let line = f.count_where(
                h.phys(lx + c.get_list_w()),
                h.phys(foot),
                h.phys(cx),
                h.phys(foot) + 1,
                |p| p != main,
            );
            assert!(line > 0, "{what}: the divider");
            // A card has its own ground, and a darker band with the agent's icon.
            let y = c.get_cards_y() + 6.0;
            let band = px(&h, &f, cx + 8.0, y);
            let ground = px(&h, &f, cx + c.get_cards_w() - 20.0, y);
            assert!(
                ground != main && band != ground,
                "{what}: {band:?} {ground:?} {main:?}"
            );
            // New tab here is the accent.
            let word = px(
                &h,
                &f,
                c.get_open_x() + 8.0,
                c.get_open_y() + c.get_open_h() / 2.0,
            );
            assert!(near(word, rgb(theme.get_accent()), 4.0), "{what}: {word:?}");
        }
    }
}

#[test]
fn the_pointer_reaches_every_part_and_never_what_is_behind() {
    for s in SCALES2 {
        let h = open(s);
        let c = &h.comp;
        let (x, y) = (c.get_places_x() + 80.0, c.get_places_y());
        h.click(x, y + 1.5 * ROW);
        assert_eq!(said(&h), "place 1,", "{s}");
        // The computer stands under a divider of 25 px; its arrow folds and the rest of its row goes there.
        h.click(x, y + 3.5 * ROW + 25.0);
        h.click(c.get_places_x() + 10.0, y + 3.5 * ROW + 25.0);
        h.click(x, y + 5.5 * ROW + 25.0);
        assert_eq!(said(&h), "place 3,fold,place 5,", "{s}");
        // One click goes into a folder.
        h.click(c.get_list_x() + 60.0, c.get_list_y() + 2.5 * ROW);
        assert_eq!(said(&h), "enter 2,", "{s}");
        // The third card stands under the heading of the folders inside.
        let x = c.get_cards_x() + 200.0;
        h.click(x, c.get_cards_y() + 30.0);
        h.click(x, c.get_cards_y() + CARD + 30.0);
        h.click(x, c.get_cards_y() + 2.0 * CARD + 10.0);
        h.click(x, c.get_cards_y() + 2.0 * CARD + 36.0 + 30.0);
        assert_eq!(said(&h), "session 0,session 1,session 2,", "{s}");
        let (x, y) = (c.get_open_x() + c.get_open_w() / 2.0, c.get_open_y() + 18.0);
        h.click(x, y);
        let (x, y) = (c.get_up_x() + 14.0, c.get_up_y() + 14.0);
        h.move_to(x, y);
        h.advance(16);
        assert_eq!(
            c.get_tip_text(),
            "Up one folder",
            "{s}: only an icon, so a tip"
        );
        h.click(x, y);
        assert_eq!(said(&h), "open-here,up,", "{s}");
        h.move_to(600.0, c.get_box_y() + 4.0);
        h.advance(16);
        assert_eq!(c.get_tip_text(), "", "{s}: the tip goes");
        h.click(600.0, c.get_box_y() + 4.0);
        assert_eq!(said(&h), "", "{s}: inside the window it stays open");
        h.click(20.0, 20.0);
        assert_eq!(said(&h), "cancel,", "{s}: outside closes it");
        assert_eq!(c.get_behind_clicks(), 0, "{s}");
        // At the top, and with no folder to open, the two buttons do nothing.
        c.set_can_up(false);
        c.set_can_open(false);
        h.advance(16);
        h.click(x, y);
        h.click(c.get_open_x() + 40.0, c.get_open_y() + 18.0);
        assert_eq!(said(&h), "", "{s}");
    }
}

#[test]
fn the_keys_are_the_windows_from_the_moment_it_opens() {
    let h = open(1.0);
    assert!(h.comp.get_keys_held());
    for k in [
        Key::UpArrow,
        Key::DownArrow,
        Key::RightArrow,
        Key::LeftArrow,
        Key::Return,
    ] {
        key(&h, k);
    }
    assert_eq!(said(&h), "key 0,key 1,key 2,key 3,key 4,");
    key(&h, Key::Backspace);
    key(&h, Key::Tab);
    key(&h, Key::Backtab);
    assert_eq!(said(&h), "key 3,key 5,key 6,");
    assert!(h.comp.get_keys_held(), "Tab stays inside");
    h.key_with(false, true, &char::from(Key::Return).to_string());
    assert_eq!(said(&h), "open-here,");
    h.key_text("do");
    assert_eq!(said(&h), "letter d,letter o,");
    key(&h, Key::Escape);
    assert_eq!(said(&h), "cancel,");
}

/// The box covers almost the whole window, so a click on a tab right after "Open here" lands on it while it fades out.
#[test]
fn a_window_that_fades_out_lets_every_press_through() {
    let h = open(1.0);
    let c = &h.comp;
    c.set_open(false);
    h.advance(16);
    let mut n = 0;
    for x in (4..160).map(|i| i as f32 * 8.0) {
        for y in (4..92).map(|i| i as f32 * 8.0) {
            h.click(x, y);
            n += 1;
            assert_eq!(c.get_behind_clicks(), n, "at {x}, {y}");
        }
    }
    assert_eq!(said(&h), "");
}

/// Closed, it takes no press and no key.
#[test]
fn a_closed_window_is_not_there() {
    let h = open(1.0);
    h.comp.set_open(false);
    h.advance(500);
    h.click(640.0, 400.0);
    assert_eq!(said(&h), "");
    assert_eq!(h.comp.get_behind_clicks(), 1);
}

#[test]
fn a_folder_that_does_not_open_shows_why_and_try_again() {
    for s in SCALES2 {
        let h = open(s);
        let c = &h.comp;
        let middle = |c: &FolderWindowPreview| {
            (
                c.get_retry_x() + c.get_retry_w() / 2.0,
                c.get_retry_y() + c.get_retry_h() / 2.0,
            )
        };
        let (x, y) = middle(c);
        h.click(x, y);
        assert!(!said(&h).contains("retry"), "{s}: nothing failed");
        c.set_folders(names(&[]));
        c.set_sessions(model(Vec::new()));
        c.set_can_open(false);
        c.set_fail_title("A computer with a very long name of its own does not answer".into());
        c.set_fail_line("Check that it is on and connected to your network.".into());
        settle(&h);
        let (x, y) = middle(c);
        assert!(
            x > c.get_list_x() && x < c.get_box_x() + c.get_box_w(),
            "{s}"
        );
        assert!(
            y > c.get_box_y() && y < c.get_box_y() + c.get_box_h(),
            "{s}"
        );
        h.click(x, y);
        assert_eq!(said(&h), "retry,", "{s}");
        // The places stay, so the person can go elsewhere.
        h.click(c.get_places_x() + 80.0, c.get_places_y() + 20.0);
        assert_eq!(said(&h), "place 0,", "{s}");
    }
}

/// The crumbs: a click on a live one goes there; the last (the folder shown) goes nowhere.
#[test]
fn a_crumb_goes_to_its_folder_and_the_last_goes_nowhere() {
    let h = open(1.0);
    h.comp
        .set_crumbs(crumbs(&["This PC", "Local Disk (C:)", "work", "Atlas"]));
    settle(&h);
    let y = h.comp.get_up_y() + 14.0;
    let end = h.comp.get_crumbs_x() + h.comp.get_crumbs_w();
    let mut seen = String::new();
    let mut x = h.comp.get_crumbs_x() + 1.0;
    while x < end {
        h.click(x, y);
        let now = said(&h);
        if !seen.ends_with(&now) {
            seen.push_str(&now);
        }
        x += 3.0;
    }
    assert_eq!(seen, "crumb 0,crumb 1,crumb 2,");
}

/// Rule 1348: crumbs that fit start at the left; a path too long for the row keeps its end (the current folder) in view
/// and cuts the start instead, at every scale.
#[test]
fn a_long_path_keeps_the_current_folder_in_view() {
    for s in SCALES {
        let h = open(s);
        let (bx, bw) = (h.comp.get_crumbs_x(), h.comp.get_crumbs_w());
        assert!(
            (h.comp.get_crumb_row_x() - bx).abs() < 0.5,
            "scale {s}: short crumbs moved"
        );
        assert!(h.comp.get_crumb_row_w() < bw, "scale {s}");
        h.comp.set_crumbs(crumbs(&[
            "Office PC",
            "\u{2026}",
            "a-rather-long-project-folder-that-has-many-words",
            "another-long-folder-name-that-has-many-words-too",
            "the-current-folder-with-a-long-name",
        ]));
        settle(&h);
        let (x, w) = (h.comp.get_crumb_row_x(), h.comp.get_crumb_row_w());
        assert!(
            w > bw,
            "scale {s}: the path should be too long ({w} in {bw})"
        );
        assert!(
            (x + w - (bx + bw)).abs() < 0.5,
            "scale {s}: the row ends at {} but the box at {}",
            x + w,
            bx + bw
        );
        assert!(
            bx + bw <= h.comp.get_open_x(),
            "scale {s}: New tab here is free"
        );
    }
}

#[test]
fn the_marked_row_is_kept_in_sight_and_a_new_folder_starts_at_its_top() {
    for s in SCALES2 {
        let h = open(s);
        let c = &h.comp;
        let many: Vec<String> = (0..300).map(|i| format!("folder {i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        c.set_folders(names(&many));
        c.set_sessions(model(
            (0..40).map(|_| card("A title", "A line", "")).collect(),
        ));
        c.set_own(30);
        settle(&h);
        let seen = |i: f32| {
            let top = i * ROW + c.get_scrolled();
            top >= -0.5 && top + ROW <= c.get_list_h() + 0.5
        };
        assert!(!seen(200.0), "{s}");
        c.set_at(200);
        settle(&h);
        assert!(seen(200.0), "{s}: down to it");
        c.set_at(3);
        settle(&h);
        assert!(seen(3.0), "{s}: up to it");
        c.set_part(2);
        c.set_at(35);
        settle(&h);
        assert!(
            c.get_cards_scrolled() < -20.0 * CARD,
            "{s}: the cards have their own"
        );
        // A click on a row that was scrolled there is that row.
        c.set_part(1);
        c.set_at(200);
        settle(&h);
        h.click(
            c.get_list_x() + 60.0,
            c.get_list_y() + c.get_scrolled() + 199.5 * ROW,
        );
        assert_eq!(said(&h), "enter 199,", "{s}");
        c.set_at(-1);
        c.set_folders(names(&["one", "two"]));
        settle(&h);
        assert_eq!(
            (c.get_scrolled(), c.get_cards_scrolled()),
            (0.0, 0.0),
            "{s}"
        );
    }
}

/// The places have their own scroll, which starts at the top each time the window opens.
#[test]
fn many_places_scroll_and_a_new_window_starts_at_the_first() {
    for s in SCALES2 {
        let h = open(s);
        let c = &h.comp;
        c.set_places(model((0..60).map(|_| place("A place", 0)).collect()));
        settle(&h);
        c.set_part(0);
        c.set_at(50);
        settle(&h);
        assert!(c.get_places_scrolled() < -20.0 * ROW, "{s}: down to it");
        c.set_open(false);
        c.set_at(-1);
        h.advance(500);
        c.set_open(true);
        settle(&h);
        assert_eq!(c.get_places_scrolled(), 0.0, "{s}");
    }
}

/// Mockup W3: the first place is level with New tab here.
#[test]
fn the_first_place_is_level_with_the_path() {
    for s in SCALES {
        let h = open(s);
        let c = &h.comp;
        let place = c.get_places_y() + ROW / 2.0;
        let head = c.get_open_y() + c.get_open_h() / 2.0;
        assert!((place - head).abs() <= 1.0, "{s}: {place} and {head}");
    }
}

#[test]
fn long_names_stay_in_their_part() {
    let long = "a very long name that goes on and on ".repeat(6);
    for s in SCALES2 {
        let h = open(s);
        let c = &h.comp;
        c.set_at(-1);
        // The first card and the first folder, and the same places empty: nothing is drawn in the gaps beside them.
        let gaps = |f: &Frame| {
            let (l, cx) = (c.get_list_x(), c.get_cards_x());
            let end = cx + c.get_cards_w();
            let box_of = |x0: f32, x1: f32, y0: f32, y1: f32| {
                let g = f.px(h.phys(x0), h.phys(y0));
                f.count_where(h.phys(x0), h.phys(y0), h.phys(x1), h.phys(y1), |p| {
                    !Frame::near(p, g, 6)
                })
            };
            box_of(
                l + c.get_list_w() - 9.0,
                l + c.get_list_w(),
                c.get_list_y() + 2.0,
                c.get_list_y() + 36.0,
            ) + box_of(
                end - 14.0,
                end - 2.0,
                c.get_cards_y() + 12.0,
                c.get_cards_y() + 48.0,
            )
        };
        assert_eq!(gaps(&h.render()), 0, "{s}: short names");
        c.set_folders(names(&[&long, "b"]));
        c.set_sessions(model(vec![
            card(&long, &long, &long),
            card(&long, &long, ""),
        ]));
        c.set_own(1);
        settle(&h);
        assert_eq!(gaps(&h.render()), 0, "{s}: long names");
    }
}

#[test]
fn the_window_fits_a_small_one() {
    for s in SCALES2 {
        for (w, tall) in [(700, 420), (480, 320)] {
            let h = open_at(s, w, tall);
            let c = &h.comp;
            let what = format!("{w} by {tall} at {s}");
            assert!(c.get_box_x() >= 15.0, "{what}");
            assert!(c.get_box_x() + c.get_box_w() <= w as f32 - 15.0, "{what}");
            assert!(c.get_box_y() >= 23.0, "{what}");
            assert!(
                c.get_box_y() + c.get_box_h() <= tall as f32 - 23.0,
                "{what}"
            );
            assert!(c.get_list_h() >= 100.0, "{what}: some folders show");
            assert!(
                c.get_open_x() + c.get_open_w() <= c.get_box_x() + c.get_box_w(),
                "{what}"
            );
        }
    }
}

/// The lines that stand for an answer come only when it takes a moment.
#[test]
fn a_quick_answer_never_flashes_the_waiting_lines() {
    let h = open(1.0);
    let c = &h.comp;
    c.set_folders(names(&[]));
    c.set_sessions(model(Vec::new()));
    c.set_own(0);
    c.set_loading(true);
    c.set_sessions_loading(true);
    let drawn = || {
        let (x, y) = (c.get_cards_x() + 30.0, c.get_cards_y() + 30.0);
        let f = h.render();
        f.px(h.phys(x), h.phys(y)) != f.px(h.phys(x), h.phys(y + 500.0))
    };
    h.advance(60);
    assert!(!drawn(), "not at once");
    h.advance(200);
    h.advance(16);
    assert!(drawn(), "after a moment");
}
