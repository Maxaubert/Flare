//! A logo that turns moves nothing else in its tab (rule 2213). The card is clipped to its round corners, so the GPU
//! renderer draws it into a picture of its own first and takes that picture's place and size from everything inside.
//! Slint 1.18.1 adds up a turned item's bounds in the wrong order, so the picture began at another part of a pixel in
//! each frame and the text shook. The software renderer turns nothing, so this draws with Slint's own GPU renderer into
//! a texture. Windows only: Flare has that crate there alone, and the logo's file is the same on macOS.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use i_slint_renderer_femtovg::wgpu::FemtoVGWGPURenderer;
use slint::platform::{Platform, Renderer, WindowAdapter, WindowEvent};
use slint::{
    ComponentHandle, ModelRc, PhysicalSize, Rgba8Pixel, SharedPixelBuffer, VecModel, Window,
};

use crate::{MarkMotion, TabRow, TabSidebarPreview};

struct GpuWindow {
    window: Window,
    renderer: FemtoVGWGPURenderer,
    size: Cell<PhysicalSize>,
}

impl WindowAdapter for GpuWindow {
    fn window(&self) -> &Window {
        &self.window
    }

    fn size(&self) -> PhysicalSize {
        self.size.get()
    }

    fn renderer(&self) -> &dyn Renderer {
        &self.renderer
    }
}

struct GpuPlatform(Rc<GpuWindow>);

impl Platform for GpuPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

fn gpu_window() -> Option<Rc<GpuWindow>> {
    let instance = wgpu::Instance::default();
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .ok()?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
    let renderer = FemtoVGWGPURenderer::new(instance, device, queue).expect("a renderer");
    Some(Rc::new_cyclic(|w: &Weak<GpuWindow>| GpuWindow {
        window: Window::new(w.clone()),
        renderer,
        size: Cell::new(PhysicalSize::new(700, 500)),
    }))
}

type Shot = SharedPixelBuffer<Rgba8Pixel>;

/// How many pixels differ in the box from (`x0`, `y0`) to (`x1`, `y1`), in css px.
fn differ(a: &Shot, b: &Shot, scale: f32, (x0, y0, x1, y1): (f32, f32, f32, f32)) -> usize {
    let at = |v: f32| (v * scale).round() as usize;
    let (w, a, b) = (a.width() as usize, a.as_slice(), b.as_slice());
    (at(y0)..at(y1))
        .flat_map(|y| (at(x0)..at(x1)).map(move |x| y * w + x))
        .filter(|&i| a[i] != b[i])
        .count()
}

#[test]
fn a_turning_logo_moves_nothing_else_in_its_tab() {
    let Some(win) = gpu_window() else {
        eprintln!("skipping: no wgpu adapter");
        return;
    };
    slint::platform::set_platform(Box::new(GpuPlatform(win.clone()))).expect("the platform");
    let ui = TabSidebarPreview::new().expect("the preview builds");
    ui.show().expect("shown");
    let g = ui.global::<MarkMotion>();
    // Few angles and scales: a machine with no graphics card draws each frame on its CPU.
    for scale in [1.0_f32, 1.5, 2.25] {
        win.size.set(PhysicalSize::new(
            (700.0 * scale) as u32,
            (500.0 * scale) as u32,
        ));
        win.window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        win.window.dispatch_event(WindowEvent::Resized {
            size: slint::LogicalSize::new(700.0, 500.0),
        });
        // 2 is the turn that fades (Codex's own), 5 the plain turn. An offline computer's tab is drawn a second time
        // as one picture for its dimmed look, so it is tried too.
        for (motion, away) in [(2, false), (5, false), (2, true)] {
            ui.set_rows(ModelRc::new(VecModel::from(vec![TabRow {
                id: "t0".into(),
                label: "Dashboard-react".into(),
                folder: "~\\Documents\\work\\site".into(),
                active: true,
                kept: true,
                prog: -1.0,
                agent: 2,
                motion,
                mark_kind: 1,
                mark_state: 1,
                away,
                ..TabRow::default()
            }])));
            let shot = |deg: f32| {
                g.set_spin_fade(deg);
                g.set_turn(deg);
                win.window.take_snapshot().expect("a frame")
            };
            let rest = shot(0.0);
            let mut turned = false;
            for deg in [45.0, 100.0, 214.0] {
                let now = shot(deg);
                let said = format!("{deg} degrees, motion {motion}, away {away}, scale {scale}");
                // The card is 8 to 212 px across and 50 to 96 down; its icon band is the first 46 px.
                let text = differ(&rest, &now, scale, (54.0, 50.0, 212.0, 96.0));
                assert_eq!(text, 0, "the name, folder and ring stand still at {said}");
                // Beyond the logo's own reach the band stands still too.
                let foot = differ(&rest, &now, scale, (8.0, 88.0, 54.0, 96.0));
                assert_eq!(foot, 0, "the card's foot stands still at {said}");
                turned |= differ(&rest, &now, scale, (18.0, 60.0, 44.0, 86.0)) > 0;
            }
            assert!(
                turned,
                "the logo itself turns (motion {motion}, scale {scale})"
            );
        }
    }
}
