//! Regression rule 1824: a write to the queue of a GPU device that Windows has just taken away does not end Flare. On
//! 2026-12-29 a driver reset came between Flare's look at the device and the frame's first upload. wgpu-core 30.0.1 opens
//! its own command list for an upload with `begin_encoding(..).unwrap()`, before anything else could notice the loss, so
//! the UI thread panicked. Flare's patched copy (`third_party/wgpu-core`) reports the loss instead. Against the upstream
//! crate the tests with an upload panic.
//!
//! Windows only, one process for each test (nextest), and the device goes with no work under way: see
//! `femtovg_device_loss.rs`. `FLARE_TEST_WARP=1` runs this on the CPU adapter of any PC.
#![cfg(windows)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

use femtovg::imgref::Img;
use femtovg::rgb::RGBA8;
use femtovg::{Canvas, Color, ImageFlags, Paint, Path, renderer::WGPURenderer};
use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
use windows::core::Interface;

const SIDE: u32 = 64;

/// A device, and how often wgpu said that it is gone.
struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    said_lost: Arc<AtomicU32>,
}

fn gpu() -> Option<Gpu> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        flags: wgpu::InstanceFlags::from_build_config(),
        backend_options: wgpu::BackendOptions::default(),
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
        display: None,
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: std::env::var_os("FLARE_TEST_WARP").is_some(),
        ..Default::default()
    }));
    let Ok(adapter) = adapter else {
        eprintln!("skipping: no adapter");
        return None;
    };
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
    else {
        eprintln!("skipping: no device");
        return None;
    };
    eprintln!("step: a device on {}", adapter.get_info().name);
    // What the app's own handler does after a loss: nothing (gpu_recovery.rs).
    device.on_uncaptured_error(Arc::new(|_| {}));
    let said_lost = Arc::new(AtomicU32::new(0));
    let n = Arc::clone(&said_lost);
    device.set_device_lost_callback(move |_, _| {
        n.fetch_add(1, SeqCst);
    });
    Some(Gpu {
        instance,
        adapter,
        device,
        queue,
        said_lost,
    })
}

impl Gpu {
    fn texture(&self, usage: wgpu::TextureUsages) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: SIDE,
                height: SIDE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage,
            view_formats: &[],
        })
    }

    fn upload(&self, to: &wgpu::Texture) {
        self.queue.write_texture(
            to.as_image_copy(),
            &[7; (SIDE * SIDE * 4) as usize],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIDE * 4),
                rows_per_image: None,
            },
            to.size(),
        );
    }

    /// Everything the card was given is done, then Windows takes the device. wgpu has not noticed yet.
    fn lose(&self) {
        self.queue.submit([]);
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the work so far ends");
        {
            // SAFETY: only the raw device is used while the guard lives.
            let hal = unsafe { self.device.as_hal::<wgpu::hal::api::Dx12>() }.expect("DX12");
            let d5: ID3D12Device5 = hal.raw_device().cast().expect("ID3D12Device5");
            // SAFETY: a plain call on this test's own live device; it removes this device only.
            unsafe { d5.RemoveDevice() };
        }
        assert_eq!(self.said_lost.load(SeqCst), 0, "wgpu knows nothing yet");
        eprintln!("step: the device is removed");
    }

    /// The loss was told once, so `gpu_recovery` starts, and what comes after it on the dead device is harmless.
    fn told_once_and_dead(&self) {
        assert_eq!(self.said_lost.load(SeqCst), 1, "wgpu said it once");
        let t = self.texture(wgpu::TextureUsages::COPY_DST);
        self.upload(&t);
        self.queue.submit([]);
        for poll in [wgpu::PollType::Poll, wgpu::PollType::wait_indefinitely()] {
            assert!(self.device.poll(poll).is_ok());
        }
        assert_eq!(self.said_lost.load(SeqCst), 1);
    }
}

#[test]
fn an_upload_as_the_first_call_on_a_lost_device_does_not_panic() {
    let Some(g) = gpu() else { return };
    let t = g.texture(wgpu::TextureUsages::COPY_DST);
    g.upload(&t);
    g.lose();
    g.upload(&t);
    g.told_once_and_dead();
}

/// The way of the crash: Slint draws, and an item has a new picture or glyph, which femtovg uploads in the middle of the
/// frame.
#[test]
fn a_picture_uploaded_in_a_frame_that_lost_its_device_does_not_panic() {
    let Some(g) = gpu() else { return };
    let target = g.texture(wgpu::TextureUsages::RENDER_ATTACHMENT);
    let pixels = vec![RGBA8::new(1, 2, 3, 255); 16 * 16];
    let picture = Img::new(pixels.as_slice(), 16, 16);
    let mut c =
        Canvas::new(WGPURenderer::new(g.device.clone(), g.queue.clone())).expect("a canvas");
    c.set_size(SIDE, SIDE, 1.0);
    let old = c.create_image(picture, ImageFlags::empty()).unwrap();
    let frame = |c: &mut Canvas<WGPURenderer>, image| {
        c.clear_rect(0, 0, SIDE, SIDE, Color::rgb(23, 23, 23));
        let mut p = Path::new();
        p.rect(4.0, 4.0, 16.0, 16.0);
        c.fill_path(&p, &Paint::image(image, 4.0, 4.0, 16.0, 16.0, 0.0, 1.0));
        g.queue.submit(c.flush_to_output(&target));
    };
    frame(&mut c, old);
    g.lose();
    c.update_image(old, picture, 0, 0).unwrap();
    let new = c.create_image(picture, ImageFlags::empty()).unwrap();
    frame(&mut c, new);
    frame(&mut c, old);
    drop(c);
    g.told_once_and_dead();
}

/// A buffer that is born mapped is written to the queue when it is unmapped, and wgpu does not ask there whether the
/// device is still valid.
#[test]
fn a_mapped_buffer_let_go_on_a_lost_device_does_not_panic() {
    let Some(g) = gpu() else { return };
    let mapped = || {
        g.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: true,
        })
    };
    let (a, b) = (mapped(), mapped());
    g.lose();
    a.unmap();
    b.unmap();
    g.told_once_and_dead();
}

/// A surface on a window that is never shown. The surface goes first: fields are dropped in order.
struct Screen {
    surface: wgpu::Surface<'static>,
    _window: Window,
}

struct Window(windows_sys::Win32::Foundation::HWND);

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the window was made on this thread and is destroyed once.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0) };
    }
}

impl Gpu {
    fn screen(&self) -> Screen {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WS_POPUP};
        let side = SIDE as i32;
        // SAFETY: a system window class, no parent, menu or parameters. Without WS_VISIBLE it is never on the screen.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                windows_sys::w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                side,
                side,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        let window = Window(hwnd);
        let id = std::num::NonZeroIsize::new(hwnd as isize).expect("a window");
        // SAFETY: `Screen` drops the surface before the window.
        let surface = unsafe {
            self.instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(wgpu::rwh::RawDisplayHandle::Windows(
                        wgpu::rwh::WindowsDisplayHandle::new(),
                    )),
                    raw_window_handle: wgpu::rwh::RawWindowHandle::Win32(
                        wgpu::rwh::Win32WindowHandle::new(id),
                    ),
                })
        }
        .expect("a surface");
        let screen = Screen {
            surface,
            _window: window,
        };
        self.size(&screen);
        screen
    }

    fn size(&self, screen: &Screen) {
        let config = screen
            .surface
            .get_default_config(&self.adapter, SIDE, SIDE)
            .expect("the adapter draws on the window");
        screen.surface.configure(&self.device, &config);
    }
}

/// wgpu may notice the loss after Flare's look at the device and before Slint asks for the frame's buffer: Flare's own
/// `on_submitted_work_done` and the device panel's thread both can. wgpu said "validation error" then. Slint gives up
/// its event loop at that word, so Flare ended. At "lost" it sizes the surface, asks once more and skips the frame.
#[test]
fn a_loss_noticed_just_before_the_frame_is_no_validation_error() {
    let Some(g) = gpu() else { return };
    let screen = g.screen();
    let t = g.texture(wgpu::TextureUsages::COPY_DST);
    g.lose();
    g.upload(&t);
    assert_eq!(g.said_lost.load(SeqCst), 1, "wgpu has noticed");
    for _ in 0..2 {
        let got = screen.surface.get_current_texture();
        assert!(matches!(got, wgpu::CurrentSurfaceTexture::Lost), "{got:?}");
        g.size(&screen);
    }
    drop(screen);
    g.told_once_and_dead();
}

/// The frame has its buffer when the device goes, and nothing was drawn into it: the present clears it first, through
/// the same command list as an upload.
#[test]
fn a_frame_presented_on_a_lost_device_does_not_panic() {
    let Some(g) = gpu() else { return };
    let screen = g.screen();
    let wgpu::CurrentSurfaceTexture::Success(frame) = screen.surface.get_current_texture() else {
        panic!("a healthy device gives a buffer");
    };
    g.lose();
    g.queue.present(frame);
    drop(screen);
    g.told_once_and_dead();
}

/// The terminal's grid is painted before the window is. In a grid of the same size the first call on the lost device is
/// the upload of a new glyph; then comes a new size.
#[test]
fn a_grid_painted_on_a_lost_device_does_not_panic() {
    use flare_render::color::Palette;
    use flare_render::glyph::{FakeGlyphs, GlyphSource};
    use flare_render::metrics::{cell_metrics, grid_dims};
    let Some(g) = gpu() else { return };
    let mut glyphs = FakeGlyphs::new(6, 12);
    let mut painter = flare_render::gpu::GpuPainter::new(&g.device, &g.queue);
    let mut paint = |w: u32, h: u32, text: bool| {
        let m = cell_metrics(&glyphs.font_units(), 1.0);
        let (cols, rows) = grid_dims(w, h, &m);
        let grid = flare_render::sample::sample_grid(cols, rows);
        let mut scene = flare_render::scene::build_scene(&grid, &Palette::pt_default(), &m, w, h);
        if !text {
            scene.glyphs.clear();
        }
        painter.paint_straight(&scene, &mut glyphs);
    };
    paint(120, 60, false);
    g.lose();
    paint(120, 60, true);
    paint(640, 480, true);
    g.told_once_and_dead();
}
