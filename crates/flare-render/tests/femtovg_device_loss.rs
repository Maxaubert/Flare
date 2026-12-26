//! Regression rule 1824: a GPU device that Windows takes away inside a frame does not end Flare. femtovg 0.27.0 makes
//! its viewport buffer with `create_buffer_init`, which panics on a dead device where no error handler can stop it.
//! Flare's patched copy (`third_party/femtovg`, change 3) writes the buffer by hand. Against the upstream crate this
//! test panics. Windows only: Metal has no call to remove a device. Direct3D 12 shares one device per adapter in a
//! process, so this needs a process of its own: one test in this file, and nextest.
//!
//! The device goes with no work under way. A removed device says every fence is done, so wgpu frees what the last frame
//! uses, and Windows' CPU adapter (WARP) is still drawing with it on its own threads: an access violation when the queue
//! goes. CI has no GPU and hit it. The app has its own guard for that (`keep_if_cpu` in `gpu_recovery.rs`).
//! `FLARE_TEST_WARP=1` runs this on the CPU adapter of any PC. The steps on stderr say where a crash was.
#![cfg(windows)]

use std::sync::Arc;

use femtovg::{Canvas, Color, Paint, Path, renderer::WGPURenderer};
use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
use windows::core::Interface;

const W: u32 = 320;
const H: u32 = 240;

fn target(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("femtovg device loss target"),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    })
}

/// One frame the way Slint flushes it: the clear, then an item. `size` makes femtovg write a new viewport buffer.
fn frame(c: &mut Canvas<WGPURenderer>, q: &wgpu::Queue, t: &wgpu::Texture, size: (u32, u32)) {
    c.set_size(size.0, size.1, 1.0);
    c.clear_rect(0, 0, W, H, Color::rgb(23, 23, 23));
    q.submit(c.flush_to_output(t));
    let mut p = Path::new();
    p.rounded_rect(20.0, 20.0, 100.0, 40.0, 6.0);
    c.fill_path(&p, &Paint::color(Color::rgb(217, 119, 87)));
    q.submit(c.flush_to_output(t));
}

#[test]
fn a_device_lost_inside_a_frame_does_not_panic() {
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
        return;
    };
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
    else {
        eprintln!("skipping: no device");
        return;
    };
    let info = adapter.get_info();
    eprintln!(
        "step: a device on {} ({:?}, driver {})",
        info.name, info.device_type, info.driver
    );
    // What the app's own handler does after a loss: nothing (gpu_recovery.rs).
    device.on_uncaptured_error(Arc::new(|_| {}));
    let t = target(&device);
    let mut canvas =
        Canvas::new(WGPURenderer::new(device.clone(), queue.clone())).expect("a canvas");
    frame(&mut canvas, &queue, &t, (W, H));
    eprintln!("step: the first frame is submitted");
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the first frame ends");
    eprintln!("step: the first frame is done");
    {
        // SAFETY: only the raw device is used while the guard lives.
        let hal = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }.expect("DX12");
        let d5: ID3D12Device5 = hal.raw_device().cast().expect("ID3D12Device5");
        // SAFETY: a plain call on this test's own live device; it removes this device only.
        unsafe { d5.RemoveDevice() };
    }
    eprintln!("step: the device is removed");
    frame(&mut canvas, &queue, &t, (W - 10, H - 10));
    eprintln!("step: a frame in a new size on the lost device");
    frame(&mut canvas, &queue, &t, (W, H));
    eprintln!("step: one more frame");
    drop(canvas);
    eprintln!("step: the canvas is gone");
    drop((t, queue, device));
    eprintln!("step: the device is let go");
}
