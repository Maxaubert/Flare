//! The conversation panel (Surfaces stage 6), headless: the Changes list and diff, drawn from rows set directly on the
//! window as the controller sets them. What is held: only the rows in view are built (a diff of 100 000 rows, a list of
//! 5 000 files), the keys scroll, the added and removed rows wear the theme's inks, and the clicks call back. Every
//! check runs at 100% and 225%.

use std::cell::RefCell;
use std::rc::Rc;

use flare_convo::view::{DiffRow, RowKind, row};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, Global, Model, ModelRc, VecModel};

use crate::appctl::AppCtl;
use crate::convo_ctl::diff_rows;
use crate::ui_harness::{Frame, Harness};
use crate::{AppWindow, ConvoDiffRow, ConvoFileRow, ConvoInk, ConvoNoteRow, Theme};

const SCALES2: [f32; 2] = [1.0, 2.25];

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

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(v)))
}

fn files(n: usize) -> ModelRc<ConvoFileRow> {
    model(
        (0..n)
            .map(|i| ConvoFileRow {
                path: format!("C:\\p\\file{i}.rs").into(),
                name: format!("file{i}.rs").into(),
                dir: "C:\\p".into(),
                meta: "2 edits".into(),
                ..ConvoFileRow::default()
            })
            .collect(),
    )
}

fn diff(n: usize) -> ModelRc<ConvoDiffRow> {
    model(
        (0..n)
            .map(|i| ConvoDiffRow {
                kind: match i % 4 {
                    0 => 1,
                    1 => 2,
                    2 => 3,
                    _ => 1,
                },
                old_no: if i % 4 == 2 {
                    "".into()
                } else {
                    format!("{i}").into()
                },
                new_no: if i % 4 == 1 {
                    "".into()
                } else {
                    format!("{i}").into()
                },
                text: format!("let line_{i} = {i};").into(),
                line: i as i32,
                cont: false,
                label: format!("line {i}").into(),
            })
            .collect(),
    )
}

fn open_changes(h: &Harness<AppWindow>, n_files: usize, selected: &str, n_rows: usize) {
    h.comp.set_panel_open(true);
    h.comp.set_panel_kind(4);
    h.comp.set_panel_title("Changes".into());
    h.comp.set_panel_convo_files(files(n_files));
    h.comp.set_panel_convo_selected(selected.into());
    h.comp.set_panel_convo_rows(diff(n_rows));
    h.comp.set_panel_convo_max_cols(30);
    h.advance(0);
}

/// The physical pixel of css point (x, y).
fn at(h: &Harness<AppWindow>, f: &Frame, x: f32, y: f32) -> [u8; 4] {
    let s = h.scale();
    f.px((x * s) as u32, (y * s) as u32)
}

fn near(a: [u8; 4], b: [u8; 4], tol: u8) -> bool {
    Frame::near(a, b, tol)
}

/// `ink` at `alpha` over `under`.
fn over(under: [u8; 4], ink: slint::Color, alpha: f32) -> [u8; 4] {
    let m = |u: u8, i: u8| (f32::from(u) * (1.0 - alpha) + f32::from(i) * alpha).round() as u8;
    [
        m(under[0], ink.red()),
        m(under[1], ink.green()),
        m(under[2], ink.blue()),
        255,
    ]
}

// ---- the file list ----

#[test]
fn a_big_file_list_builds_only_the_rows_in_view() {
    for s in SCALES2 {
        let h = window(s);
        open_changes(&h, 5_000, "", 0);
        let built = h.comp.get_panel_convo_list_built();
        let row_h = h.comp.get_panel_convo_list_row_h();
        let want = (h.comp.get_panel_body_h() / row_h).ceil() as i32 + 2;
        assert_eq!(built, want, "scale {s}: the view and two spare rows");
        assert!(built < 40, "scale {s}: never the whole list ({built})");
        // A short list builds all it has.
        open_changes(&h, 3, "", 0);
        assert_eq!(h.comp.get_panel_convo_list_built(), 3, "scale {s}");
    }
}

#[test]
fn a_click_on_a_file_picks_it_and_the_bar_goes_back_or_opens_the_path() {
    for s in SCALES2 {
        let h = window(s);
        let picks = Rc::new(RefCell::new(Vec::<String>::new()));
        let opens = Rc::new(RefCell::new(Vec::<String>::new()));
        {
            let picks = picks.clone();
            h.comp
                .on_panel_convo_select(move |p| picks.borrow_mut().push(p.to_string()));
            let opens = opens.clone();
            h.comp
                .on_panel_convo_open(move |p| opens.borrow_mut().push(p.to_string()));
        }
        open_changes(&h, 4, "", 0);
        let (bx, by, bw) = (
            h.comp.get_panel_body_x(),
            h.comp.get_panel_body_y(),
            h.comp.get_panel_body_w(),
        );
        let row_h = h.comp.get_panel_convo_list_row_h();
        h.click(bx + bw / 2.0, by + row_h * 1.5);
        assert_eq!(
            picks.borrow().as_slice(),
            ["C:\\p\\file1.rs"],
            "scale {s}: the second row"
        );
        // In the diff the bar has the way back (left) and the path (the rest).
        open_changes(&h, 4, "C:\\p\\file1.rs", 12);
        h.click(bx + 30.0, by + 15.0);
        assert_eq!(
            picks.borrow().last().map(String::as_str),
            Some(""),
            "scale {s}: back"
        );
        h.click(bx + bw - 40.0, by + 15.0);
        assert_eq!(
            opens.borrow().as_slice(),
            ["C:\\p\\file1.rs"],
            "scale {s}: the path opens the file"
        );
    }
}

// ---- the diff ----

/// The view's own windowing, with a model far longer than the controller ever hands it (it caps a file's diff at
/// `view::MAX_ROWS`; see `convo_ctl`'s `a_capped_diff_...` test for that side).
#[test]
fn the_diff_view_windows_a_model_of_a_hundred_thousand_rows_and_scrolls() {
    for s in SCALES2 {
        let h = window(s);
        h.activate();
        open_changes(&h, 2, "C:\\p\\file0.rs", 100_000);
        let row_h = h.comp.get_panel_convo_diff_row_h();
        let view_h = h.comp.get_panel_body_h() - 30.0;
        let want = (view_h / row_h).ceil() as i32 + 2;
        assert_eq!(h.comp.get_panel_convo_diff_built(), want, "scale {s}");
        assert!(want < 80, "scale {s}: {want} rows built of 100 000");
        h.comp.invoke_focus_panel();
        h.advance(0);
        assert_eq!(h.comp.get_panel_convo_diff_first(), 0);
        for _ in 0..3 {
            h.key_text(&key(Key::DownArrow));
        }
        h.advance(0);
        assert_eq!(h.comp.get_panel_convo_diff_first(), 3, "scale {s}");
        h.key_text(&key(Key::PageDown));
        h.advance(0);
        assert!(h.comp.get_panel_convo_diff_first() > 20, "scale {s}");
        h.key_text(&key(Key::End));
        h.advance(0);
        assert!(h.comp.get_panel_convo_diff_first() > 99_900, "scale {s}");
        h.key_text(&key(Key::Home));
        h.advance(0);
        assert_eq!(h.comp.get_panel_convo_diff_first(), 0, "scale {s}");
        // Still the same few rows: the view moved, the tree did not grow.
        assert_eq!(h.comp.get_panel_convo_diff_built(), want, "scale {s}");
    }
}

#[test]
fn another_file_opens_at_the_top_not_at_the_offset_of_the_last_one() {
    for s in SCALES2 {
        let h = window(s);
        h.activate();
        open_changes(&h, 3, "C:\\p\\file0.rs", 5_000);
        h.comp.invoke_focus_panel();
        h.advance(0);
        h.key_text(&key(Key::PageDown));
        h.key_text(&key(Key::PageDown));
        h.advance(0);
        assert!(h.comp.get_panel_convo_diff_first() > 20, "scale {s}");
        // Back to the list and another file, with a diff just as long.
        h.comp.set_panel_convo_selected("C:\\p\\file1.rs".into());
        h.comp.set_panel_convo_rows(diff(5_000));
        h.advance(0);
        assert_eq!(
            h.comp.get_panel_convo_diff_first(),
            0,
            "scale {s}: the new diff opened part way down"
        );
    }
}

#[test]
fn added_and_removed_rows_wear_the_themes_inks_and_context_rows_wear_none() {
    for s in SCALES2 {
        let h = window(s);
        open_changes(&h, 2, "C:\\p\\file0.rs", 40);
        let ink = ConvoInk::get(&h.comp);
        let ground = {
            let c = Theme::get(&h.comp).get_ground();
            [c.red(), c.green(), c.blue(), 255]
        };
        let f = h.render();
        let (bx, by, bw) = (
            h.comp.get_panel_body_x(),
            h.comp.get_panel_body_y(),
            h.comp.get_panel_body_w(),
        );
        let row_h = h.comp.get_panel_convo_diff_row_h();
        // Rows start under the 30 px bar. Row 0 is context, 1 removed, 2 added; far right of the text.
        let x = bx + bw - 24.0;
        let y = |n: f32| by + 30.0 + n * row_h + row_h / 2.0;
        let ctx = at(&h, &f, x, y(0.0));
        let removed = at(&h, &f, x, y(1.0));
        let added = at(&h, &f, x, y(2.0));
        assert!(
            near(ctx, ground, 3),
            "scale {s}: context {ctx:?} on {ground:?}"
        );
        assert!(
            near(removed, over(ground, ink.get_removed(), 0.16), 4),
            "scale {s}: removed {removed:?}"
        );
        assert!(
            near(added, over(ground, ink.get_added(), 0.16), 4),
            "scale {s}: added {added:?}"
        );
        assert!(!near(added, removed, 8), "scale {s}: the two inks differ");
    }
}

#[test]
fn backspace_goes_back_from_a_diff_and_the_arrows_do_not_scroll_an_empty_one() {
    let h = window(1.0);
    h.activate();
    let picks = Rc::new(RefCell::new(Vec::<String>::new()));
    {
        let picks = picks.clone();
        h.comp
            .on_panel_convo_select(move |p| picks.borrow_mut().push(p.to_string()));
    }
    open_changes(&h, 2, "C:\\p\\file0.rs", 0);
    h.comp.invoke_focus_panel();
    h.advance(0);
    h.key_text(&key(Key::DownArrow));
    h.advance(0);
    assert_eq!(h.comp.get_panel_convo_diff_first(), 0, "nothing to scroll");
    h.key_text(&key(Key::Backspace));
    assert_eq!(picks.borrow().as_slice(), [""], "back to the list");
    // In the list, Backspace is nobody's.
    open_changes(&h, 2, "", 0);
    h.key_text(&key(Key::Backspace));
    assert_eq!(picks.borrow().len(), 1);
}

// ---- long lines ----

/// Shows `lines` as the controller does: cut to the columns that fit, or not.
fn show_lines(h: &Harness<AppWindow>, lines: &[DiffRow], wrap: bool) {
    open_changes(h, 1, "a.rs", 0);
    let cols = if wrap {
        h.comp.get_panel_convo_wrap_cols()
    } else {
        0
    };
    let (rows, widest) = diff_rows(lines, usize::try_from(cols).unwrap());
    h.comp.set_panel_convo_rows(model(rows));
    h.comp.set_panel_convo_max_cols(widest as i32);
    h.comp.set_panel_convo_wrapped_cols(cols);
    h.advance(0);
}

#[test]
fn a_wrapped_diff_fits_the_view_builds_only_what_is_seen_and_has_no_side_scroll() {
    for s in SCALES2 {
        let h = window(s);
        h.activate();
        let lines: Vec<DiffRow> = (1..=5_000)
            .map(|n| row(RowKind::Added, 0, n, "x".repeat(400)))
            .collect();
        show_lines(&h, &lines, true);
        let body = h.comp.get_panel_body_w();
        assert!(
            (h.comp.get_panel_convo_diff_content_w() - body).abs() < 0.5,
            "scale {s}: {} in {body}",
            h.comp.get_panel_convo_diff_content_w()
        );
        assert!(h.comp.get_panel_convo_diff_built() < 60, "scale {s}");
        h.comp.invoke_focus_panel();
        h.advance(0);
        h.key_text(&key(Key::RightArrow));
        h.advance(0);
        assert!(
            h.comp.get_panel_convo_diff_scroll_x().abs() < 0.5,
            "scale {s}: nothing is to the right"
        );
        // Not wrapped: one row a line, and the rest of it is to the right.
        show_lines(&h, &lines, false);
        assert!(
            h.comp.get_panel_convo_diff_content_w() > body * 2.0,
            "scale {s}"
        );
        h.key_text(&key(Key::RightArrow));
        h.advance(0);
        assert!(h.comp.get_panel_convo_diff_scroll_x() < -1.0, "scale {s}");
        // Wrapped again: back at the left edge.
        show_lines(&h, &lines, true);
        h.advance(0);
        assert!(
            h.comp.get_panel_convo_diff_scroll_x().abs() < 0.5,
            "scale {s}: back at the left edge"
        );
    }
}

#[test]
fn a_row_that_goes_on_has_the_tint_and_no_number_and_no_sign() {
    for s in SCALES2 {
        let h = window(s);
        show_lines(&h, &[row(RowKind::Added, 0, 4, "x".repeat(200))], true);
        let f = h.render();
        let (bx, by) = (h.comp.get_panel_body_x(), h.comp.get_panel_body_y() + 30.0);
        let (row_h, num_w) = (
            h.comp.get_panel_convo_diff_row_h(),
            h.comp.get_panel_convo_diff_num_w(),
        );
        let ground = {
            let c = Theme::get(&h.comp).get_ground();
            [c.red(), c.green(), c.blue(), 255]
        };
        let tint = over(ground, ConvoInk::get(&h.comp).get_added(), 0.16);
        // What is drawn over the tint between two points of a row.
        let ink = |n: f32, x0: f32, x1: f32| {
            f.count_where(
                h.phys(bx + x0),
                h.phys(by + n * row_h + 1.0),
                h.phys(bx + x1),
                h.phys(by + (n + 1.0) * row_h - 1.0),
                |p| !near(p, tint, 12),
            )
        };
        let (numbers, sign) = ((3.0, 2.0 * num_w), (2.0 * num_w + 2.0, 2.0 * num_w + 18.0));
        assert!(ink(0.0, numbers.0, numbers.1) > 0, "scale {s}: its number");
        assert!(ink(0.0, sign.0, sign.1) > 0, "scale {s}: its sign");
        assert_eq!(ink(1.0, numbers.0, numbers.1), 0, "scale {s}: a number");
        assert_eq!(ink(1.0, sign.0, sign.1), 0, "scale {s}: a sign");
        let text = 2.0 * num_w + 24.0;
        assert!(ink(1.0, text, text + 60.0) > 0, "scale {s}: the text");
    }
}

#[test]
fn the_wrap_button_is_there_for_a_diff_and_never_over_the_switch() {
    for s in SCALES2 {
        for want in [240.0f32, 600.0] {
            let h = open_sources(s, want);
            let at = format!("scale {s}, {want} css px");
            assert!(!h.comp.get_panel_wrap_button_visible(), "{at}: the list");
            h.comp.set_panel_convo_selected("a.rs".into());
            h.advance(0);
            let left = h.comp.get_page_left() + h.comp.get_panel_slot_x();
            let (x, w) = (
                h.comp.get_panel_convo_source_x(),
                h.comp.get_panel_convo_source_w(),
            );
            assert!(x >= left, "{at}: the switch starts at {x}, not {left}");
            if want > 500.0 {
                assert!(h.comp.get_panel_wrap_button_visible(), "{at}: a diff");
            }
            if !h.comp.get_panel_wrap_button_visible() {
                continue;
            }
            let bx = h.comp.get_panel_wrap_button_x();
            assert!(bx >= x + w, "{at}: over the switch");
            let pressed = Rc::new(RefCell::new(0));
            {
                let pressed = pressed.clone();
                h.comp
                    .on_panel_wrap_toggled(move || *pressed.borrow_mut() += 1);
            }
            h.click(
                bx + h.comp.get_panel_wrap_button_w() / 2.0,
                h.comp.get_panel_wrap_button_y() + 12.0,
            );
            assert_eq!(*pressed.borrow(), 1, "{at}");
        }
        // A remote tab has no switch, so the button always has its room.
        let h = open_sources(s, 240.0);
        h.comp.set_panel_convo_sources(false);
        h.comp.set_panel_convo_selected("a.rs".into());
        h.advance(0);
        assert!(h.comp.get_panel_wrap_button_visible(), "scale {s}");
    }
}

// ---- the source switch and git's rows ----

/// The panel at `want` css px wide, with the switch.
fn open_sources(s: f32, want: f32) -> Harness<AppWindow> {
    let h = Harness::new(s, 1400, 640, || {
        AppWindow::new().expect("the window builds")
    });
    AppCtl::push_panel_limits(&h.comp);
    h.advance(0);
    h.comp.set_panel_share(want / h.comp.get_page_w());
    open_changes(&h, 2, "", 0);
    h.comp.set_panel_sub("2 files".into());
    h.comp.set_panel_convo_sources(true);
    h.advance(0);
    h
}

#[test]
fn the_source_switch_fits_the_header_and_the_count_gives_way_first() {
    for s in SCALES2 {
        // The narrowest panel, one that still has the short words, and one with the full words.
        for (want, count) in [(240.0f32, false), (440.0, true), (600.0, true)] {
            let h = open_sources(s, want);
            let at = format!("scale {s}, {want} css px");
            let slot_w = h.comp.get_panel_visible_w();
            assert!((slot_w - want).abs() < 2.0, "{at}: the slot is {slot_w}");
            let left = h.comp.get_page_left() + h.comp.get_panel_slot_x();
            let (x, w) = (
                h.comp.get_panel_convo_source_x(),
                h.comp.get_panel_convo_source_w(),
            );
            assert!(h.comp.get_panel_convo_sources_visible(), "{at}");
            assert!(w > 90.0, "{at}: three words, {w}");
            assert!(x >= left, "{at}: starts at {x}, the panel at {left}");
            assert!(
                x + w <= left + slot_w - 28.0,
                "{at}: ends at {}, over the close button",
                x + w
            );
            assert_eq!(h.comp.get_panel_sub_visible(), count, "{at}: the count");
            // The text of the title never runs under the switch: it is whole or not there.
            if count {
                assert!(h.comp.get_panel_title_visible(), "{at}: the title");
            }
        }
        // No switch: the header is as it was.
        let h = open_sources(s, 240.0);
        h.comp.set_panel_convo_sources(false);
        h.advance(0);
        assert!(!h.comp.get_panel_convo_sources_visible());
        assert!(h.comp.get_panel_sub_visible() && h.comp.get_panel_title_visible());
    }
}

#[test]
fn each_segment_picks_its_source_also_the_one_on_show() {
    for s in SCALES2 {
        for want in [240.0f32, 600.0] {
            let h = open_sources(s, want);
            let picks = Rc::new(RefCell::new(Vec::<i32>::new()));
            {
                let picks = picks.clone();
                h.comp
                    .on_panel_convo_source_picked(move |i| picks.borrow_mut().push(i));
            }
            let (x, y, w) = (
                h.comp.get_panel_convo_source_x(),
                h.comp.get_panel_convo_source_y() + 11.0,
                h.comp.get_panel_convo_source_w(),
            );
            h.click(x + 8.0, y);
            h.click(x + w / 2.0, y);
            h.click(x + w - 8.0, y);
            assert_eq!(*picks.borrow(), [0, 1, 2], "scale {s}, {want} css px");
        }
    }
}

#[test]
fn the_counts_of_a_git_row_wear_the_two_inks() {
    for s in SCALES2 {
        for want in [240.0f32, 600.0] {
            let h = open_sources(s, want);
            let at = format!("scale {s}, {want} css px");
            // Greenish and reddish pixels in the first row, right of the name.
            let tinted = |h: &Harness<AppWindow>| {
                let f = h.render();
                let (x, y) = (h.comp.get_panel_body_x(), h.comp.get_panel_body_y());
                let w = h.comp.get_panel_body_w();
                let area = (
                    h.phys(x + w / 2.0),
                    h.phys(y),
                    h.phys(x + w - 1.0),
                    h.phys(y + h.comp.get_panel_convo_list_row_h() / 2.0),
                );
                let count = |more: usize, less: usize| {
                    f.count_where(area.0, area.1, area.2, area.3, |p| {
                        i32::from(p[more]) - i32::from(p[less]) > 15
                    })
                };
                (count(1, 0), count(0, 1))
            };
            let row = |added: &str, removed: &str| {
                model(vec![ConvoFileRow {
                    path: "a.rs".into(),
                    name: "a.rs".into(),
                    added: added.into(),
                    removed: removed.into(),
                    state: "staged".into(),
                    ..ConvoFileRow::default()
                }])
            };
            h.comp.set_panel_convo_files(row("+12", "-34"));
            h.advance(0);
            let (green, red) = tinted(&h);
            assert!(green > 0 && red > 0, "{at}: {green} green, {red} red");
            h.comp.set_panel_convo_files(row("+12", ""));
            h.advance(0);
            let (green, red) = tinted(&h);
            assert!(green > 0 && red == 0, "{at}: {green} green, {red} red");
        }
    }
}

#[test]
fn long_line_numbers_get_the_room_they_need_and_short_ones_keep_theirs() {
    for s in SCALES2 {
        let h = window(s);
        open_changes(&h, 1, "a.rs", 10);
        let short = h.comp.get_panel_convo_diff_num_w();
        h.comp.set_panel_convo_num_chars(3);
        h.advance(0);
        assert_eq!(h.comp.get_panel_convo_diff_num_w(), short, "scale {s}");
        h.comp.set_panel_convo_num_chars(6);
        h.advance(0);
        assert!(h.comp.get_panel_convo_diff_num_w() > short, "scale {s}");
    }
}

// ---- selected lines and notes ----

/// A diff of `rows` lines in a local tab's panel of `want` css px.
fn open_picks(s: f32, want: f32, rows: usize) -> Harness<AppWindow> {
    let h = open_sources(s, want);
    h.activate();
    h.comp.set_panel_convo_selected("a.rs".into());
    h.comp.set_panel_convo_rows(diff(rows));
    h.advance(0);
    h
}

fn notes(n: usize) -> ModelRc<ConvoNoteRow> {
    model(
        (0..n)
            .map(|i| ConvoNoteRow {
                path: "crates/flare/src/some/long/path/file.rs".into(),
                place: "lines 4 to 9 of the edit".into(),
                text: format!("note {i} with more words than a narrow panel has room for").into(),
            })
            .collect(),
    )
}

/// The middle of row `n` of a diff that is at its top, and where its first row starts.
fn row_at(h: &Harness<AppWindow>, n: f32) -> (f32, f32) {
    let bar = (30.0 * h.scale()).round() / h.scale();
    (
        h.comp.get_panel_body_x() + h.comp.get_panel_body_w() / 2.0,
        h.comp.get_panel_body_y() + bar + (n + 0.5) * h.comp.get_panel_convo_diff_row_h(),
    )
}

/// The foot of the panel's body.
fn foot(h: &Harness<AppWindow>) -> f32 {
    h.comp.get_panel_body_y() + h.comp.get_panel_body_h()
}

#[test]
fn a_drag_over_a_diff_names_its_lines_and_never_scrolls_it() {
    for s in SCALES2 {
        let h = open_picks(s, 600.0, 200);
        let downs = Rc::new(RefCell::new(Vec::<(i32, bool)>::new()));
        let moves = Rc::new(RefCell::new(Vec::<i32>::new()));
        {
            let d = downs.clone();
            h.comp
                .on_panel_convo_line_down(move |line, shift| d.borrow_mut().push((line, shift)));
            let m = moves.clone();
            h.comp
                .on_panel_convo_line_move(move |line| m.borrow_mut().push(line));
        }
        h.drag(row_at(&h, 6.0), row_at(&h, 2.0), 4);
        h.advance(0);
        assert_eq!(downs.borrow_mut().split_off(0), [(6, false)], "scale {s}");
        assert_eq!(moves.borrow().last(), Some(&2), "scale {s}: upward");
        assert_eq!(h.comp.get_panel_convo_diff_first(), 0, "scale {s}: no pan");
        // Only the left button selects, and Shift is told.
        let (x, y) = row_at(&h, 4.0);
        h.right_click(x, y);
        assert!(downs.borrow().is_empty(), "scale {s}: another button");
        let shift = |down: bool| {
            let text = key(Key::Shift).into();
            h.comp.window().dispatch_event(if down {
                WindowEvent::KeyPressed { text }
            } else {
                WindowEvent::KeyReleased { text }
            });
        };
        shift(true);
        h.click(x, y);
        shift(false);
        assert_eq!(downs.borrow_mut().split_off(0), [(4, true)], "scale {s}");
        // Past the foot of the view: the last line in view, never one that is out of it.
        h.comp.set_panel_convo_notes(notes(3));
        h.advance(0);
        let seen = (h.comp.get_panel_convo_notes_y() - row_at(&h, -0.5).1)
            / h.comp.get_panel_convo_diff_row_h();
        let from = row_at(&h, 1.0);
        h.move_to(from.0, from.1);
        h.press(from.0, from.1, PointerEventButton::Left);
        h.move_to(from.0, foot(&h) - 2.0);
        h.release(from.0, foot(&h) - 2.0, PointerEventButton::Left);
        let last = *moves.borrow().last().unwrap() as f32;
        assert!(
            last <= seen && last > seen - 2.0,
            "scale {s}: {last} of {seen} rows in view"
        );
        // Under the last line of a short diff.
        h.comp.set_panel_convo_rows(diff(3));
        h.advance(0);
        downs.borrow_mut().clear();
        let (x, y) = row_at(&h, 5.0);
        h.click(x, y);
        assert_eq!(downs.borrow_mut().split_off(0), [(-1, false)], "scale {s}");
        // A remote tab: no line is told, and no strip is there.
        h.comp.set_panel_convo_sources(false);
        h.comp.set_panel_convo_sel_a(1);
        h.comp.set_panel_convo_sel_b(1);
        h.advance(0);
        let (x, y) = row_at(&h, 1.0);
        h.click(x, y);
        assert!(downs.borrow().is_empty(), "scale {s}: a remote tab");
        assert!(!h.comp.get_panel_convo_note_shown() && !h.comp.get_panel_convo_notes_shown());
    }
}

#[test]
fn a_selected_line_is_lit_on_every_row_it_has_and_only_there() {
    for s in SCALES2 {
        let h = open_sources(s, 600.0);
        let lines = [
            row(RowKind::Added, 0, 4, "x".repeat(150)),
            row(RowKind::Added, 0, 5, "y"),
        ];
        show_lines(&h, &lines, true);
        let rows = h.comp.get_panel_convo_rows();
        let parts = rows.iter().filter(|r| r.line == 0).count();
        assert!(parts >= 2, "scale {s}: {parts} rows for the long line");
        let look = || {
            let f = h.render();
            let x = h.comp.get_panel_body_x() + 3.0;
            (0..=parts)
                .map(|n| at(&h, &f, x, row_at(&h, n as f32).1))
                .collect::<Vec<_>>()
        };
        let before = look();
        h.comp.set_panel_convo_sel_a(0);
        h.comp.set_panel_convo_sel_b(0);
        h.advance(0);
        let after = look();
        for n in 0..parts {
            assert!(!near(before[n], after[n], 12), "scale {s}: row {n} is lit");
        }
        assert!(near(after[0], after[parts - 1], 3), "scale {s}: all alike");
        assert!(
            near(before[parts], after[parts], 3),
            "scale {s}: the next line is not"
        );
    }
}

/// On the selection a removed line's sign and the line numbers would be lost in their own inks: they wear the text's.
#[test]
fn a_selected_lines_sign_and_number_can_be_read() {
    for s in SCALES2 {
        let h = open_sources(s, 600.0);
        show_lines(&h, &[row(RowKind::Removed, 7, 0, "old")], true);
        h.comp.set_panel_convo_sel_a(0);
        h.comp.set_panel_convo_sel_b(0);
        h.advance(0);
        let f = h.render();
        let c = &h.comp;
        let (x, y, row_h) = (
            c.get_panel_body_x(),
            row_at(&h, 0.0).1,
            c.get_panel_convo_diff_row_h(),
        );
        let ground = at(&h, &f, x + 3.0, y);
        let light = |p: [u8; 4]| p[..3].iter().map(|c| i32::from(*c)).sum::<i32>();
        // The brightest pixel between two css px across the row, over the ground.
        let brightest = |from: f32, to: f32| {
            let mut best = 0;
            for px in ((x + from) * s) as u32..((x + to) * s) as u32 {
                for py in ((y - row_h / 2.0) * s) as u32 + 1..((y + row_h / 2.0) * s) as u32 - 1 {
                    best = best.max(light(f.px(px, py)));
                }
            }
            best - light(ground)
        };
        assert!(brightest(8.0, 38.0) > 120, "scale {s}: the number");
        assert!(brightest(80.0, 98.0) > 120, "scale {s}: the sign");
    }
}

#[test]
fn the_note_strips_fit_the_panel_and_their_buttons_call_once() {
    for s in SCALES2 {
        for want in [240.0f32, 600.0] {
            let h = open_picks(s, want, 200);
            let at = format!("scale {s}, {want} css px");
            let c = &h.comp;
            assert!(!c.get_panel_convo_note_shown() && !c.get_panel_convo_notes_shown());
            let built = c.get_panel_convo_diff_built();
            let log = Rc::new(RefCell::new(Vec::<String>::new()));
            {
                let l = log.clone();
                c.on_panel_convo_note_add(move |t| l.borrow_mut().push(format!("add {t}")));
                let l = log.clone();
                c.on_panel_convo_note_remove(move |i| l.borrow_mut().push(format!("remove {i}")));
                let l = log.clone();
                c.on_panel_convo_notes_send(move || l.borrow_mut().push("send".into()));
            }
            c.set_panel_convo_sel_a(2);
            c.set_panel_convo_sel_b(3);
            c.set_panel_convo_note_label("Note on lines 2 to 3".into());
            c.set_panel_convo_notes(notes(2));
            h.advance(0);
            assert!(c.get_panel_convo_note_shown() && c.get_panel_convo_notes_shown());
            let (ny, nh) = (c.get_panel_convo_note_y(), c.get_panel_convo_note_h());
            let (ly, lh) = (c.get_panel_convo_notes_y(), c.get_panel_convo_notes_h());
            assert!(nh > 40.0 && lh > 80.0, "{at}: {nh} and {lh}");
            assert!((ny + nh - ly).abs() < 0.5, "{at}: one above the other");
            assert!((ly + lh - foot(&h)).abs() < 0.5, "{at}: at the foot");
            assert!(ny > row_at(&h, 4.0).1, "{at}: the diff keeps some rows");
            assert!(c.get_panel_convo_diff_built() < built, "{at}: a lower view");
            assert!(c.get_panel_convo_note_field_w() > 90.0, "{at}: the field");
            // The field takes the keys, and what is typed goes with "Add note".
            let (left, right) = (
                c.get_panel_body_x(),
                c.get_panel_body_x() + c.get_panel_body_w(),
            );
            h.click(left + 40.0, ny + 38.0);
            h.advance(0);
            assert!(c.get_find_input_focused(), "{at}: no chord takes them");
            assert!(c.get_panel_has_focus(), "{at}: the panel's");
            h.key_text("why?");
            assert_eq!(c.get_panel_convo_note_draft().as_str(), "why?", "{at}");
            h.click(right - 30.0, ny + 38.0);
            h.click(right - 20.0, ly + 36.0 + 18.0);
            h.click(right - 40.0, ly + lh - 18.0);
            assert_eq!(*log.borrow(), ["add why?", "remove 1", "send"], "{at}");
            // More notes than three rows: the strip stays as high as three, and the newest is in view.
            c.set_panel_convo_notes(notes(3));
            h.advance(0);
            let three = c.get_panel_convo_notes_h();
            c.set_panel_convo_notes(notes(20));
            h.advance(0);
            assert_eq!(c.get_panel_convo_notes_h(), three, "{at}");
            let ly = c.get_panel_convo_notes_y();
            h.click(right - 20.0, ly + 2.0 * 36.0 + 18.0);
            assert_eq!(log.borrow().last().unwrap(), "remove 19", "{at}");
            // The list has the notes too, and never the field.
            c.set_panel_convo_selected("".into());
            h.advance(0);
            assert!(c.get_panel_convo_notes_shown() && !c.get_panel_convo_note_shown());
        }
    }
}

#[test]
fn a_field_that_goes_with_the_keys_leaves_them_to_the_panel() {
    for s in SCALES2 {
        let h = open_picks(s, 600.0, 50);
        h.comp.set_panel_convo_sel_a(2);
        h.comp.set_panel_convo_sel_b(2);
        h.advance(0);
        h.click(
            h.comp.get_panel_body_x() + 40.0,
            h.comp.get_panel_convo_note_y() + 38.0,
        );
        h.advance(0);
        assert!(h.comp.get_find_input_focused(), "scale {s}");
        h.comp.set_panel_convo_sel_a(-1);
        h.comp.set_panel_convo_sel_b(-1);
        h.advance(0);
        assert!(!h.comp.get_find_input_focused(), "scale {s}");
        assert!(h.comp.get_panel_has_focus(), "scale {s}");
        h.key_text(&key(Key::DownArrow));
        h.advance(0);
        assert_eq!(h.comp.get_panel_convo_diff_first(), 1, "scale {s}");
    }
}

#[test]
fn the_line_just_pressed_is_not_left_behind_the_strip() {
    for s in SCALES2 {
        let h = open_picks(s, 600.0, 200);
        let weak = h.comp.as_weak();
        h.comp.on_panel_convo_line_down(move |line, _| {
            let c = weak.unwrap();
            c.set_panel_convo_sel_a(line);
            c.set_panel_convo_sel_b(line);
        });
        let x = h.comp.get_panel_body_x() + h.comp.get_panel_body_w() / 2.0;
        h.click(x, foot(&h) - 4.0);
        h.advance(0);
        let line = h.comp.get_panel_convo_sel_a();
        assert!(h.comp.get_panel_convo_note_shown() && line > 5, "scale {s}");
        let room = (h.comp.get_panel_convo_note_y() - row_at(&h, -0.5).1)
            / h.comp.get_panel_convo_diff_row_h();
        let first = h.comp.get_panel_convo_diff_first();
        assert!(
            first > 0 && line >= first && ((line - first) as f32) < room,
            "scale {s}: line {line}, {room} rows from {first}"
        );
        // One that is in view stays where it is.
        h.comp.set_panel_convo_sel_a(-1);
        h.advance(0);
        let (x, y) = row_at(&h, 3.0);
        h.click(x, y);
        h.advance(0);
        assert_eq!(h.comp.get_panel_convo_diff_first(), first, "scale {s}");
    }
}

// ---- the keys ----

/// Presses `k` with Shift or without.
fn press(h: &Harness<AppWindow>, shift: bool, k: Key) {
    h.key_with(shift, false, &key(k));
    h.advance(0);
}

fn ctrl_enter(h: &Harness<AppWindow>) {
    h.key_with(false, true, &key(Key::Return));
    h.advance(0);
}

/// The marked row, which must be whole in view.
fn mark(h: &Harness<AppWindow>) -> i32 {
    let c = &h.comp;
    let (mark, first) = (c.get_panel_convo_mark(), c.get_panel_convo_list_first());
    let row_h = c.get_panel_convo_list_row_h();
    let foot = (mark - first + 1) as f32 * row_h;
    // The first row may be part of a row, so the foot can be less than a row past the view.
    assert!(
        mark >= first && foot < c.get_panel_body_h() + row_h,
        "row {mark} from {first}"
    );
    mark
}

#[test]
fn the_keys_mark_a_file_keep_it_in_view_and_open_it() {
    for s in SCALES2 {
        let h = open_sources(s, 600.0);
        h.activate();
        h.comp.set_panel_convo_files(files(2_000));
        let picks = Rc::new(RefCell::new(Vec::<String>::new()));
        {
            let picks = picks.clone();
            h.comp
                .on_panel_convo_select(move |p| picks.borrow_mut().push(p.to_string()));
        }
        h.comp.invoke_focus_panel();
        h.advance(0);
        press(&h, false, Key::Return);
        assert!(picks.borrow().is_empty(), "scale {s}: no mark yet");
        press(&h, false, Key::DownArrow);
        assert_eq!(mark(&h), 0, "scale {s}: the first in view");
        press(&h, false, Key::DownArrow);
        assert_eq!(mark(&h), 1, "scale {s}");
        press(&h, false, Key::UpArrow);
        press(&h, false, Key::UpArrow);
        assert_eq!(mark(&h), 0, "scale {s}: never above the first");
        for _ in 0..40 {
            press(&h, false, Key::DownArrow);
            mark(&h);
        }
        assert!(h.comp.get_panel_convo_list_first() > 10, "scale {s}");
        press(&h, false, Key::PageDown);
        let paged = mark(&h);
        assert!(paged > 45, "scale {s}: {paged}");
        press(&h, false, Key::PageUp);
        assert_eq!(mark(&h), 40, "scale {s}");
        press(&h, false, Key::End);
        assert_eq!(mark(&h), 1_999, "scale {s}");
        press(&h, false, Key::DownArrow);
        assert_eq!(mark(&h), 1_999, "scale {s}: never under the last");
        press(&h, false, Key::Home);
        assert_eq!(mark(&h), 0, "scale {s}");
        press(&h, false, Key::DownArrow);
        press(&h, false, Key::Return);
        h.key_text(" ");
        assert_eq!(
            *picks.borrow(),
            ["C:\\p\\file1.rs", "C:\\p\\file1.rs"],
            "scale {s}"
        );
        // The mark is drawn while the panel has the keys.
        let look = || {
            let (x, y) = (h.comp.get_panel_body_x(), h.comp.get_panel_body_y());
            let row_h = h.comp.get_panel_convo_list_row_h();
            let f = h.render();
            [0.5f32, 1.5].map(|n| at(&h, &f, x + 4.0, y + n * row_h))
        };
        let [other, marked] = look();
        assert!(!near(other, marked, 4), "scale {s}: the mark is seen");
        // A press takes over from the keys.
        h.click(
            h.comp.get_panel_body_x() + 100.0,
            h.comp.get_panel_body_y() + 4.0,
        );
        assert_eq!(h.comp.get_panel_convo_mark(), -1, "scale {s}");
        // An empty list has nothing to mark.
        h.comp.set_panel_convo_files(files(0));
        press(&h, false, Key::DownArrow);
        assert_eq!(h.comp.get_panel_convo_mark(), -1, "scale {s}");
    }
}

#[test]
fn left_and_right_pick_the_source_beside_and_never_the_one_on_show() {
    for s in SCALES2 {
        let h = open_sources(s, 600.0);
        h.activate();
        let picks = Rc::new(RefCell::new(Vec::<i32>::new()));
        {
            let picks = picks.clone();
            let weak = h.comp.as_weak();
            h.comp.on_panel_convo_source_picked(move |i| {
                picks.borrow_mut().push(i);
                weak.unwrap().set_panel_convo_source(i);
            });
        }
        h.comp.invoke_focus_panel();
        h.advance(0);
        for k in [Key::LeftArrow, Key::RightArrow, Key::RightArrow] {
            press(&h, false, k);
        }
        press(&h, false, Key::RightArrow);
        press(&h, false, Key::LeftArrow);
        assert_eq!(*picks.borrow(), [1, 2, 1], "scale {s}: none past the ends");
        // A remote tab has one source.
        h.comp.set_panel_convo_sources(false);
        press(&h, false, Key::RightArrow);
        assert_eq!(picks.borrow().len(), 3, "scale {s}: a remote tab");
    }
}

#[test]
fn the_keys_of_a_diff_scroll_until_a_line_is_selected_and_then_move_it() {
    for s in SCALES2 {
        let h = open_picks(s, 600.0, 200);
        let c = &h.comp;
        let log = Rc::new(RefCell::new(Vec::<String>::new()));
        {
            let l = log.clone();
            c.on_panel_convo_line_step(move |by, shift| {
                l.borrow_mut().push(format!("step {by} {shift}"));
            });
            let l = log.clone();
            c.on_panel_convo_line_down(move |line, _| l.borrow_mut().push(format!("down {line}")));
            let l = log.clone();
            c.on_panel_convo_note_add(move |t| l.borrow_mut().push(format!("add {t}")));
            let l = log.clone();
            c.on_panel_convo_notes_send(move || l.borrow_mut().push("send".into()));
            let l = log.clone();
            c.on_panel_escape(move || l.borrow_mut().push("escape".into()));
        }
        let took = || log.borrow_mut().split_off(0);
        c.invoke_focus_panel();
        h.advance(0);
        press(&h, false, Key::DownArrow);
        press(&h, true, Key::DownArrow);
        assert_eq!(c.get_panel_convo_diff_first(), 2, "scale {s}: they scroll");
        press(&h, false, Key::Return);
        ctrl_enter(&h);
        assert!(took().is_empty(), "scale {s}: nothing to write or to send");
        h.key_text(" ");
        assert_eq!(took(), ["step 0 false"], "scale {s}");
        // As the controller does for that line.
        c.set_panel_convo_sel_a(4);
        c.set_panel_convo_sel_b(4);
        h.advance(0);
        press(&h, false, Key::DownArrow);
        press(&h, true, Key::DownArrow);
        press(&h, false, Key::UpArrow);
        press(&h, true, Key::UpArrow);
        let steps = [
            "step 1 false",
            "step 1 true",
            "step -1 false",
            "step -1 true",
        ];
        assert_eq!(took(), steps, "scale {s}");
        assert_eq!(c.get_panel_convo_diff_first(), 2, "scale {s}: no scroll");
        // Enter goes to the field, Enter there adds the note.
        press(&h, false, Key::Return);
        assert!(c.get_find_input_focused(), "scale {s}: the field");
        h.key_text("why?");
        press(&h, false, Key::Return);
        assert_eq!(took(), ["add why?"], "scale {s}");
        // Ctrl+Enter there takes the note along; one that is refused stays, and nothing is sent.
        ctrl_enter(&h);
        assert_eq!(took(), ["add why?"], "scale {s}");
        c.set_panel_convo_note_draft("".into());
        ctrl_enter(&h);
        assert_eq!(took(), ["send"], "scale {s}");
        // Escape: to the diff, then the lines go, then out of the panel.
        press(&h, false, Key::Escape);
        assert!(!c.get_find_input_focused(), "scale {s}");
        assert!(c.get_panel_has_focus(), "scale {s}: the panel has the keys");
        assert!(took().is_empty() && c.get_panel_convo_sel_a() == 4);
        press(&h, false, Key::Escape);
        assert_eq!(took(), ["down -1"], "scale {s}");
        c.set_panel_convo_sel_a(-1);
        c.set_panel_convo_sel_b(-1);
        h.advance(0);
        press(&h, false, Key::Escape);
        assert_eq!(took(), ["escape"], "scale {s}");
        // With notes, Ctrl+Enter in the diff and in the list.
        c.set_panel_convo_notes(notes(1));
        h.advance(0);
        ctrl_enter(&h);
        c.set_panel_convo_selected("".into());
        h.advance(0);
        ctrl_enter(&h);
        assert_eq!(took(), ["send", "send"], "scale {s}");
        // A remote tab: no line and no note, and the arrows scroll.
        c.set_panel_convo_sources(false);
        c.set_panel_convo_selected("b.rs".into());
        h.advance(0);
        h.key_text(" ");
        ctrl_enter(&h);
        press(&h, false, Key::DownArrow);
        assert!(took().is_empty(), "scale {s}: a remote tab");
        assert_eq!(c.get_panel_convo_diff_first(), 1, "scale {s}");
    }
}

#[test]
fn delete_takes_the_newest_note_away_and_never_while_the_field_has_the_keys() {
    for s in SCALES2 {
        let h = open_picks(s, 600.0, 20);
        let c = &h.comp;
        let gone = Rc::new(RefCell::new(Vec::<i32>::new()));
        {
            let gone = gone.clone();
            c.on_panel_convo_note_remove(move |i| gone.borrow_mut().push(i));
        }
        let took = || gone.borrow_mut().split_off(0);
        c.invoke_focus_panel();
        h.advance(0);
        press(&h, false, Key::Delete);
        assert!(took().is_empty(), "scale {s}: no notes");
        c.set_panel_convo_notes(notes(3));
        h.advance(0);
        press(&h, false, Key::Delete);
        assert_eq!(took(), [2], "scale {s}: in the diff");
        // In the field it edits the text.
        c.set_panel_convo_sel_a(4);
        c.set_panel_convo_sel_b(4);
        h.advance(0);
        press(&h, false, Key::Return);
        assert!(c.get_find_input_focused(), "scale {s}: the field");
        press(&h, false, Key::Delete);
        assert!(took().is_empty(), "scale {s}: in the field");
        press(&h, false, Key::Escape);
        c.set_panel_convo_sel_a(-1);
        c.set_panel_convo_sel_b(-1);
        c.set_panel_convo_selected("".into());
        h.advance(0);
        press(&h, false, Key::Delete);
        assert_eq!(took(), [2], "scale {s}: in the list");
        c.set_panel_convo_sources(false);
        h.advance(0);
        press(&h, false, Key::Delete);
        assert!(took().is_empty(), "scale {s}: a remote tab");
    }
}

// ---- the screen reader ----

/// What a screen reader finds in the window, in the tree Slint gives the system. Slint's own crate is there on the two
/// systems Flare runs on.
#[cfg(any(windows, target_os = "macos"))]
mod spoken {
    use i_slint_core::accessibility::{
        AccessibilityAction, AccessibleStringProperty, accessible_descendents,
    };
    use i_slint_core::item_tree::ItemRc;
    use i_slint_core::items::AccessibleRole;
    use i_slint_core::window::WindowInner;

    use super::*;

    struct Said {
        item: ItemRc,
        role: AccessibleRole,
        label: String,
        selected: bool,
    }

    fn walk(item: &ItemRc, out: &mut Vec<Said>) {
        for child in accessible_descendents(item) {
            // A hidden one hides all in it.
            if !child.is_visible() {
                continue;
            }
            let text = |what| {
                child
                    .accessible_string_property(what)
                    .unwrap_or_default()
                    .to_string()
            };
            let (label, selected) = (
                text(AccessibleStringProperty::Label),
                text(AccessibleStringProperty::ItemSelected) == "true",
            );
            let role = child.accessible_role();
            walk(&child, out);
            out.push(Said {
                item: child,
                role,
                label,
                selected,
            });
        }
    }

    /// All that is said with `word` in it.
    fn with(h: &Harness<AppWindow>, word: &str) -> Vec<Said> {
        h.render();
        let mut all = Vec::new();
        let window = WindowInner::from_pub(h.comp.window());
        walk(&ItemRc::new_root(window.component()), &mut all);
        all.retain(|s| s.label.contains(word));
        all
    }

    fn one(h: &Harness<AppWindow>, word: &str) -> Said {
        let mut all = with(h, word);
        assert_eq!(all.len(), 1, "{word} is said {} times", all.len());
        all.remove(0)
    }

    #[test]
    fn a_file_is_one_row_of_a_list_with_its_words_and_its_mark() {
        for s in SCALES2 {
            let h = open_sources(s, 600.0);
            h.activate();
            let row = |name: &str| ConvoFileRow {
                path: format!("src/{name}").into(),
                name: name.into(),
                added: "+12".into(),
                state: "staged".into(),
                label: format!("{name}, src, 12 added, staged").into(),
                ..ConvoFileRow::default()
            };
            h.comp
                .set_panel_convo_files(model(vec![row("a.rs"), row("b.rs")]));
            let picks = Rc::new(RefCell::new(Vec::<String>::new()));
            {
                let picks = picks.clone();
                h.comp
                    .on_panel_convo_select(move |p| picks.borrow_mut().push(p.to_string()));
            }
            assert_eq!(one(&h, "Changed files").role, AccessibleRole::List);
            // Its name and its counts are not said a second time.
            let b = one(&h, "b.rs");
            assert_eq!(b.role, AccessibleRole::ListItem, "scale {s}");
            assert_eq!(b.label, "b.rs, src, 12 added, staged", "scale {s}");
            assert!(!b.selected, "scale {s}");
            assert!(with(&h, "+12").is_empty(), "scale {s}");
            b.item.accessible_action(&AccessibilityAction::Default);
            assert_eq!(*picks.borrow(), ["src/b.rs"], "scale {s}");
            // The mark: the row is the selected one, and its words are said.
            h.comp.invoke_focus_panel();
            h.advance(0);
            press(&h, false, Key::DownArrow);
            press(&h, false, Key::DownArrow);
            let b = with(&h, "b.rs, src");
            let roles: Vec<_> = b.iter().map(|s| (s.role, s.selected)).collect();
            assert_eq!(b.len(), 2, "scale {s}: {roles:?}");
            assert!(roles.contains(&(AccessibleRole::ListItem, true)));
            assert!(roles.contains(&(AccessibleRole::Text, false)));
        }
    }

    #[test]
    fn a_line_of_a_diff_is_one_row_however_it_wraps_and_a_note_is_one_too() {
        for s in SCALES2 {
            let h = open_sources(s, 600.0);
            h.activate();
            let lines = [
                row(RowKind::Header, 0, 0, "Lines 4 to 5"),
                row(RowKind::Added, 0, 4, "x".repeat(150)),
                row(RowKind::Removed, 5, 0, "gone"),
            ];
            show_lines(&h, &lines, true);
            assert!(h.comp.get_panel_convo_rows().row_count() > 4, "it wraps");
            h.comp.set_panel_convo_selected_label("src/a.rs".into());
            assert_eq!(one(&h, "Changes in src/a.rs").role, AccessibleRole::List);
            let long = one(&h, "xxxx");
            assert_eq!(long.role, AccessibleRole::ListItem, "scale {s}");
            assert_eq!(long.label, format!("line 4, added, {}", "x".repeat(150)));
            assert_eq!(one(&h, "gone").label, "line 5, removed, gone");
            let downs = Rc::new(RefCell::new(Vec::<i32>::new()));
            {
                let downs = downs.clone();
                h.comp
                    .on_panel_convo_line_down(move |line, _| downs.borrow_mut().push(line));
            }
            one(&h, "gone")
                .item
                .accessible_action(&AccessibilityAction::Default);
            one(&h, "Lines 4 to 5")
                .item
                .accessible_action(&AccessibilityAction::Default);
            assert_eq!(*downs.borrow(), [2], "scale {s}: a header is no line");
            h.comp.set_panel_convo_sel_a(1);
            h.comp.set_panel_convo_sel_b(1);
            h.advance(0);
            assert!(one(&h, "xxxx").selected && !one(&h, "gone").selected);
            // Where the keys are is said as it moves, and only while the panel has them.
            h.comp.set_panel_convo_line_said("line 4 is where".into());
            assert!(with(&h, "is where").is_empty(), "scale {s}");
            h.comp.invoke_focus_panel();
            h.advance(0);
            assert_eq!(one(&h, "is where").role, AccessibleRole::Text);
            // A note: its words, its file and its lines in one row, and its button in it.
            h.comp.set_panel_convo_notes(notes(1));
            h.advance(0);
            let note = one(&h, "note 0 with");
            assert_eq!(note.role, AccessibleRole::ListItem, "scale {s}");
            assert!(note.label.ends_with(", lines 4 to 9 of the edit"));
            assert_eq!(one(&h, "Remove note").role, AccessibleRole::Button);
        }
    }

    #[test]
    fn a_source_says_whether_it_is_the_one_on_show() {
        let h = open_sources(1.0, 600.0);
        h.comp.set_panel_convo_source(1);
        for (label, on) in [
            ("Show changes of this session", "false"),
            ("Show changes not committed", "true"),
            ("Show changes of this branch", "false"),
        ] {
            let checked = one(&h, label)
                .item
                .accessible_string_property(AccessibleStringProperty::Checked);
            assert_eq!(checked.unwrap_or_default().as_str(), on, "{label}");
        }
    }
}

// ---- nothing runs ----

#[test]
fn the_conversation_view_has_no_animation_and_no_timer() {
    let src = include_str!("../../ui/convo.slint");
    assert!(!src.contains("animate"), "an idle panel runs nothing");
    assert!(!src.contains("Timer"));
}

#[test]
fn a_closed_panel_holds_no_conversation_rows_after_the_controller_lets_go() {
    let h = window(1.0);
    open_changes(&h, 50, "C:\\p\\file0.rs", 500);
    h.comp.set_panel_convo_files(ModelRc::default());
    h.comp.set_panel_convo_rows(ModelRc::default());
    h.advance(0);
    assert_eq!(h.comp.get_panel_convo_list_built(), 0);
    assert_eq!(h.comp.get_panel_convo_diff_built(), 0);
}
