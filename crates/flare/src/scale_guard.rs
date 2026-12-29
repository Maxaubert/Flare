//! A window whose scale changes and whose size in pixels does not (a maximised window as the screen's scale changes, or
//! as a screen wakes with another one). Slint 1.18.1 takes the new scale and keeps the old logical size until a new size
//! comes (a TODO in its winit window), and Windows sends none when the pixels stay the same. At a larger scale it then
//! lays out more than the window holds: with the GPU the window's right and bottom are cut off, with the software
//! renderer the next frame ends the app ("buffer ... is too small"). So each window is told its size at its new scale.
//! Look at that TODO at every Slint update: when `slint_alone_keeps_the_old_layout` fails, this can go.

use i_slint_core::item_tree::ItemRc;
use i_slint_core::items::WindowItem;
use i_slint_core::lengths::LogicalLength;
use i_slint_core::window::WindowInner;
use slint::platform::WindowEvent as SlintEvent;
use slint::winit_030::winit::event::WindowEvent;

/// For a window's winit hook, before Slint hears of the event.
pub fn follow(w: &slint::Window, ev: &WindowEvent) {
    if let WindowEvent::ScaleFactorChanged { scale_factor, .. } = ev {
        at_scale(w, *scale_factor as f32);
    }
}

fn at_scale(w: &slint::Window, scale: f32) {
    // Slint does not follow the system's scale then.
    if !scale.is_finite() || scale <= 0.0 || std::env::var_os("SLINT_SCALE_FACTOR").is_some() {
        return;
    }
    let size = w.size();
    w.dispatch_event(SlintEvent::ScaleFactorChanged {
        scale_factor: scale,
    });
    if size.width > 0 && size.height > 0 {
        // Only the layout. Slint's own `Resized` also sizes the surface, which waits for the graphics card without a
        // limit (rule 2034), and the surface has its size already.
        let size = size.to_logical(scale);
        let root = WindowInner::from_pub(w).try_component();
        if let Some(item) = root.and_then(|c| ItemRc::new_root(c).downcast::<WindowItem>()) {
            let item = item.as_pin_ref();
            item.width.set(LogicalLength::new(size.width));
            item.height.set(LogicalLength::new(size.height));
        }
    }
}

#[cfg(test)]
mod tests {
    use slint::ComponentHandle;

    use super::*;
    use crate::AppWindow;
    use crate::ui_harness::Harness;

    fn window() -> Harness<AppWindow> {
        Harness::new(1.0, 1000, 640, || AppWindow::new().unwrap())
    }

    #[test]
    #[should_panic(expected = "too small to handle a window of size")]
    fn slint_alone_keeps_the_old_layout() {
        let h = window();
        h.comp
            .window()
            .dispatch_event(SlintEvent::ScaleFactorChanged { scale_factor: 2.25 });
        h.render();
    }

    #[test]
    fn a_window_whose_scale_alone_changes_is_drawn_at_its_size() {
        let h = window();
        for scale in [2.25, 1.0, 1.5, 0.5] {
            at_scale(h.comp.window(), scale);
            assert_eq!(h.comp.window().size(), slint::PhysicalSize::new(1000, 640));
            assert_eq!(h.comp.window().scale_factor(), scale);
            h.render();
        }
    }

    #[test]
    fn a_scale_that_is_none_changes_nothing() {
        let h = window();
        for scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            at_scale(h.comp.window(), scale);
            assert_eq!(h.comp.window().scale_factor(), 1.0);
        }
    }
}
