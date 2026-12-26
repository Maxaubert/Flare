//! Component tests for the assembled window (Task 25), headless: sample properties set directly,
//! no Rust glue. Pixel facts are measured at every display scaling.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::side_slide::{SideSlide, SlideAim};
use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{AppWindow, Place, TabRow};

const GROUND: [u8; 4] = [23, 23, 23, 255];
const DIVIDER: [u8; 4] = [39, 39, 39, 255];
const SECONDARY: [u8; 4] = [13, 13, 13, 255];
const RED: [u8; 4] = [255, 0, 0, 255];

fn is_red(p: [u8; 4]) -> bool {
    Frame::near(p, RED, 2)
}

fn bright(p: [u8; 4]) -> bool {
    (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) / 3 > 90
}

fn tab_rows(n: usize) -> Vec<TabRow> {
    (0..n)
        .map(|i| TabRow {
            id: format!("t{i}").into(),
            label: format!("tab {i}").into(),
            active: i == 0,
            kept: true,
            prog: -1.0,
            ..TabRow::default()
        })
        .collect()
}

fn red_image() -> Image {
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(8, 8);
    for p in buf.make_mut_slice() {
        *p = Rgba8Pixel {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
    }
    Image::from_rgba8(buf)
}

/// The glue's slide in miniature (`side_slide.rs`, audit V3): the window's sidebar state is aimed at, and
/// every step is a frame at the harness clock, as the live window's frames are.
struct Glide {
    slide: RefCell<SideSlide>,
    t: Cell<f64>,
}

impl Glide {
    fn new(h: &Harness<AppWindow>) -> Self {
        let g = Self {
            slide: RefCell::new(SideSlide::default()),
            t: Cell::new(0.0),
        };
        g.step(h, 0);
        g
    }

    /// A frame now, `ms` on the clock, and a frame there.
    fn step(&self, h: &Harness<AppWindow>, ms: u64) {
        let c = &h.comp;
        let mut s = self.slide.borrow_mut();
        s.aim(&SlideAim {
            collapsed: c.get_sidebar_collapsed(),
            revealed: c.get_sidebar_revealed(),
            width: f64::from(c.get_sidebar_width()),
            sliding: c.get_sidebar_sliding(),
            reduced: false,
        });
        s.frame(self.t.get());
        self.t.set(self.t.get() + ms as f64);
        h.advance(ms);
        let (slot, panel) = s.frame(self.t.get());
        c.set_sidebar_slot_now(slot);
        c.set_sidebar_slide_now(panel);
    }
}

/// A 1000 x 640 window with three tabs in the open sidebar and a red grid image.
fn harness(scale: f32) -> Harness<AppWindow> {
    window(scale, true)
}

/// The same window with no tab: the start screen's top row, over the whole width.
fn start_screen(scale: f32) -> Harness<AppWindow> {
    window(scale, false)
}

fn window(scale: f32, tabs: bool) -> Harness<AppWindow> {
    let h = Harness::new(scale, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    if tabs {
        h.comp
            .set_tab_rows(ModelRc::new(VecModel::from(tab_rows(3))));
        h.comp.set_has_tabs(true);
    }
    h.comp.set_grid_image(red_image());
    h.advance(0);
    h
}

fn hair(scale: f32) -> u32 {
    scale.floor().max(1.0) as u32
}

#[test]
fn the_window_lays_out_at_every_scale_without_a_stray_pixel_row() {
    for s in SCALES {
        let h = start_screen(s);
        let f = h.render();
        assert!(
            h.comp.get_grid_phys_width() * h.comp.get_grid_phys_height() > 0,
            "scale {s}"
        );
        let foot = h.phys(36.0);
        let hr = hair(s);
        let x = h.phys(700.0);
        // The divider rows are exactly the top row's foot, and every one is solid across.
        let divider_rows: Vec<u32> = (0..foot + 4)
            .filter(|y| Frame::near(f.px(x, *y), DIVIDER, 2))
            .collect();
        let expect: Vec<u32> = (foot - hr..foot).collect();
        assert_eq!(divider_rows, expect, "scale {s}");
        for y in foot - hr..foot {
            let run = f.run_len_h(y, h.phys(520.0), |p| Frame::near(p, DIVIDER, 2));
            assert!(run >= h.phys(300.0), "scale {s} row {y} run {run}");
        }
        // The row under the hairline is the page.
        assert!(is_red(f.px(x, foot)), "scale {s}");
    }
}

#[test]
fn the_top_row_is_36_css_px_and_the_page_starts_under_it() {
    for s in [1.0f32, 1.5, 2.25] {
        let first = |h: Harness<AppWindow>| {
            let f = h.render();
            f.bbox_where(0, 0, f.w, f.h, is_red).expect("page pixels").1
        };
        let foot = (36.0 * s).round() as u32;
        // The start screen's row has its line inside it; beside the sidebar the page's own top line comes first.
        assert_eq!(first(start_screen(s)), foot, "scale {s}");
        assert_eq!(first(harness(s)), foot + hair(s), "scale {s}: with tabs");
    }
}

#[test]
fn the_bar_beside_the_sidebar_shows_no_tab() {
    let h = harness(1.0);
    h.comp.set_sidebar_width(220.0);
    h.advance(0);
    let f = h.render();
    assert!(
        Frame::near(f.px(500, 5), SECONDARY, 2),
        "bar bg {:?}",
        f.px(500, 5)
    );
    assert!(Frame::near(f.px(300, 30), SECONDARY, 2));
    // No tab label ink in the bar between the mark and the buttons.
    assert_eq!(f.count_where(60, 0, 800, 36, bright), 0);
    // The sidebar's rows start under the bar and are there.
    assert_eq!(f.count_where(40, 0, 220, 36, bright), 0);
    assert!(f.count_where(0, 36, 220, 300, bright) > 0);
}

#[test]
fn the_open_sidebar_cuts_the_terminals_corner_and_draws_its_edge() {
    for s in SCALES {
        let h = harness(s);
        h.comp.set_sidebar_width(220.0);
        h.advance(0);
        let f = h.render();
        let px = |x: f32, y: f32| f.px(h.phys(x), h.phys(y));
        // Outside the arc: the sidebar's colour. Inside: the page.
        let out_px = f.px(h.phys(220.0) + hair(s) + 1, h.phys(36.0) + hair(s) + 1);
        assert!(
            Frame::near(out_px, SECONDARY, 2),
            "scale {s} outside {:?}",
            out_px
        );
        assert!(
            is_red(px(229.0, 45.0)),
            "scale {s} inside {:?}",
            px(229.0, 45.0)
        );
        // The divider runs down at x = 220 css.
        let x = h.phys(220.0);
        let y = h.phys(436.0);
        // The divider is translucent: here it lies over the red page.
        assert!(
            Frame::near(f.px(x, y), [255, 18, 18, 255], 2),
            "scale {s} line {:?}",
            f.px(x, y)
        );
        assert!(
            Frame::near(f.px(x - 1, y), SECONDARY, 2),
            "scale {s} left of line"
        );
        assert!(is_red(f.px(x + hair(s), y)), "scale {s} right of line");
    }
}

/// A pixel the cut corner may show: the sidebar's fill, the page, or a mix of the two with the
/// divider line (grey or red-grey, never the ground's black seam).
fn seamless(p: [u8; 4]) -> bool {
    let [r, g, b, _] = p;
    // The divider ink is 39 grey; every blend of grey and red keeps green equal to blue.
    g == b && g <= 40 && r >= 10
}

#[test]
fn the_terminals_top_edge_is_drawn_once_along_the_page_at_every_scale() {
    // PT TermEdge.tsx: a border-top in the divider ink under the bar, one draw (not two layers).
    for s in SCALES {
        let h = harness(s);
        h.comp.set_sidebar_width(220.0);
        h.advance(0);
        let f = h.render();
        let top = h.phys(36.0);
        for x in [h.phys(232.0), h.phys(400.0), h.phys(990.0)] {
            // The edge row: the divider over the red page, one blend (G 18, not the double ~28).
            assert!(
                Frame::near(f.px(x, top), [255, 18, 18, 255], 2),
                "scale {s}: edge at x {x} is {:?}",
                f.px(x, top)
            );
            // The page starts under the edge's own device rows.
            assert!(
                is_red(f.px(x, top + hair(s))),
                "scale {s}: page under the edge at x {x}"
            );
        }
    }
}

#[test]
fn the_cut_corner_is_one_curve_with_no_seam_at_every_scale() {
    // PT cornerShapes.ts: the page's mask and the corner piece are inverse masks of one path, so
    // every pixel of the corner box is the sidebar, the page, or a blend of them. A seam shows
    // as a pixel of the window's ground (black here), which this test refuses.
    for s in SCALES {
        let h = harness(s);
        h.comp.set_sidebar_width(220.0);
        h.advance(0);
        let f = h.render();
        let (x0, y0) = (h.phys(220.0), h.phys(36.0));
        let (x1, y1) = (h.phys(230.0), h.phys(46.0));
        for y in y0..y1 {
            for x in x0..x1 {
                let p = f.px(x, y);
                assert!(seamless(p), "scale {s}: pixel ({x}, {y}) is {p:?}, a seam");
            }
        }
        assert!(
            f.count_where(x0, y0, x1, y1, |p| Frame::near(p, SECONDARY, 3)) > 0,
            "scale {s}: the sidebar's fill is in the corner"
        );
        assert!(
            f.count_where(x0, y0, x1, y1, is_red) > 0,
            "scale {s}: the page is in the corner"
        );
    }
}

#[test]
fn a_collapsed_sidebar_takes_no_room_and_slides_over_the_page() {
    let h = harness(1.0);
    h.comp.set_sidebar_width(220.0);
    h.comp.set_sidebar_collapsed(true);
    let g = Glide::new(&h);
    let f = h.render();
    assert!(is_red(f.px(2, 150)), "the page starts at x 0");
    assert_eq!(f.count_where(0, 80, 200, 300, bright), 0);
    h.comp.set_sidebar_revealed(true);
    g.step(&h, 0);
    let mut seen = 0;
    for _ in 0..16 {
        g.step(&h, 16);
        let x = h.comp.get_sidebar_panel_left();
        if x > -229.0 && x < -1.0 {
            seen += 1;
        }
    }
    assert!(seen > 3, "the panel slid out ({seen} frames on the way)");
    g.step(&h, 240);
    let f = h.render();
    assert!(!is_red(f.px(100, 150)), "the sidebar is over the page");
    assert!(f.count_where(0, 80, 200, 300, bright) > 0);
    assert!(is_red(f.px(500, 150)));
}

#[test]
fn the_grid_keeps_its_width_while_frozen() {
    let h = harness(1.0);
    h.comp.set_sidebar_width(220.0);
    h.comp.set_sidebar_collapsed(true);
    h.comp.set_grid_frozen_width(500.0);
    h.advance(0);
    let g = Glide::new(&h);
    let counter = Rc::new(Cell::new(0));
    {
        let c = counter.clone();
        h.comp.on_grid_resized(move |_, _, _| c.set(c.get() + 1));
    }
    h.advance(0);
    let _ = h.render();
    counter.set(0);
    let before = h.comp.get_grid_phys_width();
    assert_eq!(before, 500);
    // Pin the sidebar: the slot animates, the page column slides right, the grid image keeps its width.
    h.comp.set_sidebar_sliding(true);
    h.comp.set_sidebar_collapsed(false);
    g.step(&h, 0);
    let mut lefts = Vec::new();
    for _ in 0..15 {
        g.step(&h, 16);
        let f = h.render();
        let (x0, _, x1, _) = f
            .bbox_where(0, 100, f.w, 400, is_red)
            .expect("the image is on screen");
        let w = x1 - x0 + 1;
        assert!(
            (499..=501).contains(&w),
            "frozen width during the slide: {w}"
        );
        lefts.push(x0);
    }
    assert!(
        lefts.windows(2).all(|p| p[0] <= p[1]) && lefts.iter().any(|&x| x > 2 && x < 218),
        "the page column slid right: {lefts:?}"
    );
    g.step(&h, 40);
    let f = h.render();
    let (x0, _, x1, _) = f.bbox_where(0, 100, f.w, 400, is_red).unwrap();
    assert!(x0 == 220 || x0 == 221, "left edge {x0}");
    assert_eq!(x1, 719);
    assert_eq!(counter.get(), 0, "no resize during the slide");
    assert_eq!(h.comp.get_grid_phys_width(), 500);
    h.comp.set_grid_frozen_width(0.0);
    h.advance(0);
    let _ = h.render();
    assert_eq!(counter.get(), 1, "one resize after the thaw");
    assert_eq!(h.comp.get_grid_phys_width(), 780);
}

#[test]
fn front_kind_selects_the_page() {
    let h = harness(1.0);
    // The page beside the 220 px sidebar, clear of its edge and its cut corner.
    let page = |f: &Frame| (231, 47, f.w, f.h);
    // 0: the grid.
    let f = h.render();
    let (a, b, c, d) = page(&f);
    assert!(f.count_where(a, b, c, d, is_red) > 0);
    // 1: the word Settings and no grid.
    h.comp.set_front_kind(1);
    h.advance(0);
    let f = h.render();
    assert_eq!(f.count_where(a, b, c, d, is_red), 0);
    assert!(f.count_where(a, b, c, d, bright) > 0, "the word Settings");
    // 2: the start screen's word, once its blocks have fallen in: its feet wear the icon's own orange.
    crate::start_word::wire(&h.comp.global::<crate::StartWord>());
    h.comp.set_front_kind(2);
    h.advance(0);
    for _ in 0..crate::start_word::LAST_STEP {
        h.advance(33);
    }
    let f = h.render();
    assert_eq!(f.count_where(a, b, c, d, is_red), 0);
    let orange = |p: [u8; 4]| Frame::near(p, [0xff, 0x48, 0x00, 255], 12);
    assert!(f.count_where(a, b, c, d, orange) > 0, "the word");
    // 3: bare ground.
    h.comp.set_front_kind(3);
    h.advance(0);
    let f = h.render();
    let ground = |p: [u8; 4]| Frame::near(p, GROUND, 1);
    let n = f.count_where(a, b, c, d, ground);
    assert_eq!(n, ((c - a) * (d - b)) as usize);
}

#[test]
fn popups_are_pointer_transparent_while_closed() {
    let h = start_screen(1.0);
    h.comp.set_front_kind(2);
    h.comp
        .set_places(ModelRc::new(VecModel::from(Vec::<Place>::new())));
    h.advance(0);
    h.advance(450);
    let hits = Rc::new(Cell::new(0));
    {
        let c = hits.clone();
        h.comp.on_start_new(move || c.set(c.get() + 1));
    }
    // The page is 604 high with a 36 footer: the block (261) is centred above it, New is its 4th piece.
    let new_y = 36.0 + ((604.0_f32 - 36.0 - 261.0) / 2.0).round() + 45.0 + 83.0 + 40.0;
    h.click(500.0, new_y + 18.0);
    assert_eq!(hits.get(), 1);
}

#[test]
fn chrome_has_focus_follows_the_find_box_and_the_dialog() {
    let h = harness(1.0);
    h.advance(0);
    assert!(!h.comp.get_chrome_has_focus());
    h.comp.invoke_focus_sidebar_find();
    assert!(h.comp.get_chrome_has_focus());
    h.comp.invoke_focus_terminal();
    assert!(!h.comp.get_chrome_has_focus());
    h.comp.set_dialog_open(true);
    assert!(h.comp.get_chrome_has_focus());
}

#[test]
fn the_title_buttons_are_unchanged() {
    let h = harness(1.0);
    let n = Rc::new(Cell::new([0u32; 3]));
    {
        let c = n.clone();
        h.comp.on_minimize_clicked(move || {
            let mut v = c.get();
            v[0] += 1;
            c.set(v);
        });
        let c = n.clone();
        h.comp.on_maximize_clicked(move || {
            let mut v = c.get();
            v[1] += 1;
            c.set(v);
        });
        let c = n.clone();
        h.comp.on_close_clicked(move || {
            let mut v = c.get();
            v[2] += 1;
            c.set(v);
        });
    }
    h.click(906.0, 18.0);
    h.click(942.0, 18.0);
    h.click(978.0, 18.0);
    assert_eq!(n.get(), [1, 1, 1]);
    h.move_to(978.0, 18.0);
    let f = h.render();
    // Tailwind red-500 (251, 44, 54) at 80% over the bar beside the sidebar (13, 13, 13).
    let p = f.px(966, 8);
    assert!(Frame::near(p, [203, 38, 46, 255], 3), "close hover {p:?}");
}

#[test]
fn double_click_on_the_title_row_maximises() {
    for h in [harness(1.0), start_screen(1.0)] {
        let n = Rc::new(Cell::new(0));
        {
            let c = n.clone();
            h.comp.on_bar_double_clicked(move || c.set(c.get() + 1));
        }
        h.click(800.0, 18.0);
        h.click(800.0, 18.0);
        assert_eq!(n.get(), 1, "with tabs: {}", h.comp.get_has_tabs());
    }
}

/// A TouchArea declared after an empty WindowMoveArea sits above it and takes the press, so the
/// window never moves (the bar beside the sidebar, owner bug 2026-10-21). A move area's own
/// TouchArea goes inside it: the move area filters before its children and still starts the move.
#[test]
fn no_touch_area_sits_on_top_of_a_window_move_area() {
    let lines: Vec<&str> = include_str!("../../ui/app.slint")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    for (i, l) in lines.iter().enumerate() {
        if l.ends_with("WindowMoveArea { }") {
            let next = lines.get(i + 1).copied().unwrap_or("");
            assert!(
                !next.starts_with("TouchArea"),
                "a TouchArea is declared over an empty WindowMoveArea"
            );
        }
    }
}

/// Issue #355: with no tab the start screen's row is a handle from the mark to the buttons: a press puts open menus
/// away and a double click maximises. With the system's own buttons (macOS) the traffic lights' corner is one too.
#[test]
fn the_start_screens_row_is_a_handle_from_the_mark_to_the_buttons() {
    for (x, native) in [
        (60.0, false),
        (500.0, false),
        (800.0, false),
        (20.0, true),
        (500.0, true),
    ] {
        let h = start_screen(1.0);
        h.comp.set_native_caption(native);
        h.advance(0);
        let n = Rc::new(Cell::new((0, 0)));
        {
            let c = n.clone();
            h.comp
                .on_bar_double_clicked(move || c.set((c.get().0 + 1, c.get().1)));
            let c = n.clone();
            h.comp
                .on_title_pressed(move || c.set((c.get().0, c.get().1 + 1)));
        }
        h.click(x, 18.0);
        h.click(x, 18.0);
        assert_eq!(n.get().0, 1, "a double click at {x}, native {native}");
        if x > 43.0 {
            assert!(n.get().1 >= 1, "a press at {x}, native {native}");
        }
    }
}

/// The controller hears that the window's width changed (the update window's height limit follows its refresh).
#[test]
fn a_new_window_width_is_told_to_the_controller() {
    let mut h = harness(1.0);
    let n = Rc::new(Cell::new(0));
    {
        let c = n.clone();
        h.comp.on_window_resized(move || c.set(c.get() + 1));
    }
    h.advance(0);
    n.set(0);
    h.set_scale(1.5);
    h.advance(0);
    assert!(n.get() >= 1);
}

/// Parity line 26: the buttons at the right end of the top row run Command help, Settings,
/// Minimise, Maximise, Close, in that order, and no app menu sits in the window (PT TitleBar.tsx).
/// A source scan of the Slint component, because the order is the declaration order.
#[test]
fn the_title_buttons_run_help_settings_minimise_maximise_close_and_no_menu() {
    let src = include_str!("../../ui/app.slint");
    let start = src
        .find("component TitleButtons")
        .expect("app.slint declares TitleButtons");
    let body = &src[start..];
    let at = |label: &str| {
        body.find(&format!("label: \"{label}\""))
            .unwrap_or_else(|| panic!("TitleButtons has a button labelled {label}"))
    };
    let order = [
        at("Command help"),
        at("Settings"),
        at("Minimize"),
        at("Maximize"),
        at("Close"),
    ];
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "the buttons run help, settings, minimise, maximise, close"
    );
    assert!(
        !src.contains("MenuBar") && !src.contains("MenuItem"),
        "no app menu"
    );
}

/// The title buttons' centres, from the right (close, maximise, minimise, the cog), in css px.
const TITLE_CENTRES: [f32; 4] = [978.0, 942.0, 906.0, 870.0];
/// `Theme.accent-hi`, the focus ring's colour.
const ACCENT_HI: [u8; 4] = [0xf6, 0xa2, 0x5b, 255];

/// Parity line 27: every caption button is 32 px wide and 28 px tall, and its hover fill covers exactly that box,
/// at all eight display scalings (PT TitleBar.tsx BTN: h-7 w-8, hover:bg-hover-hi).
#[test]
fn the_title_buttons_are_32_by_28_and_the_hover_fills_that_box_at_every_scale() {
    for s in SCALES {
        for (cx, tabs) in TITLE_CENTRES
            .iter()
            .flat_map(|cx| [(*cx, true), (*cx, false)])
        {
            let h = window(s, tabs);
            let bar = if tabs { SECONDARY } else { GROUND };
            let lit = |p: [u8; 4]| !Frame::near(p, bar, 6);
            h.advance(0);
            h.move_to(cx, 18.0);
            let f = h.render();
            let (x0, y0, x1, y1) = f
                .bbox_where(
                    ((cx - 17.0) * s) as u32,
                    0,
                    ((cx + 17.0) * s) as u32,
                    (34.0 * s) as u32,
                    lit,
                )
                .unwrap_or_else(|| panic!("the hover fill is drawn at {cx} at {s}"));
            let (w, ht) = ((x1 + 1 - x0) as f32, (y1 + 1 - y0) as f32);
            assert!(
                (w - 32.0 * s).abs() <= 1.5 && (ht - 28.0 * s).abs() <= 1.5,
                "button at {cx}, scale {s}, tabs {tabs}: fill {w} x {ht} px, want {} x {}",
                32.0 * s,
                28.0 * s
            );
            assert!(
                ((x0 + x1 + 1) as f32 / 2.0 - cx * s).abs() <= 1.5
                    && ((y0 + y1 + 1) as f32 / 2.0 - 18.0 * s).abs() <= 1.5,
                "button at {cx}, scale {s}, tabs {tabs}: the fill is centred on the button"
            );
        }
    }
}

/// Parity line 27: Tab reaches a caption button and draws the 2 px accent-hi ring just outside its 32 x 28 box
/// (PT focus-visible:ring-2); a click does not draw it (focus-visible is for the keyboard), at every scaling.
#[test]
fn a_caption_button_reached_by_tab_has_a_2px_accent_ring_and_a_click_has_none() {
    let tab: String = char::from(slint::platform::Key::Tab).into();
    let ring = |p: [u8; 4]| Frame::near(p, ACCENT_HI, 4);
    for s in SCALES {
        let h = start_screen(s);
        h.advance(0);
        h.click(870.0, 18.0);
        h.move_to(500.0, 300.0);
        let f = h.render();
        assert!(
            f.bbox_where((850.0 * s) as u32, 0, f.w, (36.0 * s) as u32, ring)
                .is_none(),
            "scale {s}: a click draws no ring"
        );
        let mut found = None;
        for _ in 0..24 {
            h.key_text(&tab);
            h.advance(0);
            let f = h.render();
            if let Some(b) = f.bbox_where((850.0 * s) as u32, 0, f.w, (36.0 * s) as u32, ring) {
                found = Some(b);
                break;
            }
        }
        let (x0, y0, x1, y1) =
            found.unwrap_or_else(|| panic!("scale {s}: Tab reaches a caption button"));
        let (w, ht) = ((x1 + 1 - x0) as f32, (y1 + 1 - y0) as f32);
        // The ring is the box grown by 2 px on every side.
        assert!(
            (w - 36.0 * s).abs() <= 1.5 && (ht - 32.0 * s).abs() <= 1.5,
            "scale {s}: ring {w} x {ht} px, want {} x {}",
            36.0 * s,
            32.0 * s
        );
    }
}

/// Rule 1324: the pulse watch's grid box (device pixels, fractions kept) is where the grid image is drawn.
#[test]
fn the_pulse_watch_reads_the_grid_box_where_the_image_is_drawn() {
    let h = harness(1.0);
    h.comp.set_sidebar_width(220.0);
    h.comp.set_sidebar_collapsed(false);
    h.advance(0);
    let f = h.render();
    let (x0, y0, x1, y1) = f
        .bbox_where(0, 0, f.w, f.h, is_red)
        .expect("the image is on screen");
    let px = |v: f32| v.round() as u32;
    let (bx, by) = (
        px(h.comp.get_grid_box_x_phx()),
        px(h.comp.get_grid_box_y_phx()),
    );
    let (bw, bh) = (
        px(h.comp.get_grid_box_w_phx()),
        px(h.comp.get_grid_box_h_phx()),
    );
    // The image's first column and row may be blended into the chrome's edge (as in the
    // frozen-width test above); its far edges end exactly where the box does.
    assert!(x0 == bx || x0 == bx + 1, "box x {bx}, image x {x0}");
    assert!(y0 == by || y0 == by + 1, "box y {by}, image y {y0}");
    assert_eq!((x1 + 1, y1 + 1), (bx + bw, by + bh));
    assert_eq!(bw, h.comp.get_grid_phys_width() as u32);
    assert_eq!(bh, h.comp.get_grid_phys_height() as u32);
}
