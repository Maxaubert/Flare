//! Icon tests for the start screen, the find bar, the title bar and the update chip (Task 52). Slint fits a stroked
//! Path into its box less one stroke, so each stroked glyph here is drawn in a box one stroke wider, moved back by
//! half a stroke (the Task 50 pattern, `icons_tabs.rs`). Every expected size comes from the glyph's own commands
//! (`expected_extent_px`), and every glyph is measured at all eight scalings. The scan at the end holds the list of
//! stroked paths in `ui/*.slint` against the glyphs these files test, so a new stroked path cannot skip its test.

use std::collections::BTreeMap;
use std::f32::consts::PI;

use slint::{ComponentHandle, ModelRc, VecModel};

use super::icons_tabs::{
    CHEVRON_DOWN, CLOSE, COG, ICON, Ink, expected_extent_px, ink_edges, region_around,
};
use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{
    AppWindow, FindBarPreview, Place, StartScreenPreview, UpdateChipPreview, UpdateWindowPreview,
};

/// `Theme.ground` (the start screen, the find bar's window and the title bar), and the update chip's label ink.
const GROUND: [u8; 4] = [23, 23, 23, 255];
const ON_ACCENT: [f32; 3] = [11.0, 11.0, 15.0];

/// The glyph strings of `glyphs.slint` that these surfaces draw (the nav, the find bar, the title bar, the chip).
const PLUS_START: &str = "M12 5.5v13M5.5 12h13";
const FOLDER: &str =
    "M3.5 7.5a2 2 0 0 1 2-2h3.6l2 2.4h7.4a2 2 0 0 1 2 2v6.6a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z";
const CHEVRON_UP: &str = "M18 15l-6-6-6 6";
const MINIMIZE: &str = "M6 12h12";
const MAXIMIZE: &str = "M7.5 6h9a1.5 1.5 0 0 1 1.5 1.5v9a1.5 1.5 0 0 1-1.5 1.5h-9a1.5 1.5 0 0 1-1.5-1.5v-9a1.5 1.5 0 0 1 1.5-1.5z";
const TITLE_CLOSE: &str = "M7 7l10 10M17 7L7 17";
const HELP: &str = "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z M9.4 9.3a2.7 2.7 0 1 1 4 2.4c-.9.5-1.4 1.1-1.4 2.1 M12 17.2v.01";
const UPDATE_ARROW: &str = "M12 4v11m0 0l-4.5-4.5M12 15l4.5-4.5M5 20h14";

/// A drawn glyph: its ink edges in device pixels and the size it should draw at.
type Drawn = ((f32, f32, f32, f32), (f32, f32));

/// The most common colour in a region: the ground behind a glyph (its strokes are thin, so they never win).
fn ground(f: &Frame, r: (u32, u32, u32, u32)) -> [u8; 4] {
    let mut n: BTreeMap<[u8; 4], u32> = BTreeMap::new();
    for y in r.1..r.3.min(f.h) {
        for x in r.0..r.2.min(f.w) {
            *n.entry(f.px(x, y)).or_default() += 1;
        }
    }
    n.into_iter()
        .max_by_key(|(_, c)| *c)
        .map(|(p, _)| p)
        .expect("the region holds pixels")
}

/// The ink edges of the glyph in `r` drawn in `ink` over the region's own ground.
fn drawn(f: &Frame, r: (u32, u32, u32, u32), ink: [f32; 3]) -> (f32, f32, f32, f32) {
    let bg = ground(f, r);
    ink_edges(f, r, &Ink::new(bg, ink)).expect("the glyph is drawn")
}

/// The drawn ink is the expected size within one device pixel.
fn assert_size(what: &str, s: f32, d: Drawn) {
    let (got, want) = d;
    let (w, h) = (got.2 - got.0, got.3 - got.1);
    assert!(
        (w - want.0).abs() <= 1.0,
        "{what} at {s}: drawn width {w} px, want {} px",
        want.0
    );
    assert!(
        (h - want.1).abs() <= 1.0,
        "{what} at {s}: drawn height {h} px, want {} px",
        want.1
    );
}

fn place(path: &str) -> Place {
    Place {
        path: path.into(),
        name: path.rsplit('\\').next().unwrap_or(path).into(),
        near: "C:\\work".into(),
        label: "".into(),
        pinned: false,
    }
}

// --- The start screen: the New row's plus and a place row's folder (StartRow, start.slint). ---

/// The nav is 340 css px wide, centred in a 600 px window: its left edge is at css x 130. A row's glyph sits 10 px in
/// and is centred on the 36 px row, so its centre is 18 px in from the left and down from the row's top.
const NAV_LEFT: f32 = 130.0;
const START_W: u32 = 600;

fn draw_start_glyph(s: f32, folder: bool) -> Drawn {
    let places = if folder {
        vec![place("C:\\a\\api")]
    } else {
        vec![]
    };
    let h = Harness::new(s, START_W, 600, || StartScreenPreview::new().unwrap());
    h.comp.set_places(ModelRc::new(VecModel::from(places)));
    h.comp.set_shown(true);
    h.advance(500);
    let new_y = h.comp.get_new_y();
    let top = if folder { new_y + 57.0 } else { new_y };
    let f = h.render();
    let r = region_around(&f, (NAV_LEFT + 18.0) * s, (top + 18.0) * s, 9.0 * s);
    let got = drawn(&f, r, ICON);
    let want = if folder {
        expected_extent_px(FOLDER, 16.0, 24.0, 1.6 * 16.0 / 24.0, s)
    } else {
        expected_extent_px(PLUS_START, 16.0, 24.0, 1.6 * 16.0 / 24.0, s)
    };
    (got, want)
}

#[test]
fn start_nav_glyphs_draw_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("start new row", s, draw_start_glyph(s, false));
        assert_size("start folder row", s, draw_start_glyph(s, true));
    }
}

// --- The find bar's three buttons (FindButton, find.slint): 20 px buttons, a 12 px glyph in each. ---

/// The bar's right edge, in css px, and its top, from the drawn box (the bar sits 12 px from the top right).
fn bar_right_top(f: &Frame, s: f32) -> (f32, f32) {
    let (_, y0, x1, _) = f
        .bbox_where(0, 0, f.w, f.h, |p| !Frame::near(p, GROUND, 2))
        .expect("the bar is drawn");
    ((x1 + 1) as f32 / s, y0 as f32 / s)
}

fn draw_find_glyph(s: f32, from_right: f32, glyph: &str) -> Drawn {
    let h = Harness::new(s, 800, 400, || FindBarPreview::new().unwrap());
    h.comp.set_open(true);
    h.comp.set_can_step(true);
    h.advance(0);
    let f = h.render();
    let (right, top) = bar_right_top(&f, s);
    // A button is 20 px with its glyph centred in it: 15 px down from the bar's top and `from_right` in from its edge.
    let r = region_around(&f, (right - from_right) * s, (top + 15.0) * s, 9.0 * s);
    let got = drawn(&f, r, ICON);
    (
        got,
        expected_extent_px(glyph, 12.0, 24.0, 2.2 * 12.0 / 24.0, s),
    )
}

#[test]
fn find_bar_glyphs_draw_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("find previous", s, draw_find_glyph(s, 71.0, CHEVRON_UP));
        assert_size("find next", s, draw_find_glyph(s, 45.0, CHEVRON_DOWN));
        assert_size("find close", s, draw_find_glyph(s, 19.0, CLOSE));
    }
}

// --- The title bar's buttons (TitleButton, app.slint): the 13 px glyphs at 1.8 stroke units, the cog and the
// Command help glyph at 15 px. ---

fn draw_title(s: f32, help: bool, cx: f32, glyph: &str, icon: f32, units: f32) -> Drawn {
    let h = Harness::new(s, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    h.comp.set_help_visible(help);
    h.advance(0);
    let f = h.render();
    let r = region_around(&f, cx * s, 18.0 * s, 9.0 * s);
    let got = drawn(&f, r, ICON);
    (
        got,
        expected_extent_px(glyph, icon, 24.0, units * icon / 24.0, s),
    )
}

/// The minimise dash, measured by its ink area. A dash's ends are round caps less than a pixel thick, so their
/// faint tips never reach the coverage an edge scan reads (at 100 percent that scan is a pixel short of the dash).
/// Its area is its length times its thickness plus the two half discs of the caps, so the length is the area over the
/// thickness, less the caps' share, plus one thickness for the caps' extent.
fn draw_minimise(s: f32) -> Drawn {
    let h = Harness::new(s, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    h.advance(0);
    let f = h.render();
    let r = region_around(&f, 906.0 * s, 18.0 * s, 9.0 * s);
    let ink = Ink::new(ground(&f, r), ICON);
    let thick = 1.8 * 13.0 / 24.0 * s;
    // The dash is symmetric about its centre, so the ink's centroid in x is the centre of the glyph.
    let (mut area, mut moment) = (0.0_f32, 0.0_f32);
    for y in r.1..r.3.min(f.h) {
        for x in r.0..r.2.min(f.w) {
            let c = ink.cov(f.px(x, y));
            area += c;
            moment += c * (x as f32 + 0.5);
        }
    }
    let extent = area / thick - PI * thick / 4.0 + thick;
    let centre = moment / area;
    let edges = drawn(&f, r, ICON);
    (
        (
            centre - extent / 2.0,
            edges.1,
            centre + extent / 2.0,
            edges.3,
        ),
        expected_extent_px(MINIMIZE, 13.0, 24.0, 1.8 * 13.0 / 24.0, s),
    )
}

#[test]
fn title_bar_glyphs_draw_at_full_size_at_every_scale() {
    // The buttons' centres, from the right: close 978, maximise 942, minimise 906, the cog 870, Command help 834
    // (only with the help button showing, which moves the rest nowhere).
    for s in SCALES {
        assert_size("title minimise", s, draw_minimise(s));
        assert_size(
            "title maximise",
            s,
            draw_title(s, false, 942.0, MAXIMIZE, 13.0, 1.8),
        );
        assert_size(
            "title close",
            s,
            draw_title(s, false, 978.0, TITLE_CLOSE, 13.0, 1.8),
        );
        assert_size(
            "title settings",
            s,
            draw_title(s, false, 870.0, COG, 15.0, 1.7),
        );
        assert_size(
            "title command help",
            s,
            draw_title(s, true, 834.0, HELP, 15.0, 1.8),
        );
    }
}

// --- The update chip's arrow (update.slint, the 11 px icon): already grown by one stroke, so this passes at once. ---

fn draw_chip_arrow(s: f32) -> Drawn {
    let h = Harness::new(s, 1000, 120, || {
        UpdateChipPreview::new().expect("the preview builds")
    });
    h.comp.set_shown(true);
    h.comp.set_label("Update 0.56.0".into());
    h.advance(0);
    let f = h.render();
    // The icon's box is 11 px at css (chip x + 10, chip centre): its centre is 5.5 px in from both.
    let cx = h.comp.get_chip_x() + h.comp.get_icon_x() + 5.5;
    let cy = h.comp.get_chip_y() + h.comp.get_icon_y() + 5.5;
    let r = region_around(&f, cx * s, cy * s, 8.0 * s);
    let got = drawn(&f, r, ON_ACCENT);
    (
        got,
        expected_extent_px(UPDATE_ARROW, 11.0, 24.0, 2.4 * 11.0 / 24.0, s),
    )
}

/// The plus (kind 0) and the tick (kind 2) of the first line in the update window's list: 15 px in a 16 box.
fn draw_note_icon(s: f32, kind: i32) -> Drawn {
    let (path, ink) = if kind == 0 {
        ("M8 2.5v11M2.5 8h11", [246.0, 162.0, 91.0])
    } else {
        ("M3 8.5l3.2 3.2L13 4.8", [98.0, 201.0, 160.0])
    };
    let h = Harness::new(s, 1000, 640, || {
        UpdateWindowPreview::new().expect("the preview builds")
    });
    h.comp
        .set_rows(slint::ModelRc::new(slint::VecModel::from(vec![
            crate::NoteRow {
                kind,
                text: "x".into(),
            },
        ])));
    h.comp.set_open(true);
    h.advance(0);
    let _ = h.render();
    let f = h.render();
    let cx = h.comp.get_box_x() + 20.0 + 7.5;
    let cy = h.comp.get_notes_y() + 2.0 + 7.5;
    let r = region_around(&f, cx * s, cy * s, 9.0 * s);
    (
        drawn(&f, r, ink),
        expected_extent_px(path, 15.0, 16.0, 1.6 * 15.0 / 16.0, s),
    )
}

#[test]
fn update_note_icons_draw_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("the plus", s, draw_note_icon(s, 0));
        assert_size("the tick", s, draw_note_icon(s, 2));
    }
}

#[test]
fn update_chip_arrow_draws_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("update arrow", s, draw_chip_arrow(s));
    }
}

// --- The panel's close button (PanelClose, panel.slint): a 20 px button with a 10 px glyph, 8 px in from the slot. ---

fn draw_panel_close(s: f32) -> Drawn {
    let h = Harness::new(s, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    crate::appctl::AppCtl::push_panel_limits(&h.comp);
    h.comp.set_panel_open(true);
    h.comp.set_panel_note("x".into());
    h.advance(0);
    let f = h.render();
    let slot_right =
        h.comp.get_page_left() + h.comp.get_panel_slot_x() + h.comp.get_panel_visible_w();
    let cx = slot_right - 8.0 - 10.0;
    let cy = h.comp.get_grid_top() + h.comp.get_panel_header_h() / 2.0;
    let r = region_around(&f, cx * s, cy * s, 8.0 * s);
    let got = drawn(&f, r, ICON);
    (
        got,
        expected_extent_px(CLOSE, 10.0, 24.0, 2.2 * 10.0 / 24.0, s),
    )
}

#[test]
fn panel_close_glyph_draws_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("panel close", s, draw_panel_close(s));
    }
}

// --- The web panel's bar buttons (WebButton, panel.slint): a 24 px button with a 12 px glyph, 2 px apart, 8 px in from the slot. ---

const CHEVRON_LEFT: &str = "M15 6l-6 6 6 6";
const CHEVRON_RIGHT: &str = "M9 6l6 6-6 6";
const RELOAD: &str = "M19 12a7 7 0 1 1-2.05-4.95M19 5v4.5h-4.5";

fn draw_web_button(s: f32, which: u8, loading: bool) -> Drawn {
    let h = Harness::new(s, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    crate::appctl::AppCtl::push_panel_limits(&h.comp);
    h.comp.set_panel_open(true);
    h.comp.set_panel_kind(3);
    h.comp.set_panel_web_can_back(true);
    h.comp.set_panel_web_can_forward(true);
    h.comp.set_panel_web_loading(loading);
    h.advance(0);
    let f = h.render();
    let left = h.comp.get_page_left() + h.comp.get_panel_slot_x();
    let cx = left + 8.0 + 12.0 + f32::from(which) * 26.0;
    let cy = h.comp.get_panel_slot_top() + h.comp.get_panel_header_h() + 16.0;
    let r = region_around(&f, cx * s, cy * s, 8.0 * s);
    let got = drawn(&f, r, ICON);
    let path = match (which, loading) {
        (0, _) => CHEVRON_LEFT,
        (1, _) => CHEVRON_RIGHT,
        (_, true) => CLOSE,
        _ => RELOAD,
    };
    (
        got,
        expected_extent_px(path, 12.0, 24.0, 2.2 * 12.0 / 24.0, s),
    )
}

#[test]
fn web_bar_glyphs_draw_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("web back", s, draw_web_button(s, 0, false));
        assert_size("web forward", s, draw_web_button(s, 1, false));
        assert_size("web reload", s, draw_web_button(s, 2, false));
        assert_size("web stop", s, draw_web_button(s, 2, true));
    }
}

/// The web bar's More glyph (rule 1389), as `glyphs.slint` holds it.
const MORE_VERTICAL: &str = "M12 5a1 1 0 1 0 0 2a1 1 0 1 0 0-2zM12 11a1 1 0 1 0 0 2a1 1 0 1 0 0-2zM12 17a1 1 0 1 0 0 2a1 1 0 1 0 0-2z";

fn draw_web_more(s: f32) -> Drawn {
    let h = Harness::new(s, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    crate::appctl::AppCtl::push_panel_limits(&h.comp);
    h.comp.set_panel_open(true);
    h.comp.set_panel_kind(3);
    h.comp.set_panel_open_in("Open in browser".into());
    h.advance(0);
    assert!(h.comp.get_panel_web_more_visible(), "scale {s}");
    let f = h.render();
    let cx = h.comp.get_panel_web_more_x() + 12.0;
    let cy = h.comp.get_panel_web_more_y() + 12.0;
    let r = region_around(&f, cx * s, cy * s, 8.0 * s);
    let got = drawn(&f, r, ICON);
    (
        got,
        expected_extent_px(MORE_VERTICAL, 12.0, 24.0, 2.2 * 12.0 / 24.0, s),
    )
}

/// Rule 1389: the More button's three dots draw at their full size, in the bar's stroke, at every scale.
#[test]
fn the_web_bars_more_glyph_draws_at_full_size_at_every_scale() {
    let slint = include_str!("../../ui/glyphs.slint");
    assert!(slint.contains(&format!("more-vertical: \"{MORE_VERTICAL}\";")));
    for s in SCALES {
        assert_size("web more", s, draw_web_more(s));
    }
}

// --- The conversation panel (convo.slint): the way back in a diff, and the remove button of a note (10 px). ---

fn convo_window(s: f32) -> Harness<AppWindow> {
    let h = Harness::new(s, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    crate::appctl::AppCtl::push_panel_limits(&h.comp);
    h.comp.set_panel_open(true);
    h
}

fn draw_diff_back(s: f32) -> Drawn {
    let h = convo_window(s);
    h.comp.set_panel_kind(4);
    h.comp.set_panel_convo_selected("a.rs".into());
    h.advance(0);
    let f = h.render();
    // The bar is 30 px high; the glyph's box starts 6 px into the back button, which is 6 px in from the body.
    let cx = h.comp.get_panel_body_x() + 6.0 + 6.0 + 5.0;
    let cy = h.comp.get_panel_body_y() + 15.0;
    let r = region_around(&f, cx * s, cy * s, 8.0 * s);
    let got = drawn(&f, r, ICON);
    (
        got,
        expected_extent_px(CHEVRON_LEFT, 10.0, 24.0, 2.2 * 10.0 / 24.0, s),
    )
}

/// The remove button of a note: 20 px, 10 px in from the right, in the middle of its 36 px row.
fn draw_note_remove(s: f32) -> Drawn {
    let h = convo_window(s);
    h.comp.set_panel_kind(4);
    h.comp.set_panel_convo_sources(true);
    h.comp
        .set_panel_convo_notes(ModelRc::new(VecModel::from(vec![crate::ConvoNoteRow {
            path: "a.rs".into(),
            place: "line 4".into(),
            text: "why?".into(),
        }])));
    h.advance(0);
    let f = h.render();
    let cx = h.comp.get_panel_body_x() + h.comp.get_panel_body_w() - 20.0;
    let cy = h.comp.get_panel_convo_notes_y() + 18.0;
    let r = region_around(&f, cx * s, cy * s, 8.0 * s);
    (
        drawn(&f, r, ICON),
        expected_extent_px(CLOSE, 10.0, 24.0, 2.2 * 10.0 / 24.0, s),
    )
}

#[test]
fn the_conversation_glyphs_draw_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("diff back", s, draw_diff_back(s));
        assert_size("note remove", s, draw_note_remove(s));
    }
}

// --- The plan (plan.slint): the 12 px tick in a step's 18 px box, 18 px in from the list's corner. ---

fn draw_plan_tick(s: f32) -> Drawn {
    use super::icons_tabs::CHECK as TICK;
    let h = convo_window(s);
    h.comp.set_panel_kind(8);
    h.comp
        .set_panel_plan_rows(ModelRc::new(VecModel::from(vec![crate::PlanRow {
            text: "Read the rows".into(),
            kept: true,
        }])));
    h.advance(0);
    let f = h.render();
    let cx = h.comp.get_panel_plan_list_x() + 18.0 + 9.0;
    let cy = h.comp.get_panel_plan_list_y() + 18.0 + 9.0;
    // Inside the box: its round corners show a ground as dark as the tick.
    let r = region_around(&f, cx * s, cy * s, 6.0 * s);
    (
        drawn(&f, r, ON_ACCENT),
        expected_extent_px(TICK, 12.0, 16.0, 2.4 * 12.0 / 16.0, s),
    )
}

#[test]
fn a_plan_steps_tick_draws_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("plan tick", s, draw_plan_tick(s));
    }
}

// --- The Files view (files.slint): a row's chevron (10 px) and file (14 px) and the bar's switch (14 px); and the way
// back to it in the panel's header (panel.slint, 10 px). ---

/// `Glyphs.eye-off`, as `glyphs.slint` holds it.
const EYE_OFF: &str = "M2.5 12C5 7.7 8.2 5.5 12 5.5C15.8 5.5 19 7.7 21.5 12C19 16.3 15.8 18.5 12 18.5C8.2 18.5 5 16.3 2.5 12zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM4.5 4.5l15 15";

/// A closed folder, an open one and a file.
fn files_window(s: f32) -> Harness<AppWindow> {
    let h = convo_window(s);
    h.comp.set_panel_kind(crate::files_ctl::KIND_FILES);
    let row = |name: &str, folder: bool, open: bool| crate::FilesRow {
        name: name.into(),
        folder,
        open,
        live: true,
        ..Default::default()
    };
    h.comp
        .set_panel_files_rows(ModelRc::new(VecModel::from(vec![
            row("a", true, false),
            row("b", true, true),
            row("c.txt", false, false),
        ])));
    h.comp.set_panel_files_can_hide(true);
    h.advance(0);
    h
}

/// The glyph of row `n` whose middle is `dx` in from the list's left edge.
fn draw_files_row(s: f32, n: f32, dx: f32, r: f32, path: &str, size: f32, stroke: f32) -> Drawn {
    let h = files_window(s);
    let f = h.render();
    let cx = h.comp.get_panel_files_list_x() + dx;
    let cy = h.comp.get_panel_files_list_y() + (n + 0.5) * h.comp.get_panel_files_row_h();
    let r = region_around(&f, cx * s, cy * s, r * s);
    (
        drawn(&f, r, ICON),
        expected_extent_px(path, size, 24.0, stroke * size / 24.0, s),
    )
}

fn draw_files_switch(s: f32) -> Drawn {
    let h = files_window(s);
    let f = h.render();
    let half = h.comp.get_panel_files_hide_w() / 2.0;
    let cx = h.comp.get_panel_files_hide_x() + half;
    let cy = h.comp.get_panel_files_hide_y() + half;
    let r = region_around(&f, cx * s, cy * s, 9.0 * s);
    (
        drawn(&f, r, ICON),
        expected_extent_px(EYE_OFF, 14.0, 24.0, 1.7 * 14.0 / 24.0, s),
    )
}

fn draw_files_back(s: f32) -> Drawn {
    let h = convo_window(s);
    h.comp.set_panel_kind(2);
    h.comp.set_panel_files_back(true);
    h.advance(0);
    let f = h.render();
    let cx = h.comp.get_panel_files_back_x() + 6.0 + 5.0;
    let cy = h.comp.get_panel_files_back_y() + h.comp.get_panel_files_back_h() / 2.0;
    let r = region_around(&f, cx * s, cy * s, 7.0 * s);
    (
        drawn(&f, r, ICON),
        expected_extent_px(CHEVRON_LEFT, 10.0, 24.0, 2.2 * 10.0 / 24.0, s),
    )
}

#[test]
fn the_files_views_glyphs_and_its_way_back_draw_at_full_size_at_every_scale() {
    let slint = include_str!("../../ui/glyphs.slint");
    assert!(slint.contains(&format!("eye-off: \"{EYE_OFF}\";")));
    for s in SCALES {
        // The chevron's box starts 10 px in, a file's 16 px after it.
        let closed = draw_files_row(s, 0.0, 15.0, 7.0, CHEVRON_RIGHT, 10.0, 2.2);
        assert_size("files closed folder", s, closed);
        let open = draw_files_row(s, 1.0, 15.0, 7.0, CHEVRON_DOWN, 10.0, 2.2);
        assert_size("files open folder", s, open);
        let file = draw_files_row(s, 2.0, 33.0, 9.0, FILE, 14.0, 1.6);
        assert_size("files file", s, file);
        assert_size("files switch", s, draw_files_switch(s));
        assert_size("files back", s, draw_files_back(s));
    }
}

// --- A plugin's question (plugin_ask.slint): the eye of the secret field (17 px), and Flare's chip in the logo of a
// plugin with no brand (plugin_look.slint, half the logo's size). ---

const EYE: &str = "M2 12C2 12 5.5 6 12 6C18.5 6 22 12 22 12C22 12 18.5 18 12 18C5.5 18 2 12 2 12ZM9.5 12a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0";
const CHIP: &str = "M7 7h10v10H7zM10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4";
/// `Theme.text-soft`: the eye and the chip of a plugin with no brand.
const TEXT_SOFT: [f32; 3] = [194.0, 191.0, 181.0];

fn secret_ask(s: f32) -> Harness<AppWindow> {
    let h = Harness::new(s, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    h.comp.set_pask_kind(1);
    h.comp.set_pask_title("Unlock".into());
    h.comp.set_pask_label("Password".into());
    h.comp.set_pask_button("OK".into());
    h.comp.set_pask_look(crate::plugin_look::look_of(None));
    h.comp.set_pask_open(true);
    h.advance(0);
    h
}

fn draw_eye(s: f32) -> Drawn {
    let h = secret_ask(s);
    let f = h.render();
    let (cx, cy) = (
        h.comp.get_pask_eye_x() + 16.0,
        h.comp.get_pask_eye_y() + 21.0,
    );
    let r = region_around(&f, cx * s, cy * s, 12.0 * s);
    (
        drawn(&f, r, TEXT_SOFT),
        expected_extent_px(EYE, 17.0, 24.0, 1.8, s),
    )
}

fn draw_chip_logo(s: f32) -> Drawn {
    let h = secret_ask(s);
    let f = h.render();
    let cx = h.comp.get_pask_box_x() + h.comp.get_pask_box_w() / 2.0;
    let cy = h.comp.get_pask_box_y() + 22.0 + 22.0;
    let r = region_around(&f, cx * s, cy * s, 15.0 * s);
    (
        drawn(&f, r, TEXT_SOFT),
        expected_extent_px(CHIP, 22.0, 24.0, 1.7 * 22.0 / 24.0, s),
    )
}

#[test]
fn the_secret_fields_eye_and_the_chip_logo_draw_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("secret eye", s, draw_eye(s));
        assert_size("chip logo", s, draw_chip_logo(s));
    }
}

// --- The folder window (rule 1282): the way up, 16 px, stroke 2, and a folder's row, 18 px, stroke 1.7. ---

/// `Glyphs.file`, which the Files view draws.
const FILE: &str = "M7 3.5h7l4 4V20.5H7zM14 3.5V8h4";
const SIDE_UP: &str = "M12 19V5.5M6 11l6-6 6 6";
const SIDE_FOLDER: &str = "M3.5 7.2A1.7 1.7 0 0 1 5.2 5.5h4.1l2.2 2.3h7.3a1.7 1.7 0 0 1 1.7 1.7v7.3a1.7 1.7 0 0 1-1.7 1.7H5.2a1.7 1.7 0 0 1-1.7-1.7z";

fn rgb_of(c: slint::Color) -> [f32; 3] {
    [c.red(), c.green(), c.blue()].map(f32::from)
}

fn folder_window(s: f32) -> Harness<crate::FolderWindowPreview> {
    let h = Harness::new(s, 1280, 800, || crate::FolderWindowPreview::new().unwrap());
    let one: Vec<slint::SharedString> = vec!["a".into()];
    h.comp.set_folders(ModelRc::new(VecModel::from(one)));
    h.comp.set_open(true);
    h.advance(0);
    h.render();
    h.advance(400);
    h
}

fn draw_up(s: f32) -> Drawn {
    let h = folder_window(s);
    let f = h.render();
    let (cx, cy) = (h.comp.get_up_x() + 14.0, h.comp.get_up_y() + 14.0);
    let r = region_around(&f, cx * s, cy * s, 11.0 * s);
    let ink = rgb_of(h.comp.global::<crate::Theme>().get_text());
    (
        drawn(&f, r, ink),
        expected_extent_px(SIDE_UP, 16.0, 24.0, 2.0 * 16.0 / 24.0, s),
    )
}

fn draw_folder_row(s: f32) -> Drawn {
    let h = folder_window(s);
    let f = h.render();
    let (cx, cy) = (h.comp.get_list_x() + 14.0 + 9.0, h.comp.get_list_y() + 20.0);
    let r = region_around(&f, cx * s, cy * s, 12.0 * s);
    // `SettingsInk.sub`: 72 percent of the dim ink over the text's.
    let t = h.comp.global::<crate::Theme>();
    let (dim, text) = (rgb_of(t.get_dim()), rgb_of(t.get_text()));
    let ink = std::array::from_fn(|c| dim[c] * 0.72 + text[c] * 0.28);
    (
        drawn(&f, r, ink),
        expected_extent_px(SIDE_FOLDER, 18.0, 24.0, 1.7 * 18.0 / 24.0, s),
    )
}

// --- A checked secret (rule 1274): the green check of a right answer (24 px, stroke 3) and the button's spinner
// (16 px, stroke 2; its quarter at rest, before the first turn). ---

const CHECK: &str = "M5 12.5L9.5 17L19 7.5";
const SPINNER_AT_REST: &str = "M8 1C11.866 1 15 4.134 15 8";
/// `SettingsFixed.ok-dark`: the check's green on Flare's dark theme.
const OK_GREEN: [f32; 3] = [82.0, 194.0, 122.0];

/// The ink of a glyph drawn under an opacity, from the pixel of `r` farthest from its ground pushed a third further:
/// at small scales a 2 px stroke never reaches its full ink, and the spinner's faint track (about a third of the ink)
/// must stay under the half-way mark.
fn farthest(f: &Frame, r: (u32, u32, u32, u32)) -> [f32; 3] {
    let g = ground(f, r);
    let d = |p: [u8; 4]| {
        (0..3)
            .map(|i| (i32::from(p[i]) - i32::from(g[i])).pow(2))
            .sum::<i32>()
    };
    let mut best = g;
    for y in r.1..r.3.min(f.h) {
        for x in r.0..r.2.min(f.w) {
            if d(f.px(x, y)) > d(best) {
                best = f.px(x, y);
            }
        }
    }
    let push = |i: usize| f32::from(g[i]) + 1.35 * (f32::from(best[i]) - f32::from(g[i]));
    [push(0), push(1), push(2)]
}

fn draw_check(s: f32) -> Drawn {
    let h = secret_ask(s);
    h.comp.set_pask_verify(true);
    h.comp.set_pask_result_title("Done".into());
    h.comp.set_pask_stage(2);
    h.advance(0);
    let f = h.render();
    let cx = h.comp.get_pask_mark_x() + h.comp.get_pask_mark_w() / 2.0;
    let cy = h.comp.get_pask_mark_y() + h.comp.get_pask_mark_h() / 2.0;
    let r = region_around(&f, cx * s, cy * s, 13.0 * s);
    (
        drawn(&f, r, OK_GREEN),
        expected_extent_px(CHECK, 24.0, 24.0, 3.0, s),
    )
}

/// The spinner's quarter: the box of the pixels at least 60 percent of the way to its full ink, so the faint track
/// under it (about a third of the ink) is left out (`ink_edges` counts any trace of ink, which the track is).
fn draw_spinner(s: f32) -> Drawn {
    let h = secret_ask(s);
    h.comp.set_pask_verify(true);
    h.comp.set_pask_stage(1);
    h.advance(0);
    let f = h.render();
    let cx = h.comp.get_pask_ok_x() + h.comp.get_pask_ok_w() / 2.0;
    let cy = h.comp.get_pask_ok_y() + h.comp.get_pask_ok_h() / 2.0;
    let r = region_around(&f, cx * s, cy * s, 12.0 * s);
    let g = ground(&f, r);
    let full = farthest(&f, r);
    let d: Vec<f32> = (0..3).map(|i| full[i] - f32::from(g[i])).collect();
    let dd: f32 = d.iter().map(|v| v * v).sum();
    let strong = |p: [u8; 4]| {
        let t: f32 = (0..3)
            .map(|i| (f32::from(p[i]) - f32::from(g[i])) * d[i])
            .sum::<f32>()
            / dd;
        t >= 0.6 / 1.35
    };
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for y in r.1..r.3.min(f.h) {
        for x in r.0..r.2.min(f.w) {
            if strong(f.px(x, y)) {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
    }
    assert!(x1 > x0, "the spinner is drawn at {s}");
    (
        (x0 as f32, y0 as f32, x1 as f32, y1 as f32),
        // Butt ends add nothing along the quarter: only the outer half of the 2 px stroke widens it.
        expected_extent_px(SPINNER_AT_REST, 16.0, 16.0, 1.0, s),
    )
}

// --- A plugin's notice (rule 1275): the close button's cross, 9 px in a 16 px button (plugin_notice.slint). ---

fn draw_notice_close(s: f32) -> Drawn {
    let h = Harness::new(s, 1000, 300, || {
        AppWindow::new().expect("the window builds")
    });
    h.advance(0);
    h.comp
        .set_plugin_notices(ModelRc::new(VecModel::from(vec![crate::PluginNoticeRow {
            id: "vault".into(),
            name: "Vault".into(),
            text: "Could not lock".into(),
            error: false,
            look: crate::plugin_look::look_of(None),
        }])));
    h.advance(0);
    let f = h.render();
    let cx = h.comp.get_plugin_notice_close_x() + 8.0;
    let cy = h.comp.get_plugin_notice_close_y() + 8.0;
    let r = region_around(&f, cx * s, cy * s, 7.0 * s);
    (
        drawn(&f, r, ICON),
        expected_extent_px(CLOSE, 9.0, 24.0, 1.4, s),
    )
}

/// `Glyphs.search` before the field of the history search: 18 px, stroke 2 of 24 units.
fn draw_search_glass(s: f32) -> Drawn {
    const GLASS: &str = "M17.5 11a6.5 6.5 0 1 0-13 0a6.5 6.5 0 1 0 13 0zM16 16l4 4";
    let h = Harness::new(s, 1000, 640, || crate::SessionSearchPreview::new().unwrap());
    h.comp.set_open(true);
    h.advance(0);
    h.render();
    h.advance(400);
    let f = h.render();
    let (cx, cy) = (h.comp.get_box_x() + 27.0, h.comp.get_box_y() + 27.0);
    let r = region_around(&f, cx * s, cy * s, 12.0 * s);
    let ink = rgb_of(h.comp.global::<crate::Theme>().get_accent_ink());
    (
        drawn(&f, r, ink),
        expected_extent_px(GLASS, 18.0, 24.0, 2.0 * 18.0 / 24.0, s),
    )
}

/// Every icon a computer can have, at the sizes it is drawn: a sidebar row, a header, Settings > Machines.
#[test]
fn a_computers_icons_draw_at_full_size_at_every_scale() {
    use crate::computer_look::ComputerIcon;
    for s in SCALES {
        for size in [11.0_f32, 12.0, 15.0] {
            for icon in ComputerIcon::ALL {
                let h = Harness::new(s, 64, 64, || crate::MachineLogoPreview::new().unwrap());
                h.comp.set_os(icon.word().into());
                h.comp.set_size(size);
                h.advance(0);
                let f = h.render();
                let c = (8.0 + size / 2.0) * s;
                let r = region_around(&f, c, c, (size / 2.0 + 3.0) * s);
                let ink = rgb_of(h.comp.global::<crate::Theme>().get_text());
                let line = if icon.is_logo() {
                    0.0
                } else {
                    1.9 * size / 24.0
                };
                let path = crate::menus_ui::glyph_path(icon.glyph());
                let want = expected_extent_px(path, size, 24.0, line, s);
                assert_size(
                    &format!("{icon:?} at {size} px"),
                    s,
                    (drawn(&f, r, ink), want),
                );
            }
        }
    }
}

#[test]
fn the_history_searchs_glass_draws_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("history search", s, draw_search_glass(s));
    }
}

#[test]
fn the_folder_windows_glyphs_draw_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("folder window up", s, draw_up(s));
        assert_size("folder window folder", s, draw_folder_row(s));
    }
}

#[test]
fn the_checked_secrets_check_and_spinner_draw_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("secret check", s, draw_check(s));
        // Whole pixels at a 60 percent mark: within two device pixels of the quarter's size.
        let (got, want) = draw_spinner(s);
        let (w, hh) = (got.2 - got.0, got.3 - got.1);
        assert!(
            (w - want.0).abs() <= 2.0 && (hh - want.1).abs() <= 2.0,
            "secret spinner at {s}: drawn {w} x {hh} px, want {} x {} px",
            want.0,
            want.1
        );
    }
}

#[test]
fn the_plugin_notices_close_cross_draws_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("notice close", s, draw_notice_close(s));
    }
}

// --- The panel launcher (launcher.slint, rule 1384) and "Open in" (panel.slint, rule 1388). ---

/// The launcher's Layers glyph and the panel header's external-link glyph.
const LAYERS: &str = "M12 4l8 4-8 4-8-4zM4 12l8 4 8-4M4 16l8 4 8-4";
const EXTERNAL: &str = "M13.5 4.5h6v6M19.5 4.5L11 13M17 14v5.5H4.5V7H10";

/// The window with the launcher up and its menu open on one row (Browser), lit (so the button is solid).
fn launcher_window(s: f32) -> Harness<AppWindow> {
    let h = Harness::new(s, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    crate::appctl::AppCtl::push_panel_limits(&h.comp);
    let row = crate::LauncherRow {
        label: "Browser".into(),
        icon: crate::launcher::Item::Browser.icon().into(),
        top: 4.0,
        rule: false,
    };
    h.comp
        .set_launcher_rows(ModelRc::new(VecModel::from(vec![row])));
    h.comp.set_launcher_menu_h(36.0);
    h.comp.set_launcher_shown(true);
    h.comp.set_launcher_open(true);
    // The button's fade in (200 ms) is over.
    h.advance(400);
    h
}

fn draw_launcher_button(s: f32) -> Drawn {
    let h = launcher_window(s);
    let f = h.render();
    let w = h.comp.get_launcher_button_w();
    let cx = h.comp.get_launcher_button_x() + w / 2.0;
    let cy = h.comp.get_launcher_button_y() + w / 2.0;
    // Inside the round button's border at every corner of the region.
    let r = region_around(&f, cx * s, cy * s, 8.0 * s);
    let got = drawn(&f, r, super::icons_tabs::TEXT);
    (
        got,
        expected_extent_px(LAYERS, 14.0, 24.0, 1.6 * 14.0 / 24.0, s),
    )
}

fn draw_launcher_row_icon(s: f32) -> Drawn {
    let h = launcher_window(s);
    let f = h.render();
    // The row is 4 px in from the menu, its icon's 14 px box 8 px into the row; the row is 28 px high from `top`.
    let cx = h.comp.get_launcher_menu_x() + 4.0 + 8.0 + 7.0;
    let cy = h.comp.get_launcher_menu_y() + 4.0 + 14.0;
    let r = region_around(&f, cx * s, cy * s, 9.0 * s);
    let got = drawn(&f, r, super::icons_tabs::TEXT_SOFT);
    (
        got,
        expected_extent_px(
            crate::launcher::Item::Browser.icon(),
            14.0,
            24.0,
            1.6 * 14.0 / 24.0,
            s,
        ),
    )
}

fn draw_open_in(s: f32) -> Drawn {
    let h = Harness::new(s, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    crate::appctl::AppCtl::push_panel_limits(&h.comp);
    h.comp.set_panel_open(true);
    h.comp.set_panel_kind(1);
    h.comp.set_panel_open_in("Open in default app".into());
    h.comp.set_panel_open_in_short("Open".into());
    h.advance(0);
    let f = h.render();
    // The glyph's 12 px box is 9 px into the 22 px button, which sits in the middle of the 32 px header.
    let cx = h.comp.get_panel_open_in_x() + 9.0 + 6.0;
    let cy = h.comp.get_panel_slot_top() + 16.0;
    let r = region_around(&f, cx * s, cy * s, 7.0 * s);
    let got = drawn(&f, r, super::icons_tabs::TEXT_SOFT);
    (got, expected_extent_px(EXTERNAL, 12.0, 24.0, 1.0, s))
}

#[test]
fn the_launchers_glyphs_and_open_in_draw_at_full_size_at_every_scale() {
    for s in SCALES {
        assert_size("launcher layers", s, draw_launcher_button(s));
        assert_size("launcher row icon", s, draw_launcher_row_icon(s));
        assert_size("open in", s, draw_open_in(s));
    }
}

// --- The scan: every stroked path in the top-level ui files is either a hairline rule or a glyph with a size test. ---

/// Stroked paths per top-level `ui/*.slint` file that are glyphs with a size test (the test files named in each
/// file's comment). `tabmark.slint`, `sidebar.slint` and `menus.slint` are covered by `icons_tabs.rs`
/// and `icons_side.rs`; the rest by this file.
const SIZED: [(&str, usize); 22] = [
    // `the_old_sessions_clock_draws_at_full_size_at_every_scale` (icons_side.rs).
    ("side_old.slint", 1),
    // `a_plan_steps_tick_draws_at_full_size_at_every_scale`.
    ("plan.slint", 1),
    // `the_history_searchs_glass_draws_at_full_size_at_every_scale`.
    ("session_search.slint", 1),
    // A computer's icon in lines: `a_computers_icons_draw_at_full_size_at_every_scale`.
    ("machine_logo.slint", 1),
    // `the_folder_windows_glyphs_draw_at_full_size_at_every_scale`: every icon of the window is one `LineIcon`.
    ("folder_window.slint", 1),
    // `the_secret_fields_eye_and_the_chip_logo_draw_at_full_size_at_every_scale`, and the check and the spinner:
    // `the_checked_secrets_check_and_spinner_draw_at_full_size_at_every_scale`.
    ("plugin_ask.slint", 3),
    ("plugin_look.slint", 1),
    ("convo.slint", 2),
    // The loading ring of a row and the mark ring are both here.
    ("tabmark.slint", 9),
    // The fourth is the New tab arrow: `sidebar_new_tab_arrow_draws_at_full_size_at_every_scale`.
    // The fifth is the arrow of a computer's header: `sidebar_group_arrow_draws_at_full_size_at_every_scale`.
    ("sidebar.slint", 5),
    // One is the tick of a menu row's tick box (rule 1520): `menu_tick_draws_at_full_size_at_every_scale`.
    ("menus.slint", 4),
    ("start.slint", 1),
    ("find.slint", 1),
    ("app.slint", 1),
    // The plus and the tick of a line share one: `update_note_icons_draw_at_full_size_at_every_scale`.
    ("update.slint", 2),
    // The chip's clipboard and struck mic share one (`kept_draws_the_clipboard_and_error_the_struck_mic_with_a_failed_edge`)
    // and the check is the other (`done_draws_the_check_whole_after_450_ms`), ui_tests/dictation_chip.rs.
    ("tape_chip.slint", 2),
    // The third is "Open in" (rule 1388): `the_launchers_glyphs_and_open_in_draw_at_full_size_at_every_scale`. The fourth
    // is the way back to the files: `the_files_views_glyphs_and_its_way_back_draw_at_full_size_at_every_scale`.
    ("panel.slint", 4),
    // A folder's chevron, a file and the switch, the same test.
    ("files.slint", 3),
    // The Layers glyph and a row's icon (rule 1384), the same test.
    ("launcher.slint", 2),
    // The badge glyph (plugins phase 1): `ui_tests::decor::every_badge_glyph_draws_at_full_size_at_every_scale`.
    ("decor.slint", 1),
    // The notice's close cross (rule 1275): `the_plugin_notices_close_cross_draws_at_full_size_at_every_scale`.
    ("plugin_notice.slint", 1),
    // The dial's track and arc, and the checklist's tick (rules 1405, 1406):
    // `ui_tests::quick_view::the_dials_and_the_box_tick_draw_at_full_size_at_every_scale`.
    // The account menu's check (rule 1534): `ui_tests::quick_view::the_account_menus_check_draws_at_full_size_at_every_scale`.
    // The track and the arc of an account's weekly limit (rule 1585):
    // `ui_tests::quick_view::the_weekly_ring_draws_at_full_size_at_every_scale`.
    ("quick_view.slint", 6),
];

/// The hairline rules: straight rules or the sidebar's corner arcs, not glyphs, with no size test.
const HAIRLINES: [(&str, usize); 2] = [("app.slint", 1), ("sidebar.slint", 1)];

fn count_for(table: &[(&str, usize)], file: &str) -> usize {
    table
        .iter()
        .find(|(name, _)| *name == file)
        .map_or(0, |(_, n)| *n)
}

#[test]
fn every_stroked_path_has_a_size_test() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/ui");
    let mut seen: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for entry in std::fs::read_dir(dir).expect("the ui folder is read") {
        let path = entry.expect("an entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("slint") {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).expect("the file is read");
        let (mut glyphs, mut hairs) = (0usize, 0usize);
        for line in text.lines() {
            let t = line.trim_start();
            if !t.starts_with("stroke-width:") {
                continue;
            }
            if t.contains("Px.hair()") {
                hairs += 1;
            } else {
                glyphs += 1;
            }
        }
        seen.insert(name, (glyphs, hairs));
    }
    for (name, (glyphs, hairs)) in &seen {
        assert_eq!(
            *glyphs,
            count_for(&SIZED, name),
            "{name}: stroked glyph paths, each needs a size test listed in SIZED"
        );
        assert_eq!(
            *hairs,
            count_for(&HAIRLINES, name),
            "{name}: hairline rules, listed in HAIRLINES"
        );
    }
    for (name, n) in SIZED {
        let found = seen.get(name).map_or(0, |(g, _)| *g);
        assert_eq!(
            found, n,
            "{name} is listed in SIZED but has {found} stroked paths"
        );
    }
}

// --- The centres: a glyph whose box grew keeps the centre it had (recorded from the build before the change). ---

/// The centre of measured ink edges, in device pixels.
fn centre_of(got: (f32, f32, f32, f32)) -> (f32, f32) {
    ((got.0 + got.2) / 2.0, (got.1 + got.3) / 2.0)
}

/// Every glyph this file sizes, with the drawer that measures it.
type Measure = Box<dyn Fn(f32) -> Drawn>;

fn glyphs() -> Vec<(&'static str, Measure)> {
    vec![
        ("start new row", Box::new(|s| draw_start_glyph(s, false))),
        ("start folder row", Box::new(|s| draw_start_glyph(s, true))),
        (
            "find previous",
            Box::new(|s| draw_find_glyph(s, 71.0, CHEVRON_UP)),
        ),
        (
            "find next",
            Box::new(|s| draw_find_glyph(s, 45.0, CHEVRON_DOWN)),
        ),
        ("find close", Box::new(|s| draw_find_glyph(s, 19.0, CLOSE))),
        ("title minimise", Box::new(draw_minimise)),
        (
            "title maximise",
            Box::new(|s| draw_title(s, false, 942.0, MAXIMIZE, 13.0, 1.8)),
        ),
        (
            "title close",
            Box::new(|s| draw_title(s, false, 978.0, TITLE_CLOSE, 13.0, 1.8)),
        ),
        (
            "title settings",
            Box::new(|s| draw_title(s, false, 870.0, COG, 15.0, 1.7)),
        ),
        (
            "title command help",
            Box::new(|s| draw_title(s, true, 834.0, HELP, 15.0, 1.8)),
        ),
        ("update arrow", Box::new(draw_chip_arrow)),
    ]
}

/// The centres each glyph had before its box grew, in `SCALES` order, device pixels (recorded from the build before
/// the Task 52 change, measured by the same drawers as `centre_of_the_glyph_is_unchanged`).
const CENTRES_BEFORE: &[(&str, [(f32, f32); 8])] = &[
    (
        "start new row",
        [
            (148.00, 238.00),
            (185.00, 297.28),
            (222.00, 357.00),
            (258.99, 416.50),
            (296.00, 476.00),
            (333.00, 535.50),
            (370.00, 595.00),
            (444.00, 714.00),
        ],
    ),
    (
        "start folder row",
        [
            (148.00, 266.00),
            (185.00, 332.50),
            (222.00, 399.00),
            (259.00, 465.50),
            (296.00, 532.00),
            (333.00, 598.50),
            (370.00, 665.00),
            (444.00, 798.00),
        ],
    ),
    (
        "find previous",
        [
            (717.00, 27.04),
            (896.50, 33.42),
            (1076.00, 39.99),
            (1255.50, 46.49),
            (1433.99, 54.05),
            (1613.49, 60.49),
            (1793.00, 67.03),
            (2151.00, 81.03),
        ],
    ),
    (
        "find next",
        [
            (743.00, 26.95),
            (928.50, 33.58),
            (1115.00, 40.01),
            (1300.50, 46.51),
            (1485.99, 53.94),
            (1671.50, 60.50),
            (1858.00, 66.96),
            (2229.00, 80.97),
        ],
    ),
    (
        "find close",
        [
            (769.00, 27.00),
            (961.50, 33.50),
            (1154.00, 40.00),
            (1346.50, 46.50),
            (1538.00, 54.00),
            (1730.49, 60.49),
            (1923.00, 67.00),
            (2307.00, 81.00),
        ],
    ),
    (
        "title minimise",
        [
            (906.00, 18.00),
            (1132.50, 22.50),
            (1359.00, 27.00),
            (1585.50, 31.50),
            (1812.00, 36.00),
            (2038.50, 40.50),
            (2265.00, 45.00),
            (2718.00, 54.00),
        ],
    ),
    (
        "title maximise",
        [
            (942.00, 18.00),
            (1177.50, 22.50),
            (1413.00, 27.00),
            (1648.50, 31.50),
            (1884.00, 36.00),
            (2119.50, 40.50),
            (2355.00, 45.00),
            (2826.00, 54.00),
        ],
    ),
    (
        "title close",
        [
            (978.00, 18.00),
            (1222.50, 22.50),
            (1467.00, 27.00),
            (1711.50, 31.50),
            (1956.00, 36.00),
            (2200.50, 40.50),
            (2444.99, 44.99),
            (2933.99, 53.99),
        ],
    ),
    (
        "title settings",
        [
            (869.99, 18.01),
            (1087.49, 22.48),
            (1305.01, 26.97),
            (1522.49, 31.51),
            (1740.00, 35.99),
            (1957.50, 40.51),
            (2175.00, 44.99),
            (2609.99, 54.00),
        ],
    ),
    (
        "title command help",
        [
            (834.02, 18.02),
            (1042.51, 22.50),
            (1250.99, 27.00),
            (1459.50, 31.50),
            (1667.99, 36.00),
            (1876.50, 40.50),
            (2085.01, 45.01),
            (2501.99, 54.00),
        ],
    ),
    (
        "update arrow",
        [
            (741.50, 18.56),
            (926.87, 22.97),
            (1112.24, 27.33),
            (1297.68, 31.67),
            (1483.00, 36.11),
            (1668.38, 41.44),
            (1853.73, 44.81),
            (2224.50, 54.55),
        ],
    ),
];

#[cfg_attr(
    not(windows),
    ignore = "the update arrow sits after Segoe UI text (Windows); the macOS twin is centre_of_the_glyph_is_unchanged_on_macos"
)]
#[test]
fn centre_of_the_glyph_is_unchanged() {
    centres_hold(CENTRES_BEFORE);
}

/// macOS: the update chip's arrow sits after its label, which is Flare Selawik there (rule 1232), so its
/// centre moves with the label's width, within a device pixel or two of Windows. Measured on the port
/// (2026-11-13) by the same drawer; every other glyph keeps the centre recorded on Windows.
#[cfg(not(windows))]
const MAC_UPDATE_ARROW: [(f32, f32); 8] = [
    (740.50, 18.56),
    (925.87, 22.97),
    (1110.24, 27.33),
    (1296.68, 31.67),
    (1481.00, 36.11),
    (1666.38, 41.44),
    (1850.73, 44.81),
    (2221.50, 54.55),
];

/// macOS twin of `centre_of_the_glyph_is_unchanged`.
#[cfg(not(windows))]
#[test]
fn centre_of_the_glyph_is_unchanged_on_macos() {
    let table: Vec<(&str, [(f32, f32); 8])> = CENTRES_BEFORE
        .iter()
        .map(|&(n, c)| {
            (
                n,
                if n == "update arrow" {
                    MAC_UPDATE_ARROW
                } else {
                    c
                },
            )
        })
        .collect();
    centres_hold(&table);
}

fn centres_hold(centres: &[(&str, [(f32, f32); 8])]) {
    for (what, draw) in glyphs() {
        let want = centres
            .iter()
            .find(|(n, _)| *n == what)
            .unwrap_or_else(|| panic!("{what}: no recorded centre"))
            .1;
        for (s, w) in SCALES.into_iter().zip(want) {
            let c = centre_of(draw(s).0);
            assert!(
                (c.0 - w.0).abs() <= 0.5 && (c.1 - w.1).abs() <= 0.5,
                "{what} at {s}: centre {c:?}, before the change {w:?}"
            );
        }
    }
}
