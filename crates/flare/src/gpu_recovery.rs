//! The GPU device Flare draws with, and what happens when Windows takes it away (issue #380).

use std::cell::{Cell, RefCell};

use crate::backend::Prepared;

struct State {
    gpu: Prepared,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// `--e2e` only: the device is removed inside the next frame.
    static LOSE_IN_FRAME: Cell<bool> = const { Cell::new(false) };
}

/// The device Slint was handed at start.
pub fn adopt(gpu: &Prepared) {
    STATE.with(|s| *s.borrow_mut() = Some(State { gpu: gpu.clone() }));
}

fn remove_device() -> Result<(), String> {
    use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
    use windows::core::Interface;
    STATE.with(|s| {
        let s = s.borrow();
        let gpu = &s.as_ref().ok_or("no GPU device to lose")?.gpu;
        // SAFETY: only the raw D3D12 device is read while the guard lives.
        let hal = unsafe { gpu.device.as_hal::<wgpu::hal::api::Dx12>() }.ok_or("not DX12")?;
        let d5: ID3D12Device5 = hal.raw_device().cast().map_err(|e| e.to_string())?;
        // SAFETY: a plain call on a live device of this process; it removes this device only.
        unsafe { d5.RemoveDevice() };
        Ok(())
    })
}

/// `--e2e` only: loses the device, now or inside the next frame.
pub fn e2e_lose(in_frame: bool, _fail: u32, _cpu: bool) -> Result<(), String> {
    if in_frame {
        LOSE_IN_FRAME.with(|l| l.set(true));
        return Ok(());
    }
    remove_device()
}

/// `BeforeRendering` of the main window.
pub fn before_frame() {
    if LOSE_IN_FRAME.with(|l| l.replace(false)) {
        let _ = remove_device();
    }
}

/// The `gpu.state` probe.
pub fn e2e_state() -> serde_json::Value {
    STATE.with(|s| {
        let s = s.borrow();
        serde_json::json!({ "known": s.is_some(), "generation": u64::from(s.is_some()), "recovering": false })
    })
}
