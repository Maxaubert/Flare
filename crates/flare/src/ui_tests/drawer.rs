//! The second shell's drawer in the window, headless and with no controller: nothing of it while closed, no gap and no
//! overlap between the terminal, the drawer and the plugin's bar at every scale, its height on a high and a low page
//! against `shell_drawer::clamp_height`, the drag of its edge with the one fit after it, and the line that says it has
//! the keyboard.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::ComponentHandle;
use slint::platform::PointerEventButton;

use crate::AppWindow;
use crate::appctl::AppCtl;
use crate::shell_drawer::{DRAWER_INITIAL, DRAWER_MIN, clamp_height};
use crate::ui_harness::{Frame, Harness, SCALES};

const LEFT: PointerEventButton = PointerEventButton::Left;
/// `Theme.accent`.
const ACCENT: [u8; 4] = [0xfe, 0x8f, 0x34, 255];

/// A window with the sidebar, one tab's terminal in front, and the limits handed over as `AppCtl::new` does.
fn window(scale: f32) -> Harness<AppWindow> {
    let h = Harness::new(scale, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    AppCtl::push_panel_limits(&h.comp);
    AppCtl::push_drawer_limits(&h.comp);
    h.comp.set_has_tabs(true);
    h.comp.set_layout_vertical(true);
    h.comp.set_front_kind(0);
    h.advance(0);
    h
}

fn open(h: &Harness<AppWindow>) {
    h.comp.set_drawer_open(true);
    h.advance(0);
}

/// A css length in device pixels.
fn px(h: &Harness<AppWindow>, css: f32) -> i32 {
    (css * h.scale()).round() as i32
}

/// What the maths says the drawer takes of the page, in device pixels.
fn want(h: &Harness<AppWindow>, wanted: f32) -> i32 {
    px(h, clamp_height(wanted, h.comp.get_drawer_page_h()))
}

/// The terminal, the drawer and the page's foot (or the plugin's bar) meet, and are as wide as each other.
fn assert_stacked(h: &Harness<AppWindow>, at: &str) {
    let c = &h.comp;
    let terminal_foot = px(h, c.get_grid_top()) + c.get_grid_phys_height();
    let edge = px(h, c.get_drawer_edge_y());
    assert!(
        (terminal_foot - edge).abs() <= 1,
        "{at}: the terminal ends at {terminal_foot}, the drawer starts at {edge}"
    );
    let grid_top = px(h, c.get_drawer_top());
    assert!(
        (grid_top - edge - px(h, c.get_drawer_edge_h())).abs() <= 1,
        "{at}: the drawer's grid starts right under its edge"
    );
    let foot = grid_top + c.get_drawer_phys_height();
    let page_foot = px(h, c.get_grid_top() + c.get_drawer_page_h());
    assert!(
        (foot - page_foot).abs() <= 1,
        "{at}: the drawer ends at {foot}, the page at {page_foot}"
    );
    if c.get_bar_shown() {
        let bar = px(h, c.get_bar_web_y()) - c.get_hair_phys();
        assert!((foot - bar).abs() <= 1, "{at}: the bar starts at {bar}");
    }
    assert_eq!(c.get_drawer_phys_width(), c.get_grid_phys_width(), "{at}");
    assert_eq!(px(h, c.get_drawer_left()), px(h, c.get_grid_left()), "{at}");
}

#[test]
fn closed_it_takes_no_pixel_and_the_terminal_keeps_its_size() {
    for s in SCALES {
        let h = window(s);
        let c = &h.comp;
        let height = c.get_grid_phys_height();
        assert_eq!(
            height,
            px(&h, c.get_drawer_page_h()),
            "scale {s}: all of it"
        );
        let before = h.render();
        c.set_drawer_h(400.0);
        c.set_drawer_keys(true);
        h.advance(0);
        assert!(!c.get_drawer_shown());
        assert_eq!(c.get_drawer_phys_height(), 0, "scale {s}");
        assert_eq!(c.get_grid_phys_height(), height, "scale {s}");
        assert!(h.render().rgba == before.rgba, "scale {s}: a pixel changed");
        // Open, but a page or the start screen is in front.
        open(&h);
        assert!(c.get_drawer_shown());
        for kind in [1, 2] {
            c.set_front_kind(kind);
            h.advance(0);
            assert!(!c.get_drawer_shown(), "scale {s}, front kind {kind}");
            assert_eq!(c.get_grid_phys_height(), height, "scale {s}");
        }
    }
}

#[test]
fn open_it_leaves_no_gap_and_no_overlap_beside_the_panel_and_over_the_bar() {
    for s in SCALES {
        for panel in [false, true] {
            for bar in [0.0f32, 48.0] {
                let h = window(s);
                h.comp.set_panel_open(panel);
                h.comp.set_panel_note("Opening".into());
                h.comp.set_bar_h(bar);
                open(&h);
                let at = format!("scale {s}, panel {panel}, bar {bar}");
                assert_eq!(h.comp.get_panel_shown(), panel, "{at}");
                assert_eq!(h.comp.get_bar_shown(), bar > 0.0, "{at}");
                assert_eq!(px(&h, h.comp.get_drawer_slot_h()), want(&h, DRAWER_INITIAL));
                assert_stacked(&h, &at);
            }
        }
    }
}

#[test]
fn a_lower_page_shrinks_it_by_the_same_maths_and_gives_the_height_back() {
    for s in SCALES {
        let h = window(s);
        h.comp.set_drawer_h(300.0);
        open(&h);
        let full = h.comp.get_drawer_slot_h();
        assert_eq!(px(&h, full), px(&h, 300.0), "scale {s}");
        // The plugin's bar takes the page away, down to less than the terminal keeps for itself.
        for bar in [100.0f32, 200.0, 330.0, 400.0, 460.0, 600.0] {
            h.comp.set_bar_h(bar);
            h.advance(0);
            let at = format!("scale {s}, bar {bar}");
            let got = px(&h, h.comp.get_drawer_slot_h());
            let maths = want(&h, 300.0);
            assert!((got - maths).abs() <= 1, "{at}: {got}, maths {maths}");
            assert_eq!(h.comp.get_drawer_shown(), got > 0, "{at}");
        }
        assert!(!h.comp.get_drawer_shown(), "scale {s}: no room at all");
        h.comp.set_bar_h(0.0);
        h.advance(0);
        assert_eq!(h.comp.get_drawer_slot_h(), full, "scale {s}");
    }
}

/// What the drag tells the outside: the fits of the terminal and of the drawer, and the heights to keep. A height to
/// keep is given back to the window, as the controller does.
struct Told {
    terminal: Rc<Cell<u32>>,
    drawer: Rc<Cell<u32>>,
    kept: Rc<RefCell<Vec<f32>>>,
}

fn listen(h: &Harness<AppWindow>) -> Told {
    let told = Told {
        terminal: Rc::default(),
        drawer: Rc::default(),
        kept: Rc::default(),
    };
    let n = told.terminal.clone();
    h.comp.on_grid_resized(move |_, _, _| n.set(n.get() + 1));
    let n = told.drawer.clone();
    h.comp.on_drawer_resized(move |_, _| n.set(n.get() + 1));
    let kept = told.kept.clone();
    let weak = h.comp.as_weak();
    h.comp.on_drawer_released(move |height| {
        kept.borrow_mut().push(height);
        if let Some(c) = weak.upgrade() {
            c.set_drawer_h(height);
        }
    });
    h.advance(0);
    told
}

/// A point on the drawer's edge.
fn edge(h: &Harness<AppWindow>) -> (f32, f32) {
    (h.comp.get_drawer_left() + 200.0, h.comp.get_drawer_edge_y())
}

#[test]
fn the_edge_follows_the_pointer_inside_its_limits_and_both_grids_wait_for_the_release() {
    for s in [1.0f32, 1.5, 2.25, 3.0] {
        let h = window(s);
        open(&h);
        let told = listen(&h);
        let c = &h.comp;
        let base = (told.terminal.get(), told.drawer.get());
        let sizes = || (c.get_grid_phys_height(), c.get_drawer_phys_height());
        let (rest, slot) = (sizes(), c.get_drawer_slot_h());
        let (x, y) = edge(&h);
        h.move_to(x, y);
        h.press(x, y, LEFT);
        h.advance(0);
        assert!(c.get_drawer_splitting(), "scale {s}");
        // Higher, past the highest, past the lowest, and to a height in between.
        for (dy, height) in [
            (-100.0f32, slot + 100.0),
            (-5000.0, 5000.0),
            (5000.0, 0.0),
            (-60.0, slot + 60.0),
        ] {
            h.move_to(x, y + dy);
            h.advance(0);
            let got = px(&h, c.get_drawer_visible_h());
            let maths = want(&h, height);
            assert!(
                (got - maths).abs() <= 1,
                "scale {s}, moved {dy}: {got}, maths {maths}"
            );
            let foot = c.get_drawer_edge_y() + c.get_drawer_visible_h();
            let page_foot = c.get_grid_top() + c.get_drawer_page_h();
            assert!(
                (foot - page_foot).abs() <= 1.0,
                "scale {s}: it stays at the foot"
            );
            assert_eq!(sizes(), rest, "scale {s}: both grids are held");
            assert_eq!((told.terminal.get(), told.drawer.get()), base, "scale {s}");
        }
        let dragged = c.get_drawer_visible_h();
        h.release(x, y - 60.0, LEFT);
        h.advance(0);
        h.advance(0);
        assert!(!c.get_drawer_splitting(), "scale {s}");
        assert_eq!(*told.kept.borrow(), [dragged], "scale {s}");
        assert!((c.get_drawer_slot_h() - dragged).abs() <= 1.0, "scale {s}");
        assert_eq!(
            (told.terminal.get(), told.drawer.get()),
            (base.0 + 1, base.1 + 1),
            "scale {s}: one fit each"
        );
        assert_stacked(&h, &format!("scale {s}, after the drag"));
        // A move after the release drags nothing.
        h.move_to(x, y - 150.0);
        h.advance(0);
        assert!((c.get_drawer_visible_h() - dragged).abs() <= 1.0);
    }
}

#[test]
fn a_press_that_never_moved_keeps_the_height_a_low_page_hides() {
    let h = window(1.0);
    h.comp.set_drawer_h(400.0);
    h.comp.set_bar_h(160.0);
    open(&h);
    assert!(h.comp.get_drawer_slot_h() < 400.0, "the page is too low");
    let told = listen(&h);
    let (x, y) = edge(&h);
    h.click(x, y);
    h.advance(0);
    assert!(told.kept.borrow().is_empty());
    h.comp.set_bar_h(0.0);
    h.advance(0);
    assert_eq!(h.comp.get_drawer_slot_h(), 400.0);
}

#[test]
fn the_edge_is_taken_by_the_left_button_only() {
    let h = window(1.0);
    open(&h);
    let told = listen(&h);
    let (x, y) = edge(&h);
    h.move_to(x, y);
    h.press(x, y, PointerEventButton::Right);
    h.move_to(x, y - 80.0);
    h.advance(0);
    assert!(!h.comp.get_drawer_splitting());
    h.release(x, y - 80.0, PointerEventButton::Right);
    assert!(told.kept.borrow().is_empty());
}

#[test]
fn every_lost_release_lets_go_of_the_edge() {
    for s in [1.0f32, 2.25] {
        let h = window(s);
        open(&h);
        let told = listen(&h);
        let c = &h.comp;
        let take = || {
            let (x, y) = edge(&h);
            h.move_to(x, y);
            h.press(x, y, LEFT);
            h.move_to(x, y - 40.0);
            h.advance(0);
            assert!(c.get_drawer_splitting(), "scale {s}");
            assert!(crate::window::splitting(c), "the window holds the leave");
            (x, y - 40.0)
        };
        // The pointer leaves the window.
        take();
        h.leave();
        h.advance(0);
        assert!(!c.get_drawer_splitting(), "scale {s}: the pointer left");
        assert_eq!(told.kept.borrow().len(), 1);
        // The window's own hook, called at every left release wherever the pointer is.
        let at = take();
        c.invoke_end_splitter();
        h.advance(0);
        assert!(!c.get_drawer_splitting(), "scale {s}");
        assert!(!crate::window::splitting(c));
        assert_eq!(told.kept.borrow().len(), 2);
        h.release(at.0, at.1, LEFT);
        // The drawer is hidden under the pointer: nothing is kept.
        let at = take();
        c.set_drawer_open(false);
        h.advance(0);
        assert!(!c.get_drawer_splitting(), "scale {s}: hidden");
        h.release(at.0, at.1, LEFT);
        h.advance(0);
        assert_eq!(told.kept.borrow().len(), 2);
        // With no edge held the hook says nothing.
        c.invoke_end_splitter();
        assert_eq!(told.kept.borrow().len(), 2);
    }
}

#[test]
fn a_height_below_the_least_draws_the_least() {
    let h = window(1.0);
    h.comp.set_drawer_h(10.0);
    open(&h);
    assert_eq!(h.comp.get_drawer_slot_h(), DRAWER_MIN);
}

#[test]
fn the_accent_line_is_there_only_with_the_keys_and_moves_nothing() {
    for s in SCALES {
        let h = window(s);
        open(&h);
        let c = &h.comp;
        let sizes = || (c.get_grid_phys_height(), c.get_drawer_phys_height());
        let rest = sizes();
        let accent_rows = |f: &Frame| -> i32 {
            let x = px(&h, c.get_drawer_left() + 300.0) as u32;
            let top = px(&h, c.get_drawer_edge_y());
            (top - 6..top + 12)
                .filter(|y| Frame::near(f.px(x, *y as u32), ACCENT, 3))
                .count() as i32
        };
        assert_eq!(accent_rows(&h.render()), 0, "scale {s}: without the keys");
        c.set_drawer_keys(true);
        h.advance(0);
        let line = accent_rows(&h.render());
        assert_eq!(line, px(&h, c.get_drawer_edge_h()), "scale {s}");
        assert!((line - px(&h, 2.0)).abs() <= 1, "scale {s}: 2 px");
        assert_eq!(sizes(), rest, "scale {s}");
        c.set_drawer_keys(false);
        h.advance(0);
        assert_eq!(accent_rows(&h.render()), 0, "scale {s}");
    }
}
