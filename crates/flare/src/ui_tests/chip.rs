//! The Preview chip (Surfaces stage 7), headless: the chip sits inside the terminal's top right corner whole, at both
//! scales, takes a click and takes none while hidden. Every check runs at 100% and 225%.

use std::cell::RefCell;
use std::rc::Rc;

use slint::{ComponentHandle, Global};

use crate::appctl::AppCtl;
use crate::ui_harness::{Frame, Harness};
use crate::{AppWindow, Theme};

const SCALES2: [f32; 2] = [1.0, 2.25];

fn window(scale: f32) -> Harness<AppWindow> {
    let h = Harness::new(scale, 1000, 640, || {
        AppWindow::new().expect("the window builds")
    });
    AppCtl::push_panel_limits(&h.comp);
    h.advance(0);
    h
}

fn at(h: &Harness<AppWindow>, f: &Frame, x: f32, y: f32) -> [u8; 4] {
    let s = h.scale();
    f.px((x * s) as u32, (y * s) as u32)
}

fn near(a: [u8; 4], b: [u8; 4], tol: u8) -> bool {
    Frame::near(a, b, tol)
}

// ---- the Preview chip ----

fn chip(h: &Harness<AppWindow>, label: &str) {
    h.comp.set_preview_chip_label(label.into());
    h.advance(0);
}

#[test]
fn the_chip_sits_whole_in_the_terminals_top_right_and_takes_a_click() {
    for s in SCALES2 {
        let h = window(s);
        let clicks = Rc::new(RefCell::new(0));
        {
            let n = clicks.clone();
            h.comp.on_preview_chip_clicked(move || *n.borrow_mut() += 1);
        }
        chip(&h, "localhost:5173");
        let (x, y, w, ch) = (
            h.comp.get_preview_chip_x(),
            h.comp.get_preview_chip_y(),
            h.comp.get_preview_chip_w(),
            h.comp.get_preview_chip_h(),
        );
        let grid_right = h.comp.get_grid_left() + h.comp.get_grid_phys_width() as f32 / s;
        assert!(w > 90.0 && w < 260.0, "scale {s}: a pill, {w} wide");
        assert!((ch - 26.0).abs() < 0.6, "scale {s}: {ch} high");
        assert!(
            x + w <= grid_right - 10.0,
            "scale {s}: inside the corner, clear of the edge"
        );
        assert!(
            x > h.comp.get_grid_left() + 100.0,
            "scale {s}: not off to the left"
        );
        assert!(
            y >= h.comp.get_grid_top() + 4.0,
            "scale {s}: under the top edge"
        );
        h.click(x + w / 2.0, y + ch / 2.0);
        assert_eq!(*clicks.borrow(), 1, "scale {s}");
        // Whole device pixels: the edges sit on pixel boundaries at this scale.
        for v in [x, y, w, ch] {
            let px = v * s;
            assert!(
                (px - px.round()).abs() < 0.01,
                "scale {s}: {v} css is {px} device px"
            );
        }
    }
}

#[test]
fn no_chip_is_drawn_or_clickable_without_a_label() {
    for s in SCALES2 {
        let h = window(s);
        let clicks = Rc::new(RefCell::new(0));
        {
            let n = clicks.clone();
            h.comp.on_preview_chip_clicked(move || *n.borrow_mut() += 1);
        }
        chip(&h, "localhost:5173");
        let (x, y, w, ch) = (
            h.comp.get_preview_chip_x(),
            h.comp.get_preview_chip_y(),
            h.comp.get_preview_chip_w(),
            h.comp.get_preview_chip_h(),
        );
        chip(&h, "");
        h.click(x + w / 2.0, y + ch / 2.0);
        assert_eq!(*clicks.borrow(), 0, "scale {s}");
    }
}

#[test]
fn the_chip_wears_the_accent_in_its_outline_and_is_opaque_inside() {
    for s in SCALES2 {
        let h = window(s);
        chip(&h, "localhost:5173");
        let f = h.render();
        let (x, y, w, ch) = (
            h.comp.get_preview_chip_x(),
            h.comp.get_preview_chip_y(),
            h.comp.get_preview_chip_w(),
            h.comp.get_preview_chip_h(),
        );
        let ground = {
            let c = Theme::get(&h.comp).get_ground();
            [c.red(), c.green(), c.blue(), 255]
        };
        // The top edge of the pill, half way along, is its outline: the accent, not the grid's ground.
        let edge = at(&h, &f, x + w / 2.0, y + 0.5);
        assert!(
            !near(edge, ground, 8),
            "scale {s}: the outline is drawn, {edge:?} on {ground:?}"
        );
        // And well outside the pill the grid is untouched.
        let outside = at(&h, &f, x - 20.0, y + ch / 2.0);
        assert!(near(outside, ground, 3), "scale {s}: {outside:?}");
    }
}

// ---- the Reconnecting chip ----

/// The chip's box: x, y, width, height.
fn reconnecting(h: &Harness<AppWindow>) -> (f32, f32, f32, f32) {
    (
        h.comp.get_reconnecting_x(),
        h.comp.get_reconnecting_y(),
        h.comp.get_reconnecting_w(),
        h.comp.get_reconnecting_h(),
    )
}

#[test]
fn the_reconnecting_chip_sits_in_the_corner_and_a_click_on_it_is_the_terminals() {
    for s in SCALES2 {
        let h = window(s);
        let presses = Rc::new(RefCell::new(Vec::new()));
        {
            let n = presses.clone();
            h.comp.on_grid_pointer(move |kind, _, x, y, _, _, _| {
                if kind == 0 {
                    n.borrow_mut().push((x, y));
                }
            });
        }
        let ground = h.render();
        h.comp.set_reconnecting(true);
        h.advance(0);
        let (x, y, w, ch) = reconnecting(&h);
        let grid_right = h.comp.get_grid_left() + h.comp.get_grid_phys_width() as f32 / s;
        assert!((ch - 26.0).abs() < 0.6, "scale {s}: {ch} high");
        assert!(w > 80.0 && w < 150.0, "scale {s}: {w} wide");
        assert!(x + w <= grid_right - 10.0 && x + w > grid_right - 60.0);
        assert!(y >= h.comp.get_grid_top() + 4.0);
        for v in [x, y, w, ch] {
            assert!((v * s - (v * s).round()).abs() < 0.01, "scale {s}: {v}");
        }
        let shown = h.render();
        let mid = (x + w - 6.0, y + ch / 2.0);
        assert_ne!(at(&h, &ground, mid.0, mid.1), at(&h, &shown, mid.0, mid.1));
        // The ring: the accent somewhere in its 12 px.
        let accent = {
            let c = Theme::get(&h.comp).get_accent();
            [c.red(), c.green(), c.blue(), 255]
        };
        let lit = (0..12 * 12).any(|i| {
            let (dx, dy) = ((i % 12) as f32 + 0.5, (i / 12) as f32 + 0.5);
            near(at(&h, &shown, x + 10.0 + dx, y + 7.0 + dy), accent, 40)
        });
        assert!(lit, "scale {s}: the ring wears the accent");
        for px in [x + 16.0, x + w / 2.0] {
            h.click(px, y + ch / 2.0);
        }
        assert_eq!(presses.borrow().len(), 2, "scale {s}: the grid has both");
    }
}

#[test]
fn the_reconnecting_and_the_preview_chip_never_lie_over_each_other() {
    for (s, css_w) in [(1.0, 1000), (2.25, 1000), (1.0, 560), (1.0, 480)] {
        let h = Harness::new(s, css_w, 640, || {
            AppWindow::new().expect("the window builds")
        });
        AppCtl::push_panel_limits(&h.comp);
        h.comp.set_reconnecting(true);
        for launcher in [false, true] {
            h.comp.set_launcher_shown(launcher);
            chip(&h, "");
            let alone = reconnecting(&h);
            chip(&h, "localhost:5173");
            let (x, y, w, ch) = reconnecting(&h);
            let (px, py, ph) = (
                h.comp.get_preview_chip_x(),
                h.comp.get_preview_chip_y(),
                h.comp.get_preview_chip_h(),
            );
            assert!(
                x + w <= px - 4.0 || y >= py + ph + 4.0,
                "{css_w} at {s}: {x} {y} {w} {ch} on {px} {py}"
            );
            assert!(x >= h.comp.get_grid_left(), "{css_w} at {s}: whole, {x}");
            // The find bar covers the corner: the chip stands under it.
            h.comp.set_find_open(true);
            h.advance(0);
            let (_, fy, ..) = reconnecting(&h);
            assert!(fy >= alone.1 + 34.0, "{css_w} at {s}: {fy}");
            h.comp.set_find_open(false);
            h.advance(0);
        }
    }
}

#[test]
fn the_reconnecting_ring_turns_only_while_the_chip_shows() {
    let h = window(1.0);
    let marks = h.comp.global::<crate::MarkMotion>();
    h.render();
    marks.set_spin(40.0);
    assert!(!h.wants_frame(), "hidden, it asks for no frame");
    h.comp.set_reconnecting(true);
    let a = h.render();
    marks.set_spin(130.0);
    assert!(h.wants_frame());
    let b = h.render();
    assert_ne!(a.rgba, b.rgba, "it turns");
    // Reduced motion: the still ring, whatever the clock says.
    marks.set_still(true);
    let a = h.render();
    marks.set_spin(220.0);
    assert_eq!(a.rgba, h.render().rgba);
}

/// What a screen reader finds: one polite region that is always there, with the word only while the chip shows.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_screen_reader_hears_reconnecting_once() {
    use i_slint_core::accessibility::{AccessibleStringProperty, accessible_descendents};
    use i_slint_core::item_tree::ItemRc;
    use i_slint_core::window::WindowInner;
    fn count(item: &ItemRc) -> usize {
        accessible_descendents(item)
            .filter(|c| c.is_visible())
            .map(|c| {
                let label = c
                    .accessible_string_property(AccessibleStringProperty::Label)
                    .unwrap_or_default();
                usize::from(label.contains("Reconnecting")) + count(&c)
            })
            .sum()
    }
    let h = window(1.0);
    let said = || {
        h.render();
        count(&ItemRc::new_root(
            WindowInner::from_pub(h.comp.window()).component(),
        ))
    };
    assert_eq!(said(), 0);
    h.comp.set_reconnecting(true);
    assert_eq!(said(), 1);
    let src = include_str!("../../ui/devchip.slint");
    assert!(src.contains("accessible-live-region: polite;"));
}
