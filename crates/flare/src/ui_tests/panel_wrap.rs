//! Wrapping in the text preview (Surfaces, 2026-10-22), headless: the view reports the columns that fit, the controller
//! wraps to them (rows and line numbers handed over as the glue does), a long line takes several rows, the gutter
//! shows a number on a line's first row only, the rows stay virtual and the wrap button calls back. At 100% and 225%.
//! And the coloured rows of a code file: the pieces stand where the plain text would, and only the ones in view are made.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Instant;

use slint::{Color, Global, Model, ModelRc, ModelTracker, SharedString, VecModel};

use crate::appctl::AppCtl;
use crate::panel_ctl::wrap_lines;
use crate::ui_harness::{Frame, Harness};
use crate::{AppWindow, CodeInk, CodeRun};

const SCALES2: [f32; 2] = [1.0, 2.25];
const W: u32 = 1000;
const H: u32 = 640;

fn window(scale: f32) -> Harness<AppWindow> {
    let h = Harness::new(scale, W, H, || AppWindow::new().expect("the window builds"));
    AppCtl::push_panel_limits(&h.comp);
    h.advance(0);
    h
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(v)))
}

/// Shows `lines` the way the glue does with wrapping on: wrapped to the columns the view reports.
fn show_wrapped(h: &Harness<AppWindow>, lines: &[SharedString]) -> (usize, usize) {
    h.comp.set_panel_open(true);
    h.comp.set_panel_kind(2);
    h.comp.set_panel_number_count(lines.len() as i32);
    h.advance(0);
    let cols = h.comp.get_panel_wrap_cols() as usize;
    let (rows, nums) = wrap_lines(lines, cols, &|| false);
    let n = rows.len();
    h.comp.set_panel_lines(model(rows));
    h.comp.set_panel_line_nums(model(nums));
    h.comp.set_panel_wrapped(true);
    h.advance(0);
    (cols, n)
}

fn long_line() -> SharedString {
    // 500 characters with spaces, so it breaks between words.
    "word ".repeat(100).trim_end().into()
}

#[test]
fn the_view_reports_the_columns_that_fit_beside_the_gutter() {
    for s in SCALES2 {
        let h = window(s);
        h.comp.set_panel_open(true);
        h.comp.set_panel_kind(2);
        h.advance(0);
        let cols = h.comp.get_panel_wrap_cols();
        assert!(
            cols >= 20,
            "scale {s}: a 1000 css px window holds {cols} columns in its slot"
        );
        // A wider share holds more columns; the gutter takes its part.
        h.comp.set_panel_share(0.6);
        h.advance(0);
        assert!(
            h.comp.get_panel_wrap_cols() > cols,
            "scale {s}: wider, more columns"
        );
        // The gutter widens with the line count, so fewer columns fit beside it.
        let wide = h.comp.get_panel_wrap_cols();
        h.comp.set_panel_number_count(200_000);
        h.advance(0);
        assert!(
            h.comp.get_panel_wrap_cols() < wide,
            "scale {s}: a wider gutter leaves fewer columns"
        );
    }
}

#[test]
fn a_500_character_line_wraps_into_several_rows_and_none_is_wider_than_the_columns() {
    for s in SCALES2 {
        let h = window(s);
        let lines = vec![
            SharedString::from("first"),
            long_line(),
            SharedString::from("last"),
        ];
        let (cols, n) = show_wrapped(&h, &lines);
        let per_line = 500usize.div_ceil(cols);
        assert!(
            n >= 1 + per_line.saturating_sub(1) + 2,
            "scale {s}: {n} rows at {cols} columns"
        );
        assert!(
            n > 3,
            "scale {s}: the long line took more than one row ({n})"
        );
        // The view counts rows, not lines.
        let rows = h.comp.get_panel_lines();
        let (want, _) = wrap_lines(&lines, cols, &|| false);
        assert_eq!(slint::Model::row_count(&rows), want.len());
        assert!(
            want.iter().all(|r| r.chars().count() <= cols),
            "scale {s}: every row fits the columns"
        );
        // The rows are drawn: the long line's continuation shows ink on the third visual row.
        let f = h.render();
        let k = s;
        let row_h = (18.0 * k).round() as u32;
        let y0 = ((h.comp.get_panel_body_y()) * k).round() as u32;
        let x0 = ((h.comp.get_panel_body_x() + h.comp.get_panel_gutter_w()) * k).round() as u32;
        let x1 = ((h.comp.get_panel_body_x() + h.comp.get_panel_body_w()) * k).round() as u32;
        for i in 0..4u32 {
            let ink = f.count_where(x0, y0 + i * row_h, x1, y0 + (i + 1) * row_h, |p| {
                p[0] > 90 && p[1] > 90 && p[2] > 90
            });
            assert!(ink > 8, "scale {s}: visual row {i} shows text ({ink})");
        }
    }
}

#[test]
fn nothing_is_drawn_past_the_right_edge_of_the_slot_when_wrapped() {
    for s in SCALES2 {
        let h = window(s);
        let lines = vec![long_line(); 6];
        show_wrapped(&h, &lines);
        let f = h.render();
        // The slot ends at the window's right edge; the strip between the last column and the thumb is clear.
        let right = ((h.comp.get_panel_body_x() + h.comp.get_panel_body_w()) * s).round() as u32;
        let y0 = (h.comp.get_panel_body_y() * s).round() as u32;
        let strip = f.count_where(
            right.saturating_sub((8.0 * s) as u32),
            y0,
            right.saturating_sub((4.0 * s) as u32),
            y0 + (6.0 * 18.0 * s) as u32,
            |p| p[0] > 120 && p[1] > 120 && p[2] > 120,
        );
        assert_eq!(strip, 0, "scale {s}: text ends before the right margin");
    }
}

#[test]
fn a_long_cjk_line_wraps_by_display_width_and_draws_nothing_past_the_right_edge() {
    for s in SCALES2 {
        let h = window(s);
        // 300 wide characters: 600 columns, which one character per column would pack into rows twice too wide.
        let line: SharedString = "\u{65e5}\u{672c}\u{8a9e}".repeat(100).into();
        let lines = vec![line; 4];
        let (cols, n) = show_wrapped(&h, &lines);
        let (rows, _) = wrap_lines(&lines, cols, &|| false);
        assert_eq!(rows.len(), n);
        assert!(
            rows.iter().all(|r| r.chars().count() * 2 <= cols),
            "scale {s}: every row is at most {cols} columns wide"
        );
        let f = h.render();
        let y0 = (h.comp.get_panel_body_y() * s).round() as u32;
        let x0 = ((h.comp.get_panel_body_x() + h.comp.get_panel_gutter_w()) * s).round() as u32;
        let right = ((h.comp.get_panel_body_x() + h.comp.get_panel_body_w()) * s).round() as u32;
        let ink = f.count_where(x0, y0, right, y0 + (18.0 * s) as u32, |p| {
            p[0] > 90 && p[1] > 90 && p[2] > 90
        });
        assert!(ink > 20, "scale {s}: the first row is drawn ({ink})");
        let strip = f.count_where(
            right.saturating_sub((6.0 * s) as u32),
            y0,
            right.saturating_sub((4.0 * s) as u32),
            y0 + (6.0 * 18.0 * s) as u32,
            |p| p[0] > 120 && p[1] > 120 && p[2] > 120,
        );
        assert_eq!(strip, 0, "scale {s}: no wide glyph runs to the edge");
    }
}

#[test]
fn the_gutter_shows_a_number_on_the_first_row_of_a_line_only() {
    for s in SCALES2 {
        let h = window(s);
        h.comp.set_panel_open(true);
        h.comp.set_panel_kind(2);
        // Rows: line 1 (one row), line 2 (three rows), line 3 (one row).
        let rows: Vec<SharedString> = ["one", "two a", "two b", "two c", "three"]
            .iter()
            .map(|r| SharedString::from(*r))
            .collect();
        h.comp.set_panel_lines(model(rows));
        h.comp.set_panel_line_nums(model(vec![1, 2, 0, 0, 3]));
        h.comp.set_panel_wrapped(true);
        h.comp.set_panel_number_count(3);
        h.advance(0);
        let f = h.render();
        let row_h = (18.0 * s).round() as u32;
        let y0 = (h.comp.get_panel_body_y() * s).round() as u32;
        let x0 = (h.comp.get_panel_body_x() * s).round() as u32;
        let x1 = x0 + ((h.comp.get_panel_gutter_w() - 10.0) * s).round() as u32;
        let ink: Vec<usize> = (0..5u32)
            .map(|i| {
                f.count_where(x0, y0 + i * row_h, x1, y0 + (i + 1) * row_h, |p| {
                    p[0] > 60 && p[1] > 60 && p[2] > 60
                })
            })
            .collect();
        assert!(
            ink[0] > 3 && ink[1] > 3 && ink[4] > 3,
            "scale {s}: numbered rows show a number {ink:?}"
        );
        assert_eq!(
            ink[2], 0,
            "scale {s}: a continuation row shows none {ink:?}"
        );
        assert_eq!(
            ink[3], 0,
            "scale {s}: a continuation row shows none {ink:?}"
        );
    }
}

#[test]
fn unwrapped_rows_keep_counting_their_own_lines() {
    let h = window(1.0);
    h.comp.set_panel_open(true);
    h.comp.set_panel_kind(2);
    let rows: Vec<SharedString> = ["a", "b", "c"]
        .iter()
        .map(|r| SharedString::from(*r))
        .collect();
    h.comp.set_panel_lines(model(rows));
    h.comp.set_panel_line_nums(model(Vec::<i32>::new()));
    h.comp.set_panel_wrapped(false);
    h.advance(0);
    let f = h.render();
    let y0 = h.comp.get_panel_body_y() as u32;
    let x0 = h.comp.get_panel_body_x() as u32;
    let x1 = x0 + (h.comp.get_panel_gutter_w() - 10.0) as u32;
    for i in 0..3u32 {
        let ink = f.count_where(x0, y0 + i * 18, x1, y0 + (i + 1) * 18, |p| {
            p[0] > 60 && p[1] > 60 && p[2] > 60
        });
        assert!(ink > 3, "row {i} is numbered");
    }
}

#[test]
fn a_wrapped_view_has_no_horizontal_scroll_and_an_unwrapped_one_has() {
    let h = window(1.0);
    h.comp.set_panel_open(true);
    h.comp.set_panel_kind(2);
    h.comp.set_panel_max_cols(400);
    h.comp.set_panel_lines(model(vec![long_line()]));
    h.comp.set_panel_wrapped(false);
    h.advance(0);
    // Unwrapped: the Right key scrolls the line sideways (the scroll shows in the first visible column).
    let before = h.render();
    h.comp.invoke_focus_panel();
    h.advance(0);
    h.activate();
    h.key_text(&String::from(char::from(slint::platform::Key::RightArrow)));
    h.advance(0);
    let after = h.render();
    let (x0, y0) = (
        h.comp.get_panel_body_x() as u32,
        h.comp.get_panel_body_y() as u32,
    );
    let same = (0..20u32).all(|i| before.px(x0 + 60 + i, y0 + 9) == after.px(x0 + 60 + i, y0 + 9));
    assert!(!same, "an unwrapped line scrolls sideways");
    // Wrapped: the same key moves nothing.
    h.comp
        .set_panel_lines(model(vec![SharedString::from("short")]));
    h.comp.set_panel_wrapped(true);
    h.advance(0);
    let a = h.render();
    h.key_text(&String::from(char::from(slint::platform::Key::RightArrow)));
    h.advance(0);
    let b = h.render();
    let same = (0..200u32).all(|i| a.px(x0 + 40 + i, y0 + 9) == b.px(x0 + 40 + i, y0 + 9));
    assert!(same, "a wrapped view does not scroll sideways");
}

#[test]
fn wrapped_rows_stay_virtual_only_the_ones_in_view_are_built() {
    // 60 000 lines of five rows each: 300 000 rows. The window, not the file, decides how much is built; the proof is
    // time, as for the unwrapped file (building every row would not finish).
    for s in SCALES2 {
        let h = window(s);
        let mut rows = Vec::with_capacity(300_000);
        let mut nums = Vec::with_capacity(300_000);
        for i in 0..60_000i32 {
            for k in 0..5 {
                rows.push(SharedString::from(format!("row {k} of line {i}")));
                nums.push(if k == 0 { i + 1 } else { 0 });
            }
        }
        h.comp.set_panel_open(true);
        h.comp.set_panel_kind(2);
        h.comp.set_panel_number_count(60_000);
        h.comp.set_panel_lines(model(rows));
        h.comp.set_panel_line_nums(model(nums));
        h.comp.set_panel_wrapped(true);
        let t = Instant::now();
        h.advance(0);
        let f = h.render();
        assert!(t.elapsed().as_secs() < 20, "scale {s}: {:?}", t.elapsed());
        let ink = f.count_where(
            (h.comp.get_panel_body_x() * s) as u32,
            (h.comp.get_panel_body_y() * s) as u32,
            W * 2,
            H * 3,
            |p| p[0] > 90 && p[1] > 90 && p[2] > 90,
        );
        assert!(ink > 100, "scale {s}: the first rows are drawn ({ink})");
    }
}

#[test]
fn the_wrap_button_is_on_a_text_files_header_only_and_calls_back() {
    for s in SCALES2 {
        let h = window(s);
        let pressed = Rc::new(Cell::new(0u32));
        {
            let pressed = pressed.clone();
            h.comp
                .on_panel_wrap_toggled(move || pressed.set(pressed.get() + 1));
        }
        h.comp.set_panel_open(true);
        h.comp.set_panel_kind(2);
        h.comp.set_panel_lines(model(vec![SharedString::from("x")]));
        h.advance(0);
        let (x, y, w) = (
            h.comp.get_panel_wrap_button_x(),
            h.comp.get_panel_wrap_button_y(),
            h.comp.get_panel_wrap_button_w(),
        );
        assert!(w > 0.0, "scale {s}");
        // Inside the header, left of the close button.
        // The close button is 20 px wide, 8 px in from the slot's right edge.
        let close = h.comp.get_panel_slot_x() + h.comp.get_panel_visible_w() - 28.0;
        assert!(
            x + w <= close + 0.5,
            "scale {s}: left of the close button ({x}+{w} vs {close})"
        );
        assert!(
            y >= h.comp.get_panel_slot_top() - 0.5
                && y < h.comp.get_panel_slot_top() + h.comp.get_panel_header_h()
        );
        h.click(x + w / 2.0, y + w / 2.0);
        assert_eq!(
            pressed.get(),
            1,
            "scale {s}: a click on the button calls back once"
        );
        // A picture's header has no such button: the click lands on nothing that toggles.
        h.comp.set_panel_kind(1);
        h.advance(0);
        h.click(x + w / 2.0, y + w / 2.0);
        assert_eq!(pressed.get(), 1, "scale {s}: only a text file wraps");
    }
}

// ---- code in colours ----

/// Shows `lines` unwrapped, with these pieces for each row (none: the plain text).
fn show_code(h: &Harness<AppWindow>, lines: &[&str], code: ModelRc<ModelRc<CodeRun>>) {
    h.comp.set_panel_open(true);
    h.comp.set_panel_kind(2);
    h.comp.set_panel_lines(model(
        lines.iter().map(|l| SharedString::from(*l)).collect(),
    ));
    h.comp.set_panel_max_cols(200);
    h.comp.set_panel_code_rows(code);
    h.advance(0);
}

fn run(col: i32, text: &str, ink: i32) -> CodeRun {
    CodeRun {
        col,
        text: text.into(),
        ink,
    }
}

/// The pixels of row `n` right of the gutter that `ink` takes, as the box they fill, and how many they are.
fn row_ink(
    h: &Harness<AppWindow>,
    f: &Frame,
    n: u32,
    ink: impl Fn([u8; 4]) -> bool,
) -> (Option<(u32, u32)>, usize) {
    let s = h.scale();
    let row_h = h.comp.get_panel_text_row_h() * s;
    let y0 = h.comp.get_panel_body_y() * s + n as f32 * row_h;
    let x0 = (h.comp.get_panel_body_x() + h.comp.get_panel_gutter_w() - 2.0) * s;
    let x1 = (h.comp.get_panel_body_x() + h.comp.get_panel_body_w() - 8.0) * s;
    let (y0, y1) = (y0.round() as u32, (y0 + row_h).round() as u32);
    let mut span: Option<(u32, u32)> = None;
    let mut count = 0;
    for x in x0.round() as u32..x1 as u32 {
        for y in y0..y1 {
            if ink(f.px(x, y)) {
                count += 1;
                span = Some(span.map_or((x, x), |(from, _)| (from, x)));
            }
        }
    }
    (span, count)
}

#[test]
fn a_coloured_row_draws_its_inks_and_no_plain_text_under_them() {
    for s in SCALES2 {
        let h = window(s);
        let ink = CodeInk::get(&h.comp);
        ink.set_keyword(Color::from_rgb_u8(255, 0, 0));
        ink.set_string(Color::from_rgb_u8(0, 0, 255));
        let runs = model(vec![
            model(vec![run(0, "let ", 1), run(4, "'text'", 2)]),
            ModelRc::default(),
        ]);
        show_code(&h, &["let 'text'", "let 'text'"], runs);
        let f = h.render();
        let red = |p: [u8; 4]| p[0] > 120 && p[1] < 60 && p[2] < 60;
        let blue = |p: [u8; 4]| p[2] > 120 && p[0] < 60 && p[1] < 60;
        // The plain ink is a light grey: every channel is high.
        let grey = |p: [u8; 4]| p[0] > 90 && p[1] > 90 && p[2] > 90;
        assert!(row_ink(&h, &f, 0, red).1 > 5, "scale {s}: the keyword");
        assert!(row_ink(&h, &f, 0, blue).1 > 5, "scale {s}: the string");
        assert_eq!(row_ink(&h, &f, 0, grey).1, 0, "scale {s}: no text under it");
        // A row with no pieces draws its plain text.
        assert!(row_ink(&h, &f, 1, grey).1 > 5, "scale {s}: the plain row");
        assert_eq!(row_ink(&h, &f, 1, red).1, 0, "scale {s}");
        // The colours go: the row is its plain text again.
        h.comp.set_panel_code_rows(ModelRc::default());
        h.advance(0);
        let f = h.render();
        assert!(row_ink(&h, &f, 0, grey).1 > 5, "scale {s}: plain again");
    }
}

#[test]
fn a_piece_far_into_a_row_stands_where_the_plain_text_has_it() {
    // A column is a fraction of a pixel wide: a step rounded to whole pixels would put the last piece characters away.
    for s in SCALES2 {
        let h = window(s);
        h.comp.set_panel_share(0.6);
        h.advance(0);
        let line = "x".repeat(50);
        let pieces: Vec<CodeRun> = (0..50).map(|i| run(i, "x", 0)).collect();
        let runs = model(vec![ModelRc::default(), model(pieces)]);
        show_code(&h, &[line.as_str(), line.as_str()], runs);
        let f = h.render();
        let ink = |p: [u8; 4]| p[0] > 90 && p[1] > 90 && p[2] > 90;
        let (plain, _) = row_ink(&h, &f, 0, ink);
        let (coloured, _) = row_ink(&h, &f, 1, ink);
        let (plain, coloured) = (plain.expect("plain ink"), coloured.expect("coloured ink"));
        let right = (h.comp.get_panel_body_x() + h.comp.get_panel_body_w() - 24.0) * s;
        assert!((plain.1 as f32) < right, "scale {s}: the row ends in view");
        assert!(
            plain.0.abs_diff(coloured.0) <= 2 && plain.1.abs_diff(coloured.1) <= 2,
            "scale {s}: plain {plain:?}, coloured {coloured:?}"
        );
    }
}

/// Coloured rows that count how often each one is asked for.
struct Asked {
    rows: usize,
    seen: Rc<RefCell<BTreeMap<usize, usize>>>,
}

impl Model for Asked {
    type Data = ModelRc<CodeRun>;

    fn row_count(&self) -> usize {
        self.rows
    }

    fn row_data(&self, row: usize) -> Option<Self::Data> {
        *self.seen.borrow_mut().entry(row).or_default() += 1;
        (row < self.rows).then(|| model(vec![run(0, "let", 1), run(3, " x", 0)]))
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &()
    }
}

#[test]
fn coloured_rows_stay_virtual() {
    for s in SCALES2 {
        let h = window(s);
        let seen = Rc::new(RefCell::new(BTreeMap::new()));
        let code = ModelRc::new(Asked {
            rows: 10_000,
            seen: seen.clone(),
        });
        show_code(&h, &vec!["let x"; 10_000], code);
        h.render();
        let in_view = (H as f32 / 18.0) as usize + 4;
        let last = |seen: &BTreeMap<usize, usize>| seen.keys().next_back().copied().unwrap_or(0);
        assert!(!seen.borrow().is_empty(), "scale {s}: rows are coloured");
        assert!(
            last(&seen.borrow()) < in_view,
            "scale {s}: {:?}",
            seen.borrow()
        );
        // Far down: the rows there and no row between.
        seen.borrow_mut().clear();
        h.comp.invoke_panel_scroll_to_row(8_000);
        h.advance(0);
        let f = h.render();
        assert_eq!(h.comp.get_panel_first_line(), 8_000, "scale {s}");
        let made: Vec<usize> = seen.borrow().keys().copied().collect();
        assert!(made.len() <= in_view, "scale {s}: {made:?}");
        assert!(
            made.iter().all(|r| (8_000..8_000 + in_view).contains(r)),
            "scale {s}: {made:?}"
        );
        // Every row of the view is drawn, whichever element it landed on.
        let any = |p: [u8; 4]| !Frame::near(p, f.px(f.w - (40.0 * s) as u32, f.h - 4), 40);
        for n in [0, 1, 7, 20] {
            assert!(row_ink(&h, &f, n, any).1 > 5, "scale {s}: row {n}");
        }
    }
}
