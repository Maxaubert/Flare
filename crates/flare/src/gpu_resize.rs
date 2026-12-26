//! A window's surface that wgpu refused to resize on a healthy device is resized again (rule 1826). Windows and macOS.
//!
//! wgpu waits for the GPU before it sizes a surface, and gives up when another thread submits meanwhile. The device
//! panel's frame thread does that all the time while a phone's picture moves. Slint sizes the surface where Flare cannot
//! stop that thread first, so Flare asks again with the thread held, before the window's next frame. It must be before:
//! a frame drawn at the new size on a surface of the old one is a wgpu error of its own, and ends Flare.
//!
//! The device's error handler asks [`refused`]. On Windows that handler and the list of windows are in `gpu_recovery.rs`,
//! since a lost device comes through the same handler. On macOS they are here ([`watch`], [`follow`]).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use i_slint_core::window::WindowAdapter;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resize {
    /// Every surface has its window's size.
    Fine,
    /// wgpu refused one: it has its old size, and Slint draws at the new one.
    Refused,
    /// [`again`] is at work. Nothing else submits now, so a refusal is a bug.
    Again,
}

thread_local! {
    static RESIZE: Cell<Resize> = const { Cell::new(Resize::Fine) };
    /// Resizes wgpu refused, and the times windows were resized again after that (the `gpu.state` probe).
    static REFUSALS: Cell<u64> = const { Cell::new(0) };
    static REPAIRS: Cell<u64> = const { Cell::new(0) };
}

/// The device's error handler: true when `e` is a refused resize that a second try heals. `retry` must call [`again`].
/// It comes as the next event, and also from a timer that is due at once: on macOS Slint draws from the display link with
/// no event before it, but it runs the due timers first (`apple_display_link.rs` in its winit backend).
pub fn refused(e: &wgpu::Error, retry: fn()) -> bool {
    if !gpu_was_busy(e) || RESIZE.get() == Resize::Again {
        return false;
    }
    log::debug!("a window's surface was not resized: the GPU got new work meanwhile");
    RESIZE.set(Resize::Refused);
    REFUSALS.set(REFUSALS.get() + 1);
    // Slint is in the middle of its resize here, so not now. An error means the event loop is over: nothing is left to
    // draw.
    let _ = slint::invoke_from_event_loop(retry);
    slint::Timer::single_shot(Duration::ZERO, retry);
    true
}

/// `Surface::configure` gave up because another thread submitted while it waited for the GPU. It changed nothing then.
/// Asked by type, so any other error stays what it is.
fn gpu_was_busy(e: &wgpu::Error) -> bool {
    use wgpu::wgc::{error::ContextError, present::ConfigureSurfaceError};
    let wgpu::Error::Validation { source, .. } = e else {
        return false;
    };
    source.downcast_ref::<ContextError>().is_some_and(|c| {
        matches!(
            c.source.downcast_ref(),
            Some(ConfigureSurfaceError::GpuWaitTimeout)
        )
    })
}

/// After a refusal: gives the surface of each of `windows` its window's size once more, with the frame thread held so it
/// cannot fail the same way. Whoever draws next must have called it first; it does nothing when nothing was refused.
pub fn again(windows: impl FnOnce() -> Vec<Rc<dyn WindowAdapter>>) {
    if RESIZE.get() != Resize::Refused {
        return;
    }
    let windows = windows();
    RESIZE.set(Resize::Again);
    let mut resized = false;
    for adapter in windows {
        let window = adapter.window();
        let size = window.size();
        let result = {
            let _held = crate::device_region::hold_submits();
            adapter.renderer().resize(size)
        };
        match result {
            // Slint leaves the surface of a window with no size alone.
            Ok(()) => resized |= size.width > 0 && size.height > 0,
            Err(e) => log::warn!("a window's surface was not resized: {e}"),
        }
        window.request_redraw();
    }
    RESIZE.set(Resize::Fine);
    if resized {
        REPAIRS.set(REPAIRS.get() + 1);
    }
}

/// Resizes that were refused, and repairs that resized a window. One repair may answer several refusals.
#[cfg(any(windows, test))]
pub fn counts() -> (u64, u64) {
    (REFUSALS.get(), REPAIRS.get())
}

#[cfg(target_os = "macos")]
pub use mac::{before_frame, follow, watch};

/// The handler and the windows on macOS, where no device is ever replaced.
#[cfg(target_os = "macos")]
mod mac {
    use std::cell::RefCell;
    use std::rc::{Rc, Weak};
    use std::sync::Arc;

    use i_slint_core::window::{WindowAdapter, WindowInner};

    thread_local! {
        static WINDOWS: RefCell<Vec<Weak<dyn WindowAdapter>>> = const { RefCell::new(Vec::new()) };
    }

    /// Puts Flare's handler on the device Slint draws with. Any other error still panics, as in wgpu's own handler.
    pub fn watch(device: &wgpu::Device) {
        // untimed: it looks at the error's type, sets a flag and posts
        device.on_uncaptured_error(Arc::new(|e| {
            if !super::refused(&e, before_frame) {
                log::error!("a wgpu error is fatal");
                panic!("wgpu error: {e}\n");
            }
        }));
    }

    /// A window whose surface must be resized again after a refusal. Its event filter calls [`before_frame`] for every
    /// event: Slint draws at a `RedrawRequested`, but also when the window is no longer hidden.
    pub fn follow(window: &slint::Window) {
        let adapter = WindowInner::from_pub(window).window_adapter();
        WINDOWS.with(|w| {
            let mut w = w.borrow_mut();
            w.retain(|a| a.strong_count() > 0);
            w.push(Rc::downgrade(&adapter));
        });
    }

    /// Before Slint may draw: a look at one flag, unless a resize was refused.
    pub fn before_frame() {
        super::again(|| WINDOWS.with(|w| w.borrow().iter().filter_map(Weak::upgrade).collect()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use wgpu::wgc::{error::ContextError, present::ConfigureSurfaceError as E};

    fn error(source: E) -> wgpu::Error {
        let description = source.to_string();
        wgpu::Error::Validation {
            source: Box::new(ContextError {
                fn_ident: "Surface::configure",
                source: Box::new(source),
                label: String::new(),
            }),
            description,
        }
    }

    /// Rule 1826: only the one refusal that a second try heals is let through. Every other error still ends Flare.
    #[test]
    fn only_a_resize_refused_for_a_busy_gpu_is_tried_again() {
        assert!(gpu_was_busy(&error(E::GpuWaitTimeout)));
        assert!(!gpu_was_busy(&error(E::ZeroArea)));
        assert!(!gpu_was_busy(&error(E::PreviousOutputExists)));
        // The words alone do not count.
        let words: Box<dyn std::error::Error + Send + Sync> = E::GpuWaitTimeout.to_string().into();
        assert!(!gpu_was_busy(&wgpu::Error::Validation {
            source: words,
            description: E::GpuWaitTimeout.to_string(),
        }));
        // Refused in the middle of the guarded second try: a bug, so the handler must panic.
        RESIZE.set(Resize::Again);
        assert!(!refused(&error(E::GpuWaitTimeout), || {}));
        assert_eq!(counts(), (0, 0));
    }

    /// Rule 1826: on macOS a frame may come with no event before it, right after Slint ran its due timers. The second try
    /// must be one of them.
    #[test]
    fn the_second_try_is_a_timer_that_is_due_at_once() {
        thread_local!(static TRIED: Cell<u32> = const { Cell::new(0) });
        assert!(refused(&error(E::GpuWaitTimeout), || TRIED.set(TRIED.get() + 1)));
        assert_eq!(TRIED.get(), 0, "not in the middle of Slint's own resize");
        slint::platform::update_timers_and_animations();
        assert_eq!(TRIED.get(), 1);
    }

    /// Rule 1826: a repair is counted only when a window was resized, or the e2e scenario `deviceResize` would take one
    /// that never happened for a proof.
    #[test]
    fn a_repair_with_no_window_to_resize_is_not_counted() {
        let window = |w, h| {
            let m = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            m.set_size(slint::PhysicalSize::new(w, h));
            m as Rc<dyn WindowAdapter>
        };
        let busy = || assert!(refused(&error(E::GpuWaitTimeout), || {}));
        again(|| panic!("nothing was refused"));

        busy();
        // Each window gets a new surface anyway (a new device is on its way), or there is none.
        again(Vec::new);
        assert_eq!((counts(), RESIZE.get()), ((1, 0), Resize::Fine));

        busy();
        again(|| vec![window(0, 0)]);
        assert_eq!((counts(), RESIZE.get()), ((2, 0), Resize::Fine));

        busy();
        busy();
        again(|| vec![window(300, 200), window(0, 0)]);
        assert_eq!((counts(), RESIZE.get()), ((4, 1), Resize::Fine));
    }
}
