//! The Files view of the side panel, headless: rows set directly on the window, as the controller sets them. What is
//! held: only the rows in view are built, a click and a right click name their row, the keys reach the list and the
//! filter keeps its letters, the filter counts as the panel's focus, a dim row is dimmer, and the way back takes its
//! room from the header's title.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::platform::Key;
use slint::{ModelRc, SharedString, VecModel};

use crate::appctl::AppCtl;
use crate::ui_harness::{Frame, Harness};
use crate::{AppWindow, FilesRow};

const SCALES2: [f32; 2] = [1.0, 2.25];
/// The number `PanelSlot.kind` has for the Files view.
const KIND: i32 = 7;

fn window(scale: f32) -> Harness<AppWindow> {
    let h = Harness::new(scale, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    AppCtl::push_panel_limits(&h.comp);
    h.advance(0);
    h
}

fn key(k: Key) -> String {
    String::from(char::from(k))
}

fn file(name: &str) -> FilesRow {
    FilesRow {
        name: name.into(),
        live: true,
        ..Default::default()
    }
}

fn open(h: &Harness<AppWindow>, rows: Vec<FilesRow>) {
    h.comp.set_panel_open(true);
    h.comp.set_panel_kind(KIND);
    h.comp.set_panel_title("Files".into());
    h.comp.set_panel_files_item_count(rows.len() as i32);
    h.comp
        .set_panel_files_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
    h.advance(0);
}

fn many(n: usize) -> Vec<FilesRow> {
    (0..n).map(|i| file(&format!("file{i}.txt"))).collect()
}

/// The middle of row `n`, with the list as it is scrolled now.
fn row_mid(h: &Harness<AppWindow>, n: f32) -> (f32, f32) {
    let c = &h.comp;
    (
        c.get_panel_files_list_x() + c.get_panel_body_w() / 2.0,
        c.get_panel_files_list_y()
            + c.get_panel_files_scroll_y()
            + (n + 0.5) * c.get_panel_files_row_h(),
    )
}

/// The keys the list handed to the controller.
fn keys_of(h: &Harness<AppWindow>) -> Rc<RefCell<Vec<String>>> {
    let log = Rc::new(RefCell::new(Vec::new()));
    let to = log.clone();
    h.comp
        .on_panel_files_key(move |k: SharedString| to.borrow_mut().push(k.to_string()));
    log
}

// ---- the rows ----

#[test]
fn ten_thousand_rows_build_only_the_ones_in_view() {
    for s in SCALES2 {
        let h = window(s);
        open(&h, many(10_000));
        let c = &h.comp;
        let row_h = c.get_panel_files_row_h();
        let want = (c.get_panel_files_list_h() / row_h).ceil() as i32 + 2;
        assert_eq!(c.get_panel_files_built(), want, "scale {s}");
        assert!(want < 40, "scale {s}: {want} rows built of 10 000");
        // Down by the scroll the controller put back, and by a row it wants in view.
        c.invoke_panel_files_scroll_to(-100.0 * row_h);
        h.advance(0);
        assert_eq!(c.get_panel_files_first(), 100, "scale {s}");
        c.invoke_panel_files_reveal(5_000);
        h.advance(0);
        let first = c.get_panel_files_first();
        assert!(
            (5_000 - want..=5_000).contains(&first),
            "scale {s}: the first row is {first}"
        );
        assert_eq!(c.get_panel_files_built(), want, "scale {s}: no more built");
        // A shorter list never stays scrolled past its end, and a short one builds what it has.
        open(&h, many(3));
        assert_eq!(c.get_panel_files_scroll_y(), 0.0, "scale {s}");
        assert_eq!(c.get_panel_files_built(), 3, "scale {s}");
    }
}

#[test]
fn a_row_click_and_a_right_click_say_which_row() {
    for s in SCALES2 {
        let h = window(s);
        let clicks = Rc::new(RefCell::new(Vec::<i32>::new()));
        let menus = Rc::new(RefCell::new(Vec::<(i32, f32, f32)>::new()));
        {
            let to = clicks.clone();
            h.comp
                .on_panel_files_row_clicked(move |i| to.borrow_mut().push(i));
            let to = menus.clone();
            h.comp
                .on_panel_files_row_menu(move |i, x, y| to.borrow_mut().push((i, x, y)));
        }
        let mut rows = many(200);
        rows[1] = FilesRow {
            name: "More files are in this folder but not shown.".into(),
            note: true,
            ..Default::default()
        };
        open(&h, rows);
        let (x, y) = row_mid(&h, 2.0);
        h.click(x, y);
        assert_eq!(clicks.borrow().as_slice(), [2], "scale {s}");
        assert!(menus.borrow().is_empty(), "scale {s}");
        // The menu goes where the pointer is, in the window.
        let (x, y) = row_mid(&h, 3.0);
        h.right_click(x, y);
        assert_eq!(clicks.borrow().len(), 1, "scale {s}: no click");
        {
            let menus = menus.borrow();
            let (row, mx, my) = menus[0];
            assert_eq!((menus.len(), row), (1, 3), "scale {s}");
            assert!((mx - x).abs() < 1.0 && (my - y).abs() < 1.0, "scale {s}");
        }
        // A line of plain words is never picked.
        let (x, y) = row_mid(&h, 1.0);
        h.click(x, y);
        h.right_click(x, y);
        assert_eq!(clicks.borrow().len(), 1, "scale {s}");
        assert_eq!(menus.borrow().len(), 1, "scale {s}");
        // Scrolled, the row under the pointer is still the one named.
        h.comp
            .invoke_panel_files_scroll_to(-50.0 * h.comp.get_panel_files_row_h());
        h.advance(0);
        let (x, y) = row_mid(&h, 53.0);
        h.click(x, y);
        assert_eq!(clicks.borrow().last(), Some(&53), "scale {s}");
    }
}

#[test]
fn a_dim_row_is_dimmer_than_a_plain_one() {
    for s in SCALES2 {
        let h = window(s);
        let dim = FilesRow {
            dim: true,
            ..file("MMMM")
        };
        open(&h, vec![file("MMMM"), dim]);
        let f = h.render();
        // The brightest pixel of a row right of its glyph.
        let brightest = |n: f32| {
            let c = &h.comp;
            let x0 = c.get_panel_files_list_x() + 46.0;
            let y0 = c.get_panel_files_list_y() + n * c.get_panel_files_row_h();
            let (x1, y1) = (x0 + 40.0, y0 + c.get_panel_files_row_h());
            let mut best = 0u32;
            for y in (y0 * s) as u32..(y1 * s) as u32 {
                for x in (x0 * s) as u32..(x1 * s) as u32 {
                    let p = f.px(x, y);
                    best = best.max(p[..3].iter().map(|v| u32::from(*v)).sum());
                }
            }
            best
        };
        let (plain, dim) = (brightest(0.0), brightest(1.0));
        assert!(dim > 150, "scale {s}: the dim name is drawn ({dim})");
        assert!(plain > dim + 60, "scale {s}: {plain} against {dim}");
    }
}

#[test]
fn an_empty_list_says_why_and_a_note_takes_the_whole_body() {
    let h = window(1.0);
    open(&h, Vec::new());
    let ground = [23, 23, 23, 255];
    let ink = |f: &Frame| {
        let c = &h.comp;
        let (x, y) = (
            c.get_panel_files_list_x() + 4.0,
            c.get_panel_files_list_y() + 4.0,
        );
        let (x1, y1) = (
            x + c.get_panel_body_w() - 8.0,
            y + c.get_panel_files_list_h() - 8.0,
        );
        f.count_where(x as u32, y as u32, x1 as u32, y1 as u32, |p| {
            !Frame::near(p, ground, 8)
        })
    };
    assert_eq!(ink(&h.render()), 0, "nothing to say, nothing drawn");
    h.comp
        .set_panel_files_empty("No file has that name.".into());
    h.advance(0);
    assert!(ink(&h.render()) > 20, "the words are drawn");
    // Under a note there is no list and no filter to click.
    h.activate();
    let (x, y) = filter_mid(&h);
    h.comp.set_panel_note("The folder is gone.".into());
    h.advance(0);
    h.click(x, y);
    h.advance(0);
    assert!(!h.comp.get_panel_files_filter_focused());
}

// ---- the keys ----

fn filter_mid(h: &Harness<AppWindow>) -> (f32, f32) {
    let c = &h.comp;
    (
        c.get_panel_files_filter_x() + c.get_panel_files_filter_w() / 2.0,
        c.get_panel_files_filter_y() + c.get_panel_files_filter_h() / 2.0,
    )
}

#[test]
fn the_keys_reach_the_view_and_the_filter_keeps_its_letters() {
    let h = window(1.0);
    h.activate();
    let keys = keys_of(&h);
    let edits = Rc::new(RefCell::new(Vec::<String>::new()));
    let menus = Rc::new(RefCell::new(Vec::<i32>::new()));
    let escapes = Rc::new(Cell::new(0));
    {
        let to = edits.clone();
        h.comp
            .on_panel_files_edited(move |t| to.borrow_mut().push(t.to_string()));
        let to = menus.clone();
        h.comp
            .on_panel_files_row_menu(move |i, _, _| to.borrow_mut().push(i));
        let to = escapes.clone();
        h.comp.on_panel_escape(move || to.set(to.get() + 1));
    }
    open(&h, many(50));
    h.comp.invoke_focus_panel();
    h.advance(0);
    for k in [
        Key::UpArrow,
        Key::DownArrow,
        Key::PageUp,
        Key::PageDown,
        Key::Home,
        Key::End,
        Key::LeftArrow,
        Key::RightArrow,
        Key::Return,
    ] {
        h.key_text(&key(k));
    }
    assert_eq!(
        keys.take(),
        [
            "up", "down", "pageup", "pagedown", "home", "end", "left", "right", "enter"
        ]
    );
    // The row menu needs a picked row.
    h.key_with(true, false, &key(Key::F10));
    assert!(menus.borrow().is_empty());
    h.comp.set_panel_files_selected(4);
    h.advance(0);
    h.key_with(true, false, &key(Key::F10));
    assert_eq!(menus.borrow().as_slice(), [4]);
    // Tab goes to the filter: its letters and arrows are its own.
    h.key_text(&key(Key::Tab));
    h.advance(0);
    assert!(h.comp.get_panel_files_filter_focused());
    h.key_text("ab");
    h.key_text(&key(Key::LeftArrow));
    h.key_text(&key(Key::Home));
    assert_eq!(edits.take(), ["a", "ab"]);
    assert_eq!(h.comp.get_panel_files_query().as_str(), "ab");
    assert!(keys.borrow().is_empty(), "none of them reached the list");
    // Down goes to the list, which keeps its picked row.
    h.key_text(&key(Key::DownArrow));
    h.advance(0);
    assert!(!h.comp.get_panel_files_filter_focused());
    assert!(h.comp.get_panel_has_focus(), "the panel still has the keys");
    assert!(keys.borrow().is_empty());
    h.key_text(&key(Key::DownArrow));
    assert_eq!(keys.take(), ["down"]);
    // With no picked row it starts at the first one.
    h.comp.set_panel_files_selected(-1);
    h.comp.invoke_panel_files_focus_filter();
    h.advance(0);
    h.key_text(&key(Key::Return));
    assert_eq!(keys.take(), ["home"]);
    // Escape clears the filter first, then does what it does in every panel.
    h.comp.invoke_panel_files_focus_filter();
    h.advance(0);
    h.key_text(&key(Key::Escape));
    assert_eq!(edits.take(), [""]);
    assert_eq!(h.comp.get_panel_files_query().as_str(), "");
    assert_eq!(escapes.get(), 0);
    h.key_text(&key(Key::Escape));
    assert_eq!(escapes.get(), 1);
}

/// The window's key filter leaves a key to Slint only while one of these says a field has the keys: else what is typed
/// in the filter would go to the shell.
#[test]
fn typing_in_the_filter_counts_as_panel_focus() {
    let h = window(1.0);
    h.activate();
    let pressed = Rc::new(Cell::new(0));
    {
        let to = pressed.clone();
        h.comp.on_panel_pressed(move || to.set(to.get() + 1));
    }
    open(&h, many(5));
    assert!(!h.comp.get_panel_has_focus());
    assert!(!h.comp.get_find_input_focused());
    let (x, y) = filter_mid(&h);
    h.click(x, y);
    h.advance(0);
    assert!(h.comp.get_panel_files_filter_focused());
    assert!(h.comp.get_panel_has_focus());
    assert!(h.comp.get_find_input_focused());
    assert_eq!(pressed.get(), 1, "the controller hears it");
    // On the list the keys are the panel's, and no field has them.
    let (x, y) = row_mid(&h, 1.0);
    h.click(x, y);
    h.advance(0);
    assert!(h.comp.get_panel_has_focus());
    assert!(!h.comp.get_find_input_focused());
}

// ---- the bar ----

#[test]
fn the_switch_shows_only_with_something_to_hide_and_gives_its_room_back() {
    let h = window(1.0);
    let flips = Rc::new(Cell::new(0));
    {
        let to = flips.clone();
        h.comp
            .on_panel_files_hide_toggled(move || to.set(to.get() + 1));
    }
    open(&h, many(5));
    let c = &h.comp;
    let wide = c.get_panel_files_filter_w();
    let half = c.get_panel_files_hide_w() / 2.0;
    let at = (
        c.get_panel_files_hide_x() + half,
        c.get_panel_files_hide_y() + half,
    );
    h.click(at.0, at.1);
    assert_eq!(flips.get(), 0, "no switch without git");
    c.set_panel_files_can_hide(true);
    h.advance(0);
    assert!(c.get_panel_files_filter_w() < wide);
    assert!(c.get_panel_files_filter_x() + c.get_panel_files_filter_w() <= at.0 - half);
    h.click(at.0, at.1);
    assert_eq!(flips.get(), 1);
}

#[test]
fn the_back_button_takes_its_room_from_the_title() {
    for s in SCALES2 {
        let h = window(s);
        h.activate();
        let backs = Rc::new(Cell::new(0));
        {
            let to = backs.clone();
            h.comp
                .on_panel_files_back_clicked(move || to.set(to.get() + 1));
        }
        h.comp.set_panel_open(true);
        h.comp.set_panel_kind(2);
        h.comp.set_panel_title("a long name of a file.txt".into());
        h.comp.set_panel_sub("5 lines, 40 B".into());
        h.advance(0);
        let c = &h.comp;
        assert!(!c.get_panel_files_back_visible(), "scale {s}");
        let (x, w) = (c.get_panel_title_x(), c.get_panel_title_w());
        c.invoke_focus_panel();
        h.advance(0);
        h.key_text(&key(Key::Backspace));
        assert_eq!(backs.get(), 0, "scale {s}: nowhere to go back to");
        c.set_panel_files_back(true);
        h.advance(0);
        assert!(c.get_panel_files_back_visible(), "scale {s}");
        let end = c.get_panel_files_back_x() + c.get_panel_files_back_w();
        let (x2, w2) = (c.get_panel_title_x(), c.get_panel_title_w());
        assert!(x2 >= end, "scale {s}: the title starts after the button");
        assert!(
            ((x + w) - (x2 + w2)).abs() < 1.0,
            "scale {s}: the title ends where it did"
        );
        let mid = c.get_panel_files_back_y() + c.get_panel_files_back_h() / 2.0;
        h.click(end - 8.0, mid);
        assert_eq!(backs.get(), 1, "scale {s}");
        h.key_text(&key(Key::Backspace));
        assert_eq!(backs.get(), 2, "scale {s}: Backspace is the same");
    }
}

#[test]
fn the_rows_and_the_bar_sit_on_whole_device_pixels() {
    for s in [1.0f32, 1.5, 2.25] {
        let h = window(s);
        open(&h, many(20));
        h.comp.set_panel_files_can_hide(true);
        h.comp.set_panel_files_back(true);
        h.advance(0);
        let c = &h.comp;
        for (what, v) in [
            ("row height", c.get_panel_files_row_h()),
            ("list top", c.get_panel_files_list_y()),
            ("filter left", c.get_panel_files_filter_x()),
            ("filter top", c.get_panel_files_filter_y()),
            ("filter height", c.get_panel_files_filter_h()),
            ("switch top", c.get_panel_files_hide_y()),
            ("back left", c.get_panel_files_back_x()),
            ("back top", c.get_panel_files_back_y()),
            ("back height", c.get_panel_files_back_h()),
        ] {
            let dev = v * s;
            assert!(
                (dev - dev.round()).abs() < 0.01,
                "scale {s}: {what} {v} css px is {dev} device px"
            );
        }
    }
}

#[test]
fn the_files_view_has_no_animation_and_no_timer() {
    let src = include_str!("../../ui/files.slint");
    assert!(!src.contains("animate"), "an idle panel runs nothing");
    assert!(!src.contains("Timer"));
}
