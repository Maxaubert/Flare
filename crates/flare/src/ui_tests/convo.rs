//! The conversation panel (Surfaces stage 6), headless: the Changes list and diff, drawn from rows set directly on the
//! window as the controller sets them. What is held: only the rows in view are built (a diff of 100 000 rows, a list of
//! 5 000 files), the keys scroll, the added and removed rows wear the theme's inks, and the clicks call back. Every
//! check runs at 100% and 225%.

use std::cell::RefCell;
use std::rc::Rc;

use flare_convo::view::{DiffRow, RowKind, row};
use slint::platform::Key;
use slint::{Global, ModelRc, VecModel};

use crate::appctl::AppCtl;
use crate::convo_ctl::diff_rows;
use crate::ui_harness::{Frame, Harness};
use crate::{AppWindow, ConvoDiffRow, ConvoFileRow, ConvoInk, Theme};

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
