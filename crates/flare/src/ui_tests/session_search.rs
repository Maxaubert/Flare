//! The session search sheet (`ui/session_search.slint`), headless at 100 and 225 percent: its field has the keys from the
//! moment it opens, what a key, a click and a press outside report, how a row draws its marked words and its reason, and
//! that nothing leaves the box in a small window. A row is two lines of 44 px, with the computer's label at its right. The rows are made up here; the state behind them has its own tests.

use std::rc::Rc;

use slint::platform::Key;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{AppWindow, SessionPart, SessionSearchPreview, SessionSearchRow};

const SCALES2: [f32; 2] = [1.0, 2.25];
/// `Theme.side-flat`, the box's ground.
const GROUND: [u8; 4] = [0x1f, 0x1f, 0x1e, 255];

fn parts(list: &[(&str, bool)]) -> ModelRc<SessionPart> {
    ModelRc::new(VecModel::from(
        list.iter()
            .map(|(t, hit)| SessionPart {
                text: (*t).into(),
                hit: *hit,
            })
            .collect::<Vec<_>>(),
    ))
}

const ROW: f32 = 44.0;
const HEAD: f32 = 54.0;
/// The padding above and under the list.
const PAD: f32 = 6.0;

/// A row with an empty title and time, so that only what a test fills in draws.
fn bare(line: &[(&str, bool)]) -> SessionSearchRow {
    SessionSearchRow {
        title: parts(&[]),
        name: "".into(),
        when: "".into(),
        line: parts(line),
        agent: "Claude".into(),
        folder: "C:\\work\\app".into(),
        kind: 1,
        ..SessionSearchRow::default()
    }
}

fn row(n: usize) -> SessionSearchRow {
    SessionSearchRow {
        title: parts(&[("Session ", false), (n.to_string().as_str(), true)]),
        name: format!("Session {n}").as_str().into(),
        when: "3 h ago".into(),
        place: "app".into(),
        ..bare(&[("the ", false), ("login", true), (" page", false)])
    }
}

fn sized(scale: f32, w: u32, h: u32) -> Harness<SessionSearchPreview> {
    let h = Harness::new(scale, w, h, || SessionSearchPreview::new().unwrap());
    h.activate();
    h.comp.set_open(true);
    settle(&h);
    h
}

fn settle<C: ComponentHandle>(h: &Harness<C>) {
    h.advance(16);
    h.render();
    // The box comes in over 140 ms.
    h.advance(300);
}

/// The open sheet in a usual window with these rows, none picked.
fn sheet(scale: f32, rows: Vec<SessionSearchRow>) -> Harness<SessionSearchPreview> {
    let h = sized(scale, 1000, 640);
    h.comp.set_rows(ModelRc::new(VecModel::from(rows)));
    settle(&h);
    h
}

fn key(h: &Harness<SessionSearchPreview>, k: Key) {
    h.key_text(&char::from(k).to_string());
    h.advance(16);
}

fn ink(p: [u8; 4]) -> bool {
    !Frame::near(p, GROUND, 24)
}

/// The device pixels of a part of row 0: `from` and `to` are css px across the box, `top` and `bottom` down the row.
fn part_of(
    h: &Harness<SessionSearchPreview>,
    from: f32,
    to: f32,
    top: f32,
    bottom: f32,
) -> (u32, u32, u32, u32) {
    let (x, y) = (h.comp.get_box_x(), h.comp.get_list_y());
    (
        h.phys(x + from),
        h.phys(y + top),
        h.phys(x + to),
        h.phys(y + bottom),
    )
}

/// The ink of one of row 0's two lines after the agent's icon: its first and last column.
fn line_ink(h: &Harness<SessionSearchPreview>, line: usize) -> Option<(u32, u32)> {
    let (top, bottom) = [(5.0, 22.0), (23.0, 39.0)][line];
    let (x0, y0, x1, y1) = part_of(h, 46.0, h.comp.get_box_w() - 4.0, top, bottom);
    h.render()
        .bbox_where(x0, y0, x1, y1, ink)
        .map(|(a, _, b, _)| (a, b))
}

fn count(
    h: &Harness<SessionSearchPreview>,
    (x0, y0, x1, y1): (u32, u32, u32, u32),
    f: impl Fn([u8; 4]) -> bool,
) -> usize {
    h.render().count_where(x0, y0, x1, y1, f)
}

#[test]
fn the_sheet_opens_with_the_field_holding_the_keys() {
    for s in SCALES2 {
        let h = Harness::new(s, 1000, 640, || SessionSearchPreview::new().unwrap());
        h.activate();
        h.advance(16);
        assert!(!h.comp.get_field_focused(), "{s}: not while it is closed");
        h.comp.set_open(true);
        settle(&h);
        assert!(h.comp.get_field_focused(), "{s}");
        // 640 px wide and in the middle; with no rows it is the field alone, where a full list would start.
        let (x, y) = (h.comp.get_box_x(), h.comp.get_box_y());
        let (w, tall) = (h.comp.get_box_w(), h.comp.get_box_h());
        assert!((w - 640.0).abs() < 1.0 && (x - 180.0).abs() < 1.0, "{s}");
        assert!((y - 83.0).abs() < 1.0, "{s}: 13 percent down, {y}");
        assert!((tall - HEAD).abs() < 1.5, "{s}: {tall}");
        // The box grows down with its rows and the field stays where it is.
        h.comp.set_note("Searching...".into());
        h.comp
            .set_rows(ModelRc::new(VecModel::from(vec![row(1), row(2)])));
        settle(&h);
        assert_eq!(h.comp.get_box_y(), y, "{s}");
        let tall = h.comp.get_box_h();
        let want = HEAD + 2.0 * PAD + 2.0 * ROW + 33.0;
        assert!((tall - want).abs() < 1.5, "{s}: {tall} and {want}");
        // The heading over them has its own room.
        h.comp.set_heading("Latest".into());
        settle(&h);
        assert!((h.comp.get_box_h() - tall - 26.0).abs() < 0.5, "{s}");
    }
}

#[test]
fn typing_reports_each_edit() {
    for s in SCALES2 {
        let h = sheet(s, (0..20).map(row).collect());
        h.comp.set_at(19);
        settle(&h);
        assert!(h.comp.get_scrolled() < 0.0, "{s}: the list is scrolled");
        h.key_text("ab");
        h.advance(16);
        assert_eq!(h.comp.get_edits().as_str(), "a,ab,", "{s}");
        assert_eq!(h.comp.get_query().as_str(), "ab", "{s}");
        assert_eq!(
            h.comp.get_scrolled(),
            0.0,
            "{s}: new words start at the top"
        );
    }
}

#[test]
fn up_down_enter_and_escape_call_back() {
    for s in SCALES2 {
        let h = sheet(s, vec![row(1), row(2)]);
        key(&h, Key::DownArrow);
        key(&h, Key::DownArrow);
        key(&h, Key::UpArrow);
        assert_eq!(h.comp.get_steps().as_str(), "down,down,up,", "{s}");
        // With a modifier it is the field's own key.
        h.key_with(true, false, &char::from(Key::DownArrow).to_string());
        assert_eq!(h.comp.get_steps().as_str(), "down,down,up,", "{s}");
        assert_eq!(h.comp.get_accepts(), 0, "{s}");
        key(&h, Key::Return);
        assert_eq!(h.comp.get_accepts(), 1, "{s}");
        // Tab goes nowhere: the field keeps the keys.
        key(&h, Key::Tab);
        key(&h, Key::Backtab);
        assert!(h.comp.get_field_focused(), "{s}: Tab stays inside");
        assert_eq!(h.comp.get_closes(), 0, "{s}");
        key(&h, Key::Escape);
        assert_eq!(h.comp.get_closes(), 1, "{s}");
        assert_eq!(h.comp.get_edits().as_str(), "", "{s}: nothing was typed");
    }
}

#[test]
fn a_click_on_a_row_picks_it_and_a_press_outside_closes() {
    for s in SCALES2 {
        let h = sheet(s, vec![row(1), row(2), row(3)]);
        let (x, y) = (h.comp.get_box_x(), h.comp.get_box_y());
        let (w, tall) = (h.comp.get_box_w(), h.comp.get_box_h());
        h.click(x + w / 2.0, h.comp.get_list_y() + 1.5 * ROW);
        h.advance(500);
        assert_eq!(h.comp.get_picked(), 1, "{s}: the second row");
        assert!(h.comp.get_field_focused(), "{s}: the field keeps the keys");
        // Beside the field, inside the box: nothing.
        h.click(x + w / 2.0, y + 6.0);
        h.advance(500);
        assert_eq!(h.comp.get_closes(), 0, "{s}: a press inside keeps it");
        h.click(x + w / 2.0, y + tall + 12.0);
        h.advance(500);
        assert_eq!(h.comp.get_closes(), 1, "{s}: a press outside closes it");
        assert_eq!(h.comp.get_behind_clicks(), 0, "{s}: nothing behind it");
    }
}

#[test]
fn the_marked_words_are_bold_and_the_spaces_beside_them_keep_their_width() {
    let width = |s: f32, line: &[(&str, bool)]| {
        let h = sheet(s, vec![bare(line)]);
        let (a, b) = line_ink(&h, 1).expect("the line is drawn");
        (b + 1 - a) as f32 / s
    };
    // The full text ink, which no plain word of the line has.
    let bright = |s: f32, line: &[(&str, bool)]| {
        let h = sheet(s, vec![bare(line)]);
        let at = part_of(&h, 50.0, 624.0, 23.0, 39.0);
        count(&h, at, |p| p[0] > 155 && p[1] > 152 && p[2] > 145)
    };
    for s in SCALES2 {
        assert!(
            bright(s, &[("an ", false), ("illumination", true)]) > 0,
            "{s}"
        );
        assert_eq!(bright(s, &[("an illumination", false)]), 0, "{s}");
        // Bold letters are wider.
        let words = "mammoth hummingbird mammoth hummingbird";
        let (plain, bold) = (width(s, &[(words, false)]), width(s, &[(words, true)]));
        assert!(bold > plain + 2.0, "{s}: {bold} and {plain}");
        // A space at the edge of a piece counts: without the two spaces the line would be 6 px shorter.
        let whole = width(s, &[("alpha il gamma", false)]);
        let split = width(s, &[("alpha ", false), ("il", true), (" gamma", false)]);
        assert!(split >= whole - 1.0, "{s}: {split} and {whole}");
        assert!(split <= whole + 6.0, "{s}: {split} and {whole}");
    }
}

#[test]
fn a_row_that_cannot_open_shows_its_reason() {
    // The warning ink is warm; the folder and the words are grey.
    let warm = |p: [u8; 4]| i32::from(p[0]) > i32::from(p[2]) + 50;
    for s in SCALES2 {
        let line = [("some words that go on for a while in this line", false)];
        let mut r = bare(&line);
        r.place = "app".into();
        r.open = true;
        let h = sheet(s, vec![r.clone()]);
        let whole = part_of(&h, 50.0, 624.0, 23.0, 39.0);
        assert_eq!(count(&h, whole, warm), 0, "{s}: the folder and the words");
        let (_, end) = line_ink(&h, 1).expect("the line is drawn");
        // The reason stands in place of all of it.
        r.why = "Its folder is gone.".into();
        h.comp.set_rows(ModelRc::new(VecModel::from(vec![r])));
        settle(&h);
        assert!(count(&h, whole, warm) > 0, "{s}: the reason");
        assert!(line_ink(&h, 1).expect("the reason").1 < end, "{s}: alone");
    }
}

/// "Working" is in the accent and "Open now" in the text ink, in place of the time.
#[test]
fn a_row_says_what_its_session_does_now() {
    let warm = |p: [u8; 4]| i32::from(p[0]) > i32::from(p[2]) + 50;
    for s in SCALES2 {
        let with = |f: fn(&mut SessionSearchRow)| {
            let mut r = bare(&[]);
            r.when = "3 h ago".into();
            f(&mut r);
            let h = sheet(s, vec![r]);
            let at = part_of(&h, 50.0, 400.0, 23.0, 39.0);
            (count(&h, at, warm), line_ink(&h, 1).expect("a word"))
        };
        let (time, open, works) = (
            with(|_| {}),
            with(|r| r.open = true),
            with(|r| (r.open, r.working) = (true, true)),
        );
        assert_eq!((time.0, open.0), (0, 0), "{s}");
        assert!(works.0 > 0, "{s}: Working is in the accent");
        assert_ne!(time.1, open.1, "{s}");
    }
}

/// With linked computers each row ends in a label at one place; with none the words have that room.
#[test]
fn the_computers_label_is_at_the_right_and_only_with_linked_ones() {
    for s in SCALES2 {
        let long = "a very long title that goes on and on ".repeat(8);
        let mut r = bare(&[]);
        r.title = parts(&[(&long, false)]);
        let h = sheet(s, vec![r.clone()]);
        let label = part_of(
            &h,
            640.0 - PAD - 12.0 - 96.0,
            640.0 - PAD - 12.0,
            12.0,
            16.0,
        );
        assert!(count(&h, label, ink) > 0, "{s}: the title goes there");
        r.computer = "A computer with a very long name".into();
        r.os = "mac".into();
        h.comp.set_rows(ModelRc::new(VecModel::from(vec![r])));
        settle(&h);
        // The label's own ground, and a gap before it.
        assert_eq!(
            count(&h, label, ink),
            0,
            "{s}: nothing over the label's top"
        );
        let (x, y) = (label.0 + h.phys(48.0), label.1 + h.phys(1.0));
        assert_ne!(h.render().px(x, y), GROUND, "{s}: the label has a ground");
        let gap = part_of(
            &h,
            640.0 - PAD - 12.0 - 96.0 - 9.0,
            640.0 - PAD - 12.0 - 98.0,
            4.0,
            40.0,
        );
        assert_eq!(count(&h, gap, ink), 0, "{s}: the title stops before it");
    }
}

#[test]
fn the_foots_try_again_answers_a_click_only_while_it_is_there() {
    for s in SCALES2 {
        let h = sheet(s, vec![row(1)]);
        h.comp
            .set_note("Office PC did not answer. Its sessions are not in this list.".into());
        h.comp.set_can_again(true);
        settle(&h);
        let c = &h.comp;
        let (x, y) = (
            c.get_again_x() + c.get_again_w() / 2.0,
            c.get_again_y() + c.get_again_h() / 2.0,
        );
        assert!(
            x < c.get_box_x() + c.get_box_w() && y > c.get_list_y() + ROW,
            "{s}"
        );
        h.click(x, y);
        assert_eq!(
            (c.get_agains(), c.get_closes(), c.get_picked()),
            (1, 0, -1),
            "{s}"
        );
        assert!(c.get_field_focused(), "{s}");
        // A name too long for the line leaves it in the box.
        let long = format!(
            "{} did not answer.",
            "A computer with a long name ".repeat(9)
        );
        c.set_note(long.as_str().into());
        settle(&h);
        let end = c.get_again_x() + c.get_again_w();
        assert!(end <= c.get_box_x() + c.get_box_w() - 19.0, "{s}: {end}");
        c.set_can_again(false);
        settle(&h);
        h.click(x, y);
        assert_eq!(c.get_agains(), 1, "{s}: gone");
    }
}

/// Nothing found: one line in place of the rows, and the rows are gone from it.
#[test]
fn an_empty_answer_is_one_line() {
    for s in SCALES2 {
        let h = sheet(s, Vec::new());
        let bare = h.comp.get_box_h();
        h.comp.set_empty("No session has these words.".into());
        settle(&h);
        assert!((h.comp.get_box_h() - bare - 46.0).abs() < 0.5, "{s}");
        h.comp.set_rows(ModelRc::new(VecModel::from(vec![row(1)])));
        settle(&h);
        assert!(
            (h.comp.get_box_h() - bare - ROW - 2.0 * PAD).abs() < 0.5,
            "{s}"
        );
    }
}

/// The words stand beside the glass, over the rows.
#[test]
fn the_field_is_at_the_top_of_the_box() {
    for s in SCALES2 {
        let h = sheet(s, Vec::new());
        h.comp.set_empty("x".into());
        settle(&h);
        // The hint is drawn in the head and in no other place.
        let (x, y) = (h.comp.get_box_x(), h.comp.get_box_y());
        let (x0, y0) = (h.phys(x + 48.0), h.phys(y + 4.0));
        let (x1, y1) = (h.phys(x + 300.0), h.phys(y + HEAD - 4.0));
        let f = h.render();
        assert!(f.count_where(x0, y0, x1, y1, |p| p != GROUND) > 0, "{s}");
        h.comp
            .set_rows(ModelRc::new(VecModel::from(vec![bare(&[]); 6])));
        settle(&h);
        let list = part_of(&h, 60.0, 300.0, 0.0, 6.0 * ROW);
        assert_eq!(count(&h, list, ink), 0, "{s}: nothing over the rows");
    }
}

/// The rows are emptied as it closes; the box keeps its size until it is gone, so it does not jump.
#[test]
fn the_box_fades_out_at_the_size_it_had() {
    let h = sheet(1.0, vec![row(1), row(2), row(3)]);
    let tall = h.comp.get_box_h();
    h.comp.set_open(false);
    h.comp.set_rows(ModelRc::default());
    h.advance(16);
    h.render();
    assert_eq!(h.comp.get_box_h(), tall);
    h.advance(400);
    h.click(500.0, 200.0);
    assert_eq!(h.comp.get_behind_clicks(), 1, "it is gone");
}

#[test]
fn the_picked_row_is_scrolled_into_view() {
    for s in SCALES2 {
        let h = sized(s, 1000, 640);
        let rows = Rc::new(VecModel::from((0..20).map(row).collect::<Vec<_>>()));
        h.comp.set_rows(ModelRc::from(Rc::clone(&rows)));
        h.comp.set_at(0);
        settle(&h);
        assert_eq!(h.comp.get_scrolled(), 0.0, "{s}");
        let row_h = h.comp.get_row_h();
        let seen = |at: i32| {
            let top = at as f32 * row_h + h.comp.get_scrolled();
            top >= -0.5 && top + row_h <= h.comp.get_list_h() + 0.5
        };
        assert!(!seen(15), "{s}: row 15 starts out of sight");
        h.comp.set_at(15);
        settle(&h);
        assert!(seen(15), "{s}: down to it");
        // A newer session comes in above: the picked one moves down a row and stays in sight.
        rows.insert(0, row(99));
        h.comp.set_at(16);
        settle(&h);
        assert!(seen(16), "{s}: it stays in sight");
        h.comp.set_at(2);
        settle(&h);
        assert!(seen(2), "{s}: up to it");
        // It is washed in the accent and its neighbour is not.
        let (x, y) = (h.comp.get_box_x() + 14.0, h.comp.get_list_y());
        let px = |at: i32| {
            let y = y + at as f32 * row_h + h.comp.get_scrolled() + ROW / 2.0;
            h.render().px(h.phys(x), h.phys(y))
        };
        assert!(px(2)[0] > px(3)[0] + 10, "{s}: {:?} {:?}", px(2), px(3));
        assert!(Frame::near(px(3), GROUND, 2), "{s}: {:?}", px(3));
    }
}

#[test]
fn the_box_fits_a_narrow_and_a_low_window() {
    for s in SCALES2 {
        for (w, tall) in [(400, 640), (1000, 240), (320, 160)] {
            let h = sized(s, w, tall);
            h.comp.set_note("Only the newest 100 are shown.".into());
            h.comp.set_rows(ModelRc::new(VecModel::from(
                (0..20).map(row).collect::<Vec<_>>(),
            )));
            settle(&h);
            let what = format!("{w} by {tall} at {s}");
            let (x, y) = (h.comp.get_box_x(), h.comp.get_box_y());
            let (bw, bh) = (h.comp.get_box_w(), h.comp.get_box_h());
            assert!((bw - (w as f32 - 48.0).min(640.0)).abs() < 1.0, "{what}");
            assert!(x >= 23.0 && y >= 23.0, "{what}: {x}, {y}");
            assert!(y + bh <= tall as f32 - 23.0, "{what}");
            // Some of the list is left between the field and the foot.
            let list = h.comp.get_list_h();
            assert!(list >= 10.0, "{what}: {list}");
            assert!(h.comp.get_list_y() + list <= y + bh, "{what}");
        }
        // A tall window: the box stops under 640 px, at the end of a row.
        let h = sized(s, 1000, 1200);
        h.comp.set_rows(ModelRc::new(VecModel::from(
            (0..20).map(row).collect::<Vec<_>>(),
        )));
        settle(&h);
        let bh = h.comp.get_box_h();
        assert!(bh <= 640.5 && bh > 640.0 - ROW, "{s}: {bh}");
        let rows = h.comp.get_list_h() / ROW;
        assert!(
            (rows - rows.round()).abs() < 0.01,
            "{s}: whole rows, {rows}"
        );
    }
}

#[test]
fn a_long_title_and_line_stay_inside_the_row() {
    let long = "a very long title that goes on and on ".repeat(8);
    for s in SCALES2 {
        let mut r = bare(&[("find ", false), ("login", true), (long.as_str(), false)]);
        r.when = "3 h ago".into();
        r.place = long.as_str().into();
        r.title = parts(&[("The ", false), ("login", true), (long.as_str(), false)]);
        let h = sheet(s, vec![r]);
        let (x0, ..) = part_of(&h, 49.0, 0.0, 0.0, 0.0);
        // Every line reaches the end and keeps the padding.
        let end = h.phys(h.comp.get_box_x() + 640.0 - PAD - 12.0);
        for line in 0..2 {
            let (a, b) = line_ink(&h, line).expect("the line is drawn");
            assert!(
                a + 1 >= x0 && b <= end,
                "{s}, line {line}: {a} to {b}, {end}"
            );
            assert!(
                b > end - h.phys(40.0),
                "{s}, line {line}: it reaches {b} of {end}"
            );
        }
    }
}

/// An elided text is cut at its own box: the last line's is tall enough for a letter with a foot.
#[test]
fn the_last_line_of_a_row_is_not_cut_at_its_foot() {
    for s in SCALES {
        let foot = |why: &str| {
            let r = SessionSearchRow {
                why: why.into(),
                ..bare(&[])
            };
            let h = sheet(s, vec![r]);
            let (x0, y0, x1, y1) = part_of(&h, 49.0, 300.0, 22.0, ROW);
            let ink_box = h.render().bbox_where(x0, y0, x1, y1, ink);
            ink_box.expect("the line is drawn").3
        };
        let down = foot("gone") - foot("none");
        // A foot of Segoe UI at 11 px is 2.4 px; the software renderer's edge row may stay under the ink's limit.
        assert!(down as f32 >= 2.0 * s, "{s}: the foot is {down} px");
    }
}

#[test]
fn focus_terminal_gives_the_keys_to_the_open_sheet() {
    for s in SCALES2 {
        let h = Harness::new(s, 1000, 640, || AppWindow::new().unwrap());
        h.activate();
        h.advance(0);
        assert!(!h.comp.get_chrome_has_focus(), "{s}");
        h.comp.set_ssearch_open(true);
        settle(&h);
        assert!(h.comp.get_ssearch_field_focused(), "{s}");
        assert!(
            h.comp.get_chrome_has_focus(),
            "{s}: the window sends its keys there"
        );
        // The close question takes the keys; when it is gone the sheet has them again, not the terminal behind it.
        h.comp.set_dialog_open(true);
        settle(&h);
        assert!(!h.comp.get_ssearch_field_focused(), "{s}: the question");
        h.comp.set_dialog_open(false);
        settle(&h);
        h.comp.invoke_focus_terminal();
        assert!(h.comp.get_ssearch_field_focused(), "{s}: the sheet again");
        h.key_text("hi");
        assert_eq!(h.comp.get_ssearch_query().as_str(), "hi", "{s}");
        // Closed: the terminal has them.
        h.comp.set_ssearch_open(false);
        h.comp.invoke_focus_terminal();
        settle(&h);
        assert!(!h.comp.get_ssearch_field_focused(), "{s}");
        assert!(!h.comp.get_chrome_has_focus(), "{s}");
    }
}
