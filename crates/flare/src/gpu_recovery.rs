//! Flare keeps running when Windows takes its GPU device away (issue #380, rule 1824). Windows only.
//!
//! A driver update or a driver reset removes every program's Direct3D device. wgpu then drops most errors in silence
//! and panics on the next one it calls a validation error, and Slint keeps the dead device for good. So Flare makes a
//! new device on a worker and hands it to Slint's renderer in the SAME window. The tabs, the shells and the web views
//! are not touched.
//!
//! - **Seen** by three things: a fence that Windows completes when the device goes (an idle window sees it at once),
//!   wgpu's own callbacks, and a look at the device before each frame.
//! - **Held back**: while the device is gone no frame reaches Slint ([`hold_frame`]). A draw on a dead device panics
//!   where no handler can stop it. The old picture stays up meanwhile.
//! - **Tried again** with a growing pause ([`pause`]) on the worker, so neither a missing adapter nor one loss after
//!   another spins the CPU.
//! - **The CPU adapter** (WARP) is all Windows has in the middle of a driver install. Flare draws on it and goes back
//!   to the real GPU when that is there again.
//!
//! Slint has no public call to change the device of a live window. [`renderer_of`] reaches its renderer with a cast, so
//! `i-slint-core` and `i-slint-renderer-femtovg` are pinned to Slint's exact version. Read that function again at every
//! Slint update.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::time::{Duration, Instant};

use i_slint_core::graphics::RequestedGraphicsAPI;
use i_slint_core::renderer::Renderer;
use i_slint_core::window::{WindowAdapter, WindowInner};
use i_slint_renderer_femtovg::wgpu::WGPUBackend;
use i_slint_renderer_femtovg::{FemtoVGRenderer, FemtoVGRendererExt};
use serde_json::Value;
use slint::wgpu_30::WGPUConfiguration;
use slint::winit_030::WinitWindowAccessor;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FENCE_FLAG_NONE, ID3D12Device, ID3D12Device5, ID3D12Fence,
};
use windows::core::Interface;

use crate::backend::{AlphaPlan, Prepared};

/// The generation of the device Slint was handed at start. Slint gives every new window that one, for good.
const FIRST: u64 = 1;
/// A loss this long after the last recovery is a new event: the first try comes at once.
const QUIET: Duration = Duration::from_secs(10);
/// The first and the longest pause between looks for a real GPU while Flare draws on the CPU adapter.
const REAL_GPU_FIRST: Duration = Duration::from_secs(5);
const REAL_GPU_MAX: Duration = Duration::from_secs(60);

/// What Slint 1.18.1 makes every window's surface with on Windows (`window_attributes` in its winit backend starts from
/// `with_transparent(true)`, and only a menu bar changes that). The new surface must be the same kind, so it keeps the
/// alpha mode the first one had.
const TRANSPARENT: bool = true;

/// The newest generation that is known to be lost. Any thread writes it; an old device's late word changes nothing.
static LOST: AtomicU64 = AtomicU64::new(0);
/// The generation in use, for the threads.
static CURRENT: AtomicU64 = AtomicU64::new(0);
/// `--e2e` only: builds that must still fail, and whether the next one takes the CPU adapter.
static E2E_FAIL: AtomicU32 = AtomicU32::new(0);
static E2E_CPU: AtomicBool = AtomicBool::new(false);

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// True inside [`fit`].
    static FITTING: Cell<bool> = const { Cell::new(false) };
    /// `--e2e` only: the device is removed inside the next frame.
    static LOSE_IN_FRAME: Cell<bool> = const { Cell::new(false) };
}

/// The device in use. Dropping it ends its watch thread.
struct Current {
    gpu: Prepared,
    generation: u64,
    cpu: bool,
    fence: Option<ID3D12Fence>,
}

impl Drop for Current {
    fn drop(&mut self) {
        if let Some(f) = &self.fence {
            // SAFETY: a plain call on a live fence of ours; it wakes the thread that waits for this value.
            let _ = unsafe { f.Signal(u64::MAX) };
        }
    }
}

/// One window Slint draws on the GPU: which device it has now.
struct Fitted {
    adapter: Weak<dyn WindowAdapter>,
    generation: u64,
}

struct State {
    current: Current,
    plan: AlphaPlan,
    windows: Vec<Fitted>,
    /// Set while a new device is on its way: when the loss was seen.
    recovering: Option<Instant>,
    recovered_at: Option<Instant>,
    /// How far the pause between tries has grown.
    step: u32,
    /// The PC had no real GPU at start, so none is looked for later.
    cpu_from_start: bool,
    losses: u64,
}

impl State {
    fn lost(&self) -> bool {
        LOST.load(SeqCst) >= self.current.generation || removed(&self.current.gpu.device).is_some()
    }

    fn generation_of(&self, window: &Rc<dyn WindowAdapter>) -> Option<u64> {
        self.windows
            .iter()
            .find(|f| same(&f.adapter, window))
            .map(|f| f.generation)
    }
}

fn same(a: &Weak<dyn WindowAdapter>, b: &Rc<dyn WindowAdapter>) -> bool {
    std::ptr::addr_eq(a.as_ptr(), Rc::as_ptr(b))
}

/// The pause before try number `step` for a new device: none, then 250 ms, doubled up to 5 s.
fn pause(step: u32) -> Duration {
    match step {
        0 => Duration::ZERO,
        n => Duration::from_millis((250u64 << (n - 1).min(5)).min(5_000)),
    }
}

/// Where the pause starts at a new loss: from the beginning after a quiet time, else one step on, so a device that is
/// lost again and again is not rebuilt in a tight loop.
fn first_step(step: u32, since_recovery: Option<Duration>) -> u32 {
    match since_recovery {
        Some(d) if d < QUIET => step.saturating_add(1),
        _ => 0,
    }
}

/// The next pause between looks for a real GPU.
fn next_look(d: Duration) -> Duration {
    (d * 2).min(REAL_GPU_MAX)
}

/// What to do with a frame a window asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// Slint may draw it.
    Draw,
    /// The window still has an older device: give it the current one first.
    Fit,
    /// A new device is on its way: no frame until then.
    Hold,
    /// The device is gone and nothing is under way yet.
    Recover,
}

/// `window` is the generation the window draws with, None for one Flare does not follow (the software renderer).
fn verdict(window: Option<u64>, current: u64, lost: bool, recovering: bool) -> Verdict {
    match window {
        None => Verdict::Draw,
        Some(_) if recovering => Verdict::Hold,
        Some(_) if lost => Verdict::Recover,
        Some(g) if g != current => Verdict::Fit,
        Some(_) => Verdict::Draw,
    }
}

// ---- the device -------------------------------------------------------------------------------------------------

fn raw_device(device: &wgpu::Device) -> Option<ID3D12Device> {
    // SAFETY: only the raw device is copied (a COM reference) while the guard lives.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }?;
    Some(hal.raw_device().clone())
}

/// Why Windows removed the device, None while it has it.
fn removed_reason(raw: &ID3D12Device) -> Option<String> {
    // SAFETY: a plain query of a live device.
    unsafe { raw.GetDeviceRemovedReason() }
        .err()
        .map(|e| format!("0x{:08X}", e.code().0))
}

fn removed(device: &wgpu::Device) -> Option<String> {
    removed_reason(&raw_device(device)?)
}

/// Any thread: the device of `generation` is gone. The UI thread then looks for itself.
fn note_lost(generation: u64) {
    if LOST.fetch_max(generation, SeqCst) < generation {
        // An error means the event loop is over: nothing is left to draw.
        let _ = slint::invoke_from_event_loop(check);
    }
}

/// Puts Flare's handlers on `gpu` and starts its watch. An error of a healthy device still panics, as wgpu's own
/// handler does: that is a bug to see, not a loss.
fn watch(gpu: Prepared, generation: u64) -> Current {
    CURRENT.store(generation, SeqCst);
    let raw = raw_device(&gpu.device);
    let mine = raw.clone();
    // untimed: this and the next callback only read a flag, set one and post
    gpu.device.on_uncaptured_error(Arc::new(move |e| {
        if mine.as_ref().is_some_and(|r| removed_reason(r).is_some())
            || LOST.load(SeqCst) >= generation
        {
            log::debug!("GPU error after the device was lost: {e}");
            note_lost(generation);
        } else if CURRENT.load(SeqCst) != generation {
            log::warn!("GPU error on a device Flare no longer uses: {e}");
        } else {
            log::error!("a wgpu error is fatal");
            panic!("wgpu error: {e}\n");
        }
    }));
    gpu.device.set_device_lost_callback(move |reason, message| {
        log::warn!("GPU device {generation} lost: {reason:?} {message}");
        note_lost(generation);
    });
    let fence = raw.and_then(|raw| fence_of(raw, generation));
    Current {
        cpu: gpu.adapter.get_info().device_type == wgpu::DeviceType::Cpu,
        gpu,
        generation,
        fence,
    }
}

/// A fence that Windows completes when it removes the device, and a thread that sleeps until then. Without it an idle
/// window would keep a dead picture until something asks for a frame. `Current`'s drop ends the thread too.
fn fence_of(raw: ID3D12Device, generation: u64) -> Option<ID3D12Fence> {
    // SAFETY: a plain call on a live device.
    let fence: ID3D12Fence = unsafe { raw.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
    let waits = fence.clone();
    std::thread::Builder::new()
        .name("flare-gpu-watch".into())
        .stack_size(128 * 1024)
        .spawn(move || {
            // SAFETY: with no event handle the call returns once the fence has the value; the thread owns its fence.
            let _ = unsafe { waits.SetEventOnCompletion(u64::MAX, HANDLE::default()) };
            if removed_reason(&raw).is_some() {
                note_lost(generation);
            }
        })
        .ok()?;
    Some(fence)
}

/// A new device for the worker, or why there is none.
fn build(plan: AlphaPlan) -> Result<Prepared, String> {
    let fail = E2E_FAIL
        .try_update(SeqCst, SeqCst, |n| n.checked_sub(1))
        .is_ok();
    if fail {
        return Err("no adapter (test)".into());
    }
    crate::backend::build_prepared_on(plan, E2E_CPU.swap(false, SeqCst))
}

// ---- the windows ------------------------------------------------------------------------------------------------

/// The device Slint is handed at start. Called once, before the first window.
pub fn adopt(gpu: &Prepared, plan: AlphaPlan) {
    let current = watch(gpu.clone(), FIRST);
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            cpu_from_start: current.cpu,
            current,
            plan,
            windows: Vec::new(),
            recovering: None,
            recovered_at: None,
            step: 0,
            losses: 0,
        });
    });
}

/// Follows a window that was just made. Call it only when `set_rendering_notifier` said Ok on that window: that is the
/// proof that Slint draws it with femtovg on wgpu ([`renderer_of`]). The window's event filter must ask [`hold_frame`].
pub fn follow(window: &slint::Window) {
    let adapter = WindowInner::from_pub(window).window_adapter();
    STATE.with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            s.windows.retain(|f| f.adapter.strong_count() > 0);
            s.windows.push(Fitted {
                adapter: Rc::downgrade(&adapter),
                generation: FIRST,
            });
        }
    });
}

fn verdict_for(window: &slint::Window) -> Verdict {
    let adapter = WindowInner::from_pub(window).window_adapter();
    STATE.with(|s| {
        let s = s.borrow();
        let Some(s) = s.as_ref() else {
            return Verdict::Draw;
        };
        verdict(
            s.generation_of(&adapter),
            s.current.generation,
            s.lost(),
            s.recovering.is_some(),
        )
    })
}

/// A window's `RedrawRequested`, before Slint sees it: true when Slint must not draw now. A new frame is asked for once
/// there is a device again.
pub fn hold_frame(window: &slint::Window) -> bool {
    match verdict_for(window) {
        Verdict::Draw => false,
        Verdict::Hold => true,
        Verdict::Recover => {
            recover();
            true
        }
        Verdict::Fit => {
            fit_all();
            verdict_for(window) != Verdict::Draw
        }
    }
}

/// True when Slint may make a new window the plain way. After a loss it still gives a new window the first, dead device,
/// so such a window must get its device ([`ready`]) before its first `show()`.
pub fn first_device_works() -> bool {
    STATE.with(|s| {
        s.borrow()
            .as_ref()
            .is_none_or(|s| s.current.generation == FIRST && s.recovering.is_none() && !s.lost())
    })
}

/// Gives a followed window that was not shown yet the current device. False while it has no OS window yet or no device
/// is there; [`crate::dictation_widget::gpu_is_back`] is called when one is.
pub fn ready(window: &slint::Window) -> bool {
    window.has_winit_window() && !hold_frame(window)
}

/// True while Flare waits for a new device.
pub fn waiting() -> bool {
    STATE.with(|s| s.borrow().as_ref().is_some_and(|s| s.recovering.is_some()))
}

/// A thread said the device is gone.
fn check() {
    let act = STATE.with(|s| {
        s.borrow()
            .as_ref()
            .is_some_and(|s| s.recovering.is_none() && s.lost())
    });
    if act {
        recover();
    }
}

/// Starts the worker that makes a new device.
fn recover() {
    let start = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let s = s.as_mut()?;
        if s.recovering.is_some() {
            return None;
        }
        s.recovering = Some(Instant::now());
        s.losses += 1;
        s.step = first_step(s.step, s.recovered_at.map(|t| t.elapsed()));
        let generation = s.current.generation;
        LOST.fetch_max(generation, SeqCst);
        let reason = removed(&s.current.gpu.device).unwrap_or_default();
        Some((s.plan, s.step, generation, reason))
    });
    let Some((plan, step, generation, reason)) = start else {
        return;
    };
    log::warn!("the GPU device is gone ({reason}); making a new one");
    crate::diag_ctl::crumb(
        "gpu-lost",
        &[
            ("reason", crate::diag_ctl::txt(&reason)),
            ("generation", Value::from(generation)),
        ],
    );
    let worker = std::thread::Builder::new()
        .name("flare-gpu-recover".into())
        .spawn(move || {
            let mut step = step;
            loop {
                std::thread::sleep(pause(step)); // sync-ok: the recovery worker's own pause, never the UI thread
                match build(plan) {
                    Ok(gpu) => {
                        let _ = slint::invoke_from_event_loop(move || arrived(gpu, step));
                        return;
                    }
                    Err(e) => {
                        step = step.saturating_add(1);
                        log::warn!("no GPU device yet: {e}; next try in {:?}", pause(step));
                    }
                }
            }
        });
    if let Err(e) = worker {
        // No thread to be had: the loss stands, and the next look tries again.
        log::warn!("the GPU recovery did not start: {e}");
        STATE.with(|s| {
            if let Some(s) = s.borrow_mut().as_mut() {
                s.recovering = None;
            }
        });
        slint::Timer::single_shot(Duration::from_secs(1), check);
    }
}

/// The worker has a device: every window gets it.
fn arrived(gpu: Prepared, step: u32) {
    let facts = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let s = s.as_mut()?;
        s.current = watch(gpu, s.current.generation + 1);
        s.step = step;
        s.recovered_at = Some(Instant::now());
        let since = s.recovering.take();
        Some((
            s.current.generation,
            s.current.cpu,
            s.current.gpu.adapter.get_info().name,
            since,
            s.current.cpu && !s.cpu_from_start,
            s.plan,
        ))
    });
    let Some((generation, cpu, adapter, since, look, plan)) = facts else {
        return;
    };
    fit_all();
    let ms = since.map_or(0, |t| t.elapsed().as_millis() as u64);
    log::info!("GPU device {generation} is in use after {ms} ms: {adapter} (cpu: {cpu})");
    crate::diag_ctl::crumb(
        "gpu-back",
        &[
            ("adapter", crate::diag_ctl::txt(&adapter)),
            ("cpu", Value::from(cpu)),
            ("ms", Value::from(ms)),
            ("generation", Value::from(generation)),
        ],
    );
    if look {
        look_for_real_gpu(generation, plan);
    }
    crate::dictation_widget::gpu_is_back();
}

/// Flare draws on the CPU adapter for want of a better one: look for a real GPU now and then, until there is one or
/// this device is no longer the one in use.
fn look_for_real_gpu(generation: u64, plan: AlphaPlan) {
    let spawned = std::thread::Builder::new()
        .name("flare-gpu-look".into())
        .spawn(move || {
            let mut wait = REAL_GPU_FIRST;
            loop {
                std::thread::sleep(wait); // sync-ok: a worker's own pause, never the UI thread
                if CURRENT.load(SeqCst) != generation || LOST.load(SeqCst) >= generation {
                    return;
                }
                if let Ok(gpu) = build(plan)
                    && gpu.adapter.get_info().device_type != wgpu::DeviceType::Cpu
                {
                    let _ = slint::invoke_from_event_loop(move || {
                        // A loss that came first has its own worker.
                        if CURRENT.load(SeqCst) == generation && !waiting() {
                            arrived(gpu, 0);
                        }
                    });
                    return;
                }
                wait = next_look(wait);
            }
        });
    if let Err(e) = spawned {
        log::warn!("no look for a real GPU: {e}");
    }
}

/// Hands the current device to every window that has an older one, and asks each for a frame.
fn fit_all() {
    let todo = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let s = s.as_mut()?;
        s.windows.retain(|f| f.adapter.strong_count() > 0);
        let now = s.current.generation;
        let old: Vec<_> = s
            .windows
            .iter()
            .filter(|f| f.generation != now)
            .filter_map(|f| f.adapter.upgrade())
            // A window with no OS window yet has no surface to replace: `ready` sees to it.
            .filter(|a| a.window().has_winit_window())
            .collect();
        Some((s.current.gpu.clone(), now, old))
    });
    let Some((gpu, now, old)) = todo else { return };
    // No borrow is held here: the swap runs the window's rendering notifier.
    for adapter in old {
        match fit(&adapter, &gpu) {
            Ok(()) => STATE.with(|s| {
                if let Some(s) = s.borrow_mut().as_mut()
                    && let Some(f) = s.windows.iter_mut().find(|f| same(&f.adapter, &adapter))
                {
                    f.generation = now;
                }
            }),
            Err(e) => {
                log::warn!("the new GPU device was refused: {e}");
                note_lost(now);
            }
        }
    }
}

/// True while a window's `RenderingTeardown` comes from here and not from Slint's own quit.
pub fn fitting() -> bool {
    FITTING.with(Cell::get)
}

/// Slint's renderer of a followed window.
///
/// SAFETY: the caller's `adapter` must be one that [`follow`] took. `set_rendering_notifier` said Ok on it, and of the
/// renderers this build of Slint has (femtovg on wgpu, software) only femtovg does. Slint never changes the renderer of
/// a window. The size and alignment from the vtable are compared as well, so another type is refused.
unsafe fn renderer_of(adapter: &Rc<dyn WindowAdapter>) -> Option<&FemtoVGRenderer<WGPUBackend>> {
    type Femto = FemtoVGRenderer<WGPUBackend>;
    let r: &dyn Renderer = adapter.renderer();
    if std::mem::size_of_val(r) != size_of::<Femto>()
        || std::mem::align_of_val(r) != align_of::<Femto>()
    {
        return None;
    }
    // SAFETY: see above; the reference lives as long as the adapter that owns the renderer.
    Some(unsafe { &*(r as *const dyn Renderer).cast::<Femto>() })
}

/// Puts `gpu` under one window: Slint lets go of everything made on the old device (its notifier gets
/// `RenderingTeardown`), then makes a new surface for the same OS window.
fn fit(adapter: &Rc<dyn WindowAdapter>, gpu: &Prepared) -> Result<(), String> {
    let window = adapter.window();
    // SAFETY: only followed windows come here.
    let renderer = unsafe { renderer_of(adapter) }.ok_or("the window is not drawn by femtovg")?;
    // The OS window is there (checked by the caller), so this is ready at once.
    let os = pollster::block_on(window.winit_window()).map_err(|e| e.to_string())?;
    FITTING.with(|f| f.set(true));
    let cleared = renderer.clear_graphics_context();
    FITTING.with(|f| f.set(false));
    cleared.map_err(|e| e.to_string())?;
    let target: Box<dyn wgpu::DisplayAndWindowHandle> = Box::new(Arc::clone(&os));
    let Prepared {
        instance,
        adapter,
        device,
        queue,
    } = gpu.clone();
    renderer
        .set_surface(
            target,
            window.size(),
            Some(RequestedGraphicsAPI::WGPU30(WGPUConfiguration::Manual {
                instance,
                adapter,
                device,
                queue,
            })),
            TRANSPARENT,
        )
        .map_err(|e| e.to_string())?;
    // Straight from the OS window: Slint still waits for the frame that was held back, so its own request does nothing.
    os.request_redraw();
    Ok(())
}

// ---- the tests' side ----------------------------------------------------------------------------------------------

/// Removes this process's own device, as a driver update does.
fn remove_device(device: &wgpu::Device) -> Result<(), String> {
    let d5: ID3D12Device5 = raw_device(device)
        .ok_or("the device is not Direct3D 12")?
        .cast()
        .map_err(|e| e.to_string())?;
    // SAFETY: a plain call on a live device of this process; it removes this device only.
    unsafe { d5.RemoveDevice() };
    Ok(())
}

#[cfg(test)]
pub fn remove_for_test(device: &wgpu::Device) {
    remove_device(device).unwrap();
}

fn lose() -> Result<(), String> {
    let device = STATE.with(|s| s.borrow().as_ref().map(|s| s.current.gpu.device.clone()));
    remove_device(&device.ok_or("Flare has no GPU device")?)
}

/// `--e2e` only: loses the device, now or inside the next frame. `fail` tries for a new one then find no adapter, and
/// with `cpu` the next one found is the CPU adapter.
pub fn e2e_lose(in_frame: bool, fail: u32, cpu: bool) -> Result<(), String> {
    E2E_FAIL.store(fail, SeqCst);
    E2E_CPU.store(cpu, SeqCst);
    if in_frame {
        LOSE_IN_FRAME.with(|l| l.set(true));
        return Ok(());
    }
    lose()
}

/// `BeforeRendering` of the main window: where `e2e_lose` with `in_frame` strikes.
pub fn before_frame() {
    if LOSE_IN_FRAME.with(|l| l.replace(false))
        && let Err(e) = lose()
    {
        log::warn!("e2e: the device was not lost: {e}");
    }
}

/// The `gpu.state` probe.
pub fn e2e_state() -> Value {
    STATE.with(|s| {
        let s = s.borrow();
        let Some(s) = s.as_ref() else {
            return Value::Null;
        };
        serde_json::json!({
            "generation": s.current.generation,
            "recovering": s.recovering.is_some(),
            "lost": s.lost(),
            "losses": s.losses,
            "cpu": s.current.cpu,
            "adapter": s.current.gpu.adapter.get_info().name,
            "windows": s.windows.iter().map(|f| f.generation).collect::<Vec<_>>(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_drawn_only_on_a_device_that_works() {
        // (the window's device, the device in use, lost, a new one under way)
        let table = [
            ((Some(1), 1, false, false), Verdict::Draw),
            ((Some(1), 1, true, false), Verdict::Recover),
            ((Some(1), 1, true, true), Verdict::Hold),
            ((Some(1), 1, false, true), Verdict::Hold),
            ((Some(1), 2, false, false), Verdict::Fit),
            // Lost again before this window had its turn: a new device, not the dead one.
            ((Some(1), 2, true, false), Verdict::Recover),
            ((Some(2), 2, false, false), Verdict::Draw),
            // The software renderer is never held back.
            ((None, 1, true, true), Verdict::Draw),
        ];
        for ((window, current, lost, recovering), want) in table {
            assert_eq!(
                verdict(window, current, lost, recovering),
                want,
                "{window:?} {current} {lost} {recovering}"
            );
        }
    }

    #[test]
    fn the_pause_between_tries_grows_and_stops_at_five_seconds() {
        let ms: Vec<u128> = (0..9).map(|s| pause(s).as_millis()).collect();
        assert_eq!(ms, [0, 250, 500, 1000, 2000, 4000, 5000, 5000, 5000]);
        assert_eq!(pause(u32::MAX).as_millis(), 5000);
    }

    #[test]
    fn one_loss_after_another_waits_longer_and_a_quiet_time_starts_over() {
        assert_eq!(first_step(0, None), 0);
        let soon = Some(Duration::from_secs(1));
        assert_eq!(first_step(0, soon), 1);
        assert_eq!(first_step(4, soon), 5);
        assert_eq!(first_step(4, Some(QUIET)), 0);
    }

    #[test]
    fn the_looks_for_a_real_gpu_slow_down_to_one_a_minute() {
        let mut d = REAL_GPU_FIRST;
        let mut all = vec![d.as_secs()];
        for _ in 0..5 {
            d = next_look(d);
            all.push(d.as_secs());
        }
        assert_eq!(all, [5, 10, 20, 40, 60, 60]);
    }

    /// The thread behind the fence wakes on a real removal and says which device it was. An error on that device is
    /// then no panic, and the watch of a device that was only let go says nothing.
    #[test]
    fn a_removed_device_is_noticed_and_its_errors_do_not_panic() {
        let Ok(gpu) = crate::backend::build_prepared_on(AlphaPlan::NONE, false) else {
            eprintln!("skipping: no adapter");
            return;
        };
        let current = watch(gpu.clone(), 41);
        assert_eq!(removed(&gpu.device), None);
        assert!(LOST.load(SeqCst) < 41);
        remove_for_test(&gpu.device);
        let t = Instant::now();
        while LOST.load(SeqCst) < 41 && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(5)); // sync-ok: a test waits for the watch thread
        }
        assert_eq!(LOST.load(SeqCst), 41, "the watch thread said so");
        assert!(removed(&gpu.device).is_some());
        // A validation error (a buffer with no usage that makes sense): wgpu's own handler would panic.
        let _ = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 16,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::MAP_WRITE,
            mapped_at_creation: false,
        });
        drop(current);

        let Ok(gpu) = crate::backend::build_prepared_on(AlphaPlan::NONE, false) else {
            return;
        };
        drop(watch(gpu, 42));
        std::thread::sleep(Duration::from_millis(100)); // sync-ok: a test gives the watch thread time to end
        assert_eq!(LOST.load(SeqCst), 41, "a device let go is not a lost one");
    }

    /// The cast in `renderer_of` is right for one version of Slint only.
    #[test]
    fn slints_inner_crates_are_pinned_with_slint() {
        let root = include_str!("../../../Cargo.toml");
        for name in ["slint", "i-slint-core", "i-slint-renderer-femtovg"] {
            assert!(
                root.contains(&format!("\n{name} = {{ version = \"=1.18.1\"")),
                "{name}: pinned to Slint's version. After a Slint update read `renderer_of` and `fit` in \
                 gpu_recovery.rs again, run the e2e scenario gpuLoss, then change this test"
            );
        }
    }
}
