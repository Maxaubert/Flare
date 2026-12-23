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
//!   Slint keeps asking for the held frame at the monitor's rate, and it has no public call to take that back: a little
//!   CPU for as long as there is no adapter (under 400 ms in 1.5 s, held by the e2e scenario gpuLoss).
//! - **Tried again** with a growing pause ([`pause`]) on the worker, so neither a missing adapter nor one loss after
//!   another spins the CPU. A panic inside wgpu there counts as a failed try ([`caught`]).
//! - **Let go of first** ([`release`]): Windows gives a process no new device on an adapter while anything still holds
//!   the removed one. So every window, every picture and Flare itself drop it, and only then the worker asks for a new
//!   one. Slint keeps what it is handed at start for good, so it is handed a spare on the CPU adapter, and each window
//!   gets the real device before it is first shown ([`run`], the dictation widget's `attach`). A start that gets no
//!   working device within [`FIRST_SHOW_MAX`] goes on with the software renderer ([`no_start`]).
//! - **A lesser adapter** (the CPU adapter, WARP, or a second GPU) may be all Windows has in the middle of a driver
//!   install. Flare draws on it and goes back to the first card when that is there again ([`look_for_better`]).
//!
//! - **A resize refused on a healthy device** (rule 1826): wgpu waits for the GPU before it sizes a window's surface, and
//!   gives up when another thread submits meanwhile. The device panel's frame thread does that all the time while a phone's
//!   picture moves. Slint sizes the surface where Flare cannot stop that thread first, so Flare asks again with the
//!   thread held ([`resize_again`]) before the window's next frame.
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
use i_slint_core::item_tree::ItemRc;
use i_slint_core::items::{ClippedImage, ImageItem};
use i_slint_core::renderer::Renderer;
use i_slint_core::window::{WindowAdapter, WindowInner};
use i_slint_renderer_femtovg::wgpu::WGPUBackend;
use i_slint_renderer_femtovg::{FemtoVGRenderer, FemtoVGRendererExt};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::Value;
use slint::ComponentHandle;
use slint::wgpu_30::WGPUConfiguration;
use slint::winit_030::WinitWindowAccessor;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FENCE_FLAG_NONE, ID3D12Device, ID3D12Device5, ID3D12Fence,
};
use windows::core::Interface;

use crate::backend::{AlphaPlan, Prepared};

/// The first real device.
const FIRST: u64 = 1;
/// The spare on the CPU adapter that Slint is handed at start and gives every new window. Nothing is drawn with it.
const SPARE: u64 = 0;
/// How long the worker waits for the last holder of a lost device to let go.
const RELEASE_MAX: Duration = Duration::from_secs(3);
/// A loss this long after the last recovery is a new event: the first try comes at once.
const QUIET: Duration = Duration::from_secs(10);
/// How long the first show may wait for a device before Flare starts again with the software renderer.
const FIRST_SHOW_MAX: Duration = Duration::from_secs(10);
/// How long after the first show a raise that waited for it is done: longer than one look for the window's handle, so a
/// `--start-hidden` window is parked before the raise takes it off the parking spot.
const RAISE_AFTER: Duration = Duration::from_millis(50);
/// The first and the longest pause between looks for a better GPU while Flare draws on a lesser one.
const LOOK_FIRST: Duration = Duration::from_secs(5);
const LOOK_MAX: Duration = Duration::from_secs(60);
/// Looks made while Flare draws on another real GPU: about eight minutes, longer than a driver install. The first card
/// may be gone for good (an unplugged eGPU), and each look wakes every adapter. On the CPU adapter the looks never end.
const LOOKS_ON_A_GPU: u32 = 10;

/// What Slint 1.18.1 makes every window's surface with on Windows (`window_attributes` in its winit backend starts from
/// `with_transparent(true)`, and only a menu bar changes that). The new surface must be the same kind, so it keeps the
/// alpha mode the first one had.
const TRANSPARENT: bool = true;

/// The newest generation that is known to be lost. Any thread writes it; an old device's late word changes nothing.
static LOST: AtomicU64 = AtomicU64::new(0);
/// The generation in use, for the threads.
static CURRENT: AtomicU64 = AtomicU64::new(0);
/// `--e2e` only: builds that must still fail, windows' surfaces that must still be refused, and whether the next build
/// takes the CPU adapter.
static E2E_FAIL: AtomicU32 = AtomicU32::new(0);
static E2E_REFUSE: AtomicU32 = AtomicU32::new(0);
static E2E_CPU: AtomicBool = AtomicBool::new(false);
/// References to the last lost device that were still there when a new one was asked for (the `gpu.state` probe).
static HELD: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// True inside [`fit`] and [`release`].
    static FITTING: Cell<bool> = const { Cell::new(false) };
    /// What wgpu refused inside [`fit`]. Slint drops the result of `surface.configure()`, so this is how it is seen.
    static REFUSED: RefCell<Option<String>> = const { RefCell::new(None) };
    /// How the windows' surfaces stand after a resize that came in the middle of another thread's work.
    static RESIZE: Cell<Resize> = const { Cell::new(Resize::Fine) };
    /// Resizes that had to be asked for again (the `gpu.state` probe).
    static RESIZED_AGAIN: Cell<u64> = const { Cell::new(0) };
    /// The main window, while it waits for its device to be shown for the first time.
    static UNSHOWN: RefCell<Option<Weak<dyn WindowAdapter>>> = const { RefCell::new(None) };
    /// The window was asked forward before it could be shown: done once it is.
    static RAISE: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
    /// The first show waited [`FIRST_SHOW_MAX`] in vain.
    static NO_START: Cell<bool> = const { Cell::new(false) };
    /// `--e2e` only: the device is removed inside the next frame.
    static LOSE_IN_FRAME: Cell<bool> = const { Cell::new(false) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resize {
    /// Every surface has its window's size.
    Fine,
    /// wgpu refused one: it has its old size, and Slint draws at the new one.
    Refused,
    /// [`resize_again`] is at work. Nothing else submits now, so a refusal is a bug.
    Again,
}

/// The device in use. Dropping it ends its watch thread.
struct Current {
    gpu: Prepared,
    card: Card,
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

/// Which adapter a device is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Card {
    /// Windows' name for the adapter entry. A PC may list one card more than once, and a driver install renews it.
    luid: i64,
    vendor: u32,
    device: u32,
    kind: wgpu::DeviceType,
}

impl Card {
    fn of(gpu: &Prepared) -> Card {
        let info = gpu.adapter.get_info();
        Card {
            luid: raw_device(&gpu.device).map_or(0, |d| luid(&d)),
            vendor: info.vendor,
            device: info.device,
            kind: info.device_type,
        }
    }

    fn cpu(self) -> bool {
        self.kind == wgpu::DeviceType::Cpu
    }

    /// The same piece of hardware, under any adapter entry.
    fn same_as(self, other: Card) -> bool {
        (self.vendor, self.device) == (other.vendor, other.device)
    }

    fn rank(self) -> u8 {
        match self.kind {
            wgpu::DeviceType::Cpu => 0,
            wgpu::DeviceType::DiscreteGpu => 3,
            wgpu::DeviceType::IntegratedGpu => 2,
            _ => 1,
        }
    }
}

fn luid(raw: &ID3D12Device) -> i64 {
    // SAFETY: a plain query of a live device.
    let l = unsafe { raw.GetAdapterLuid() };
    (i64::from(l.HighPart) << 32) | i64::from(l.LowPart)
}

/// Flare started on `home` and draws on `now`: whether a better card is worth looking for.
fn settles_for_less(home: Card, now: Card) -> bool {
    !now.same_as(home) && now.rank() <= home.rank()
}

/// Whether Flare goes from `now` to `found`.
fn better(home: Card, now: Card, found: Card) -> bool {
    (found.same_as(home) && !now.same_as(home)) || found.rank() > now.rank()
}

/// One window Slint draws on the GPU: which device it has now.
struct Fitted {
    adapter: Weak<dyn WindowAdapter>,
    generation: u64,
    /// It keeps its last picture while there is no device: a window with no see-through part.
    solid: bool,
}

struct State {
    /// None from a loss until there is a new one.
    current: Option<Current>,
    /// The number of `current`, or of the last one there was.
    generation: u64,
    /// What Slint gives a new window: [`SPARE`], or [`FIRST`] on a PC that has no spare.
    born: u64,
    /// The card Flare started on.
    home: Card,
    plan: AlphaPlan,
    windows: Vec<Fitted>,
    /// Set while a new device is on its way: when the loss was seen.
    recovering: Option<Instant>,
    recovered_at: Option<Instant>,
    /// How far the pause between tries has grown.
    step: u32,
    losses: u64,
}

impl State {
    fn lost(&self) -> bool {
        LOST.load(SeqCst) >= self.generation
            || self
                .current
                .as_ref()
                .is_none_or(|c| removed(&c.gpu.device).is_some())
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

/// The next pause between looks for a better GPU.
fn next_look(d: Duration) -> Duration {
    (d * 2).min(LOOK_MAX)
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

/// How many references to a device there are, `raw` itself included. Direct3D counts them for debugging only, so nothing
/// but a wait with an end depends on it.
fn holders(raw: &ID3D12Device) -> u32 {
    let extra = std::mem::ManuallyDrop::new(raw.clone());
    // SAFETY: gives back the one reference the clone above took, and the clone itself is never dropped.
    unsafe { (extra.vtable().base__.base__.Release)(extra.as_raw()) }
}

/// The worker waits until nothing but `raw` holds the lost device: the frame thread lets go of its import on its own
/// time. Then `raw` goes as well.
fn wait_until_released(raw: ID3D12Device) {
    let t = Instant::now();
    while holders(&raw) > 1 && t.elapsed() < RELEASE_MAX {
        std::thread::sleep(Duration::from_millis(5)); // sync-ok: the recovery worker's own pause, never the UI thread
    }
    let left = holders(&raw) - 1;
    HELD.store(left, SeqCst);
    if left > 0 {
        log::warn!(
            "the lost GPU device is still held ({left} references), so its adapter may be refused"
        );
    } else {
        log::debug!("the lost GPU device was let go after {:?}", t.elapsed());
    }
}

/// A device on the CPU adapter that is gone. Its last work may still be running: see [`keep_if_cpu`].
pub fn lost_on_cpu(device: &wgpu::Device) -> bool {
    device.adapter_info().device_type == wgpu::DeviceType::Cpu && removed(device).is_some()
}

/// Keeps a lost device of the CPU adapter for good, with its queue. That adapter draws on threads of this process and
/// does not stop when its device is removed, but every fence of a removed device says "done". Once the queue goes, wgpu
/// believes the fence and frees what the last frames use, and the threads read freed memory: an access violation. While
/// the queue lives wgpu frees nothing of theirs. No wait is long enough (it depends on the frame) and Windows has no
/// call that tells when they end. A real GPU stops, so there the device goes. This costs one device's memory, once: the
/// adapter gives no second device in this process anyway, since Slint holds the first one.
fn keep_if_cpu(device: &wgpu::Device, queue: &wgpu::Queue) {
    if lost_on_cpu(device) {
        log::info!("the lost device of the CPU adapter is kept: its last frame may still be drawn");
        std::mem::forget((device.clone(), queue.clone()));
    }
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
        // The device works but the window's surface was refused. That can pass (a driver install under way): `fit` says so.
        if fitting() {
            REFUSED.with(|r| *r.borrow_mut() = Some(e.to_string()));
        } else if mine.as_ref().is_some_and(|r| removed_reason(r).is_some())
            || LOST.load(SeqCst) >= generation
        {
            log::debug!("GPU error after the device was lost: {e}");
            note_lost(generation);
        } else if gpu_was_busy(&e) && RESIZE.get() != Resize::Again {
            // Slint is in the middle of its resize here, so not now.
            log::debug!("a window's surface was not resized: the GPU got new work meanwhile");
            RESIZE.set(Resize::Refused);
            // An error means the event loop is over: nothing is left to draw.
            let _ = slint::invoke_from_event_loop(resize_again);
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
        card: Card::of(&gpu),
        gpu,
        fence,
    }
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

/// Gives every followed window's surface its window's size once more, with the frame thread held so it cannot fail the
/// same way. Before the window's next frame ([`hold_frame`]) or as the next event, whichever comes first.
fn resize_again() {
    if RESIZE.get() != Resize::Refused {
        return;
    }
    let windows = STATE.with(|s| {
        let s = s.borrow();
        let s = s.as_ref()?;
        // On its way to a new device each window gets a new surface at its size anyway.
        (s.recovering.is_none() && !s.lost()).then(|| {
            s.windows
                .iter()
                .filter(|f| f.generation == s.generation)
                .filter_map(|f| f.adapter.upgrade())
                .collect::<Vec<_>>()
        })
    });
    RESIZE.set(Resize::Again);
    // No borrow is held here: wgpu may call back.
    for adapter in windows.unwrap_or_default() {
        let window = adapter.window();
        let resized = {
            let _held = crate::device_region::hold_submits();
            adapter.renderer().resize(window.size())
        };
        if let Err(e) = resized {
            log::warn!("a window's surface was not resized: {e}");
        }
        window.request_redraw();
    }
    RESIZE.set(Resize::Fine);
    RESIZED_AGAIN.set(RESIZED_AGAIN.get() + 1);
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
    caught(|| {
        match E2E_FAIL.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)) {
            Ok(n) if n % 2 == 0 => panic!("no adapter (test)"),
            Ok(_) => return Err("no adapter (test)".into()),
            Err(_) => {}
        }
        crate::backend::build_prepared_on(plan, E2E_CPU.swap(false, SeqCst))
    })
}

/// `make`, with a panic as its error. wgpu unwraps Windows' answers while it lists the adapters, and in the middle of a
/// driver install an adapter can go between two calls. A dead worker would leave the window on its still picture for good.
fn caught<T>(make: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(make))
        .unwrap_or_else(|_| Err("wgpu panicked".into()))
}

// ---- the windows ------------------------------------------------------------------------------------------------

/// The device Flare starts with, and the one Slint is handed: `spare`, or `gpu` itself without one. Called once, before
/// the first window.
pub fn adopt(gpu: &Prepared, spare: Option<&Prepared>, plan: AlphaPlan) {
    if let Some(n) = crate::e2e::global()
        .env(&["FLARE_E2E", "_GPU_REFUSE"].concat())
        .and_then(|v| v.parse().ok())
    {
        E2E_REFUSE.store(n, SeqCst);
    }
    let current = watch(gpu.clone(), FIRST);
    if let Some(spare) = spare {
        // untimed: nothing is drawn with the spare, so its errors only matter to a reader of the log
        spare.device.on_uncaptured_error(Arc::new(|e| {
            log::warn!("GPU error on the spare device: {e}");
        }));
    }
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            home: current.card,
            current: Some(current),
            generation: FIRST,
            born: if spare.is_some() { SPARE } else { FIRST },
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
/// A `solid` window keeps its last picture on show while there is no device.
pub fn follow(window: &slint::Window, solid: bool) {
    let adapter = WindowInner::from_pub(window).window_adapter();
    STATE.with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            s.windows.retain(|f| f.adapter.strong_count() > 0);
            let generation = s.born;
            s.windows.push(Fitted {
                adapter: Rc::downgrade(&adapter),
                generation,
                solid,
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
            s.generation,
            s.lost(),
            s.recovering.is_some(),
        )
    })
}

/// A window's `RedrawRequested`, before Slint sees it: true when Slint must not draw now. A new frame is asked for once
/// there is a device again.
pub fn hold_frame(window: &slint::Window) -> bool {
    resize_again();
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

/// True when a new window may be shown the plain way: the device Slint gives it is the one in use. On a PC with a spare,
/// the normal case on Windows, that is never so: the window has the spare and must get the device in use ([`ready`])
/// before its first `show()`. Without a spare it is so until the first loss.
pub fn slint_gives_the_device_in_use() -> bool {
    STATE.with(|s| {
        s.borrow()
            .as_ref()
            .is_none_or(|s| s.generation == s.born && s.recovering.is_none() && !s.lost())
    })
}

/// Gives a followed window that was not shown yet the current device. False while it has no OS window yet or no device
/// is there; [`crate::dictation_widget::gpu_is_back`] is called when one is.
pub fn ready(window: &slint::Window) -> bool {
    window.has_winit_window() && !hold_frame(window)
}

/// `ComponentHandle::run` for the main window, after its `show()`. The event loop makes the OS window hidden, the window
/// gets the device in use, and only then it comes up: Slint draws the first frame inside its own show, on the device it
/// was handed.
pub fn run(app: &crate::AppWindow) -> Result<(), slint::PlatformError> {
    if slint_gives_the_device_in_use() {
        return app.run();
    }
    let adapter = WindowInner::from_pub(app.window()).window_adapter();
    // The OS window is not there yet, so this only says how it is made. For Slint's own books the window stays shown.
    adapter.set_visible(false)?;
    UNSHOWN.with(|u| *u.borrow_mut() = Some(Rc::downgrade(&adapter)));
    slint::spawn_local(async move {
        if let Err(e) = adapter.window().winit_window().await {
            log::warn!("the main window was not made: {e}");
        }
        drop(adapter);
        show_main();
    })
    .map_err(|e| slint::PlatformError::Other(e.to_string()))?;
    slint::Timer::single_shot(FIRST_SHOW_MAX, || {
        // The PC may have slept meanwhile: one more look before giving up.
        show_main();
        if main_is_unshown() {
            log::warn!("no GPU device shows the window; starting again with the software renderer");
            crate::diag_ctl::crumb("gpu-no-start", &[]);
            NO_START.with(|n| n.set(true));
            let _ = slint::quit_event_loop();
        }
    });
    slint::run_event_loop()?;
    app.hide()
}

/// [`run`] ended because no GPU device could show the window: `main` starts Flare again with the software renderer.
pub fn no_start() -> bool {
    NO_START.with(Cell::get)
}

/// The window was asked forward but it has no device yet: `raise` runs once it was shown.
pub fn raise_when_shown(raise: Rc<dyn Fn()>) {
    RAISE.with(|r| *r.borrow_mut() = Some(raise));
}

/// Somebody asked for the window and it was never shown: the start after this one must not hide it.
pub fn raise_waits() -> bool {
    RAISE.with(|r| r.borrow().is_some())
}

/// The main window's OS window may be there, but it was not shown yet.
pub fn main_is_unshown() -> bool {
    UNSHOWN.with(|u| u.borrow().is_some())
}

/// Shows the main window for the first time, once it has a device. [`arrived`] calls it again after a loss.
fn show_main() {
    let Some(adapter) = UNSHOWN.with(|u| u.borrow().as_ref().and_then(Weak::upgrade)) else {
        return;
    };
    if !ready(adapter.window()) {
        return;
    }
    UNSHOWN.with(|u| *u.borrow_mut() = None);
    if let Err(e) = adapter.set_visible(true) {
        log::warn!("the main window did not show: {e}");
    }
    if let Some(raise) = RAISE.with(|r| r.borrow_mut().take()) {
        slint::Timer::single_shot(RAISE_AFTER, move || raise());
    }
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

/// Lets go of the device in use, everywhere: the windows' surfaces and caches, the pictures made on it, the device
/// panel's import (its thread does that part), and Flare's own. The main window keeps a still copy of its last picture
/// until [`fit`]. Returns the bare device for [`wait_until_released`], None when Slint holds it for good.
fn release() -> Option<ID3D12Device> {
    let (raw, windows) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let s = s.as_mut()?;
        if let Some(c) = &s.current {
            keep_if_cpu(&c.gpu.device, &c.gpu.queue);
        }
        let raw = s
            .current
            .take()
            // The spare is a second hold on the CPU adapter's device, and Slint's hold on its own never ends: no use to wait.
            .filter(|c| s.born != s.generation && !(s.born == SPARE && c.card.cpu()))
            .and_then(|c| raw_device(&c.gpu.device));
        let has_it: Vec<_> = s
            .windows
            .iter()
            .filter(|f| f.generation == s.generation)
            .filter_map(|f| Some((f.adapter.upgrade()?, f.solid)))
            .collect();
        Some((raw, has_it))
    })?;
    // No borrow is held here: this runs the windows' rendering notifiers.
    let _fitting = Fitting::start();
    for (adapter, solid) in windows {
        // SAFETY: only followed windows are in the list.
        let Some(renderer) = (unsafe { renderer_of(&adapter) }) else {
            continue;
        };
        let still = handle_of(adapter.window())
            .filter(|_| solid)
            .and_then(|h| Some((h, flare_win::still_picture::take(h)?)));
        if let Err(e) = renderer.clear_graphics_context() {
            log::warn!("a window did not let go of the lost GPU device: {e}");
        }
        forget_pictures(&adapter);
        if let Some((hwnd, picture)) = still {
            picture.paint(hwnd);
        }
    }
    raw
}

fn handle_of(window: &slint::Window) -> Option<isize> {
    window
        .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        })
        .flatten()
}

/// Asks every picture in the window for its source. The notifier emptied the properties the pictures come from, but a
/// Slint binding keeps its last value, a texture of the lost device, until somebody reads it.
fn forget_pictures(adapter: &Rc<dyn WindowAdapter>) {
    let Some(tree) = WindowInner::from_pub(adapter.window()).try_component() else {
        return;
    };
    let _ = ItemRc::new_root(tree).visit_descendants(|item| {
        if let Some(i) = item.downcast::<ImageItem>() {
            i.as_pin_ref().source();
        } else if let Some(i) = item.downcast::<ClippedImage>() {
            i.as_pin_ref().source();
        }
        std::ops::ControlFlow::<()>::Continue(())
    });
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
        let generation = s.generation;
        LOST.fetch_max(generation, SeqCst);
        let reason = s
            .current
            .as_ref()
            .and_then(|c| removed(&c.gpu.device))
            .unwrap_or_else(|| "refused".into());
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
    let old = release();
    let worker = std::thread::Builder::new()
        .name("flare-gpu-recover".into())
        .spawn(move || {
            if let Some(old) = old {
                wait_until_released(old);
            }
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
        s.generation += 1;
        let current = watch(gpu, s.generation);
        let (card, name) = (current.card, current.gpu.adapter.get_info().name);
        s.current = Some(current);
        s.step = step;
        s.recovered_at = Some(Instant::now());
        Some((
            s.generation,
            card,
            name,
            s.recovering.take(),
            s.home,
            s.plan,
        ))
    });
    let Some((generation, card, adapter, since, home, plan)) = facts else {
        return;
    };
    fit_all();
    let ms = since.map_or(0, |t| t.elapsed().as_millis() as u64);
    log::info!(
        "GPU device {generation} is in use after {ms} ms: {adapter} ({:?}, LUID {:x})",
        card.kind,
        card.luid
    );
    crate::diag_ctl::crumb(
        "gpu-back",
        &[
            ("adapter", crate::diag_ctl::txt(&adapter)),
            ("luid", crate::diag_ctl::txt(&format!("{:x}", card.luid))),
            ("cpu", Value::from(card.cpu())),
            ("ms", Value::from(ms)),
            ("generation", Value::from(generation)),
        ],
    );
    if settles_for_less(home, card) {
        look_for_better(generation, home, card, plan);
    }
    show_main();
    crate::dictation_widget::gpu_is_back();
}

/// Flare draws on `now` for want of the card it started on: look for a better one now and then, until there is one or
/// this device is no longer the one in use.
fn look_for_better(generation: u64, home: Card, now: Card, plan: AlphaPlan) {
    let spawned = std::thread::Builder::new()
        .name("flare-gpu-look".into())
        .spawn(move || {
            let mut wait = LOOK_FIRST;
            let mut looks = 0;
            while now.cpu() || looks < LOOKS_ON_A_GPU {
                std::thread::sleep(wait); // sync-ok: a worker's own pause, never the UI thread
                if CURRENT.load(SeqCst) != generation || LOST.load(SeqCst) >= generation {
                    return;
                }
                if let Ok(gpu) = build(plan)
                    && better(home, now, Card::of(&gpu))
                {
                    let _ = slint::invoke_from_event_loop(move || {
                        // A loss that came first has its own worker.
                        if CURRENT.load(SeqCst) == generation && !waiting() {
                            arrived(gpu, 0);
                        }
                    });
                    return;
                }
                looks += 1;
                wait = next_look(wait);
            }
            log::info!("the GPU Flare started on did not come back; it stays on this one");
        });
    if let Err(e) = spawned {
        log::warn!("no look for a better GPU: {e}");
    }
}

/// Hands the current device to every window that has an older one, and asks each for a frame.
fn fit_all() {
    let todo = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let s = s.as_mut()?;
        s.windows.retain(|f| f.adapter.strong_count() > 0);
        let now = s.generation;
        let gpu = s.current.as_ref()?.gpu.clone();
        let old: Vec<_> = s
            .windows
            .iter()
            .filter(|f| f.generation != now)
            .filter_map(|f| f.adapter.upgrade())
            // A window with no OS window yet has no surface to replace: `ready` sees to it.
            .filter(|a| a.window().has_winit_window())
            .collect();
        Some((gpu, now, old))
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

/// True while a window's `RenderingTeardown` comes from here and not from Slint's own quit, and while what wgpu refuses
/// on this thread is about a window's new surface.
pub fn fitting() -> bool {
    FITTING.with(Cell::get)
}

/// [`fitting`] is true while this lives.
struct Fitting;

impl Fitting {
    fn start() -> Fitting {
        REFUSED.with(|r| *r.borrow_mut() = None);
        FITTING.with(|f| f.set(true));
        Fitting
    }
}

impl Drop for Fitting {
    fn drop(&mut self) {
        FITTING.with(|f| f.set(false));
    }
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
    let _fitting = Fitting::start();
    renderer
        .clear_graphics_context()
        .map_err(|e| e.to_string())?;
    let target: Box<dyn wgpu::DisplayAndWindowHandle> = Box::new(Arc::clone(&os));
    let Prepared {
        instance,
        adapter,
        device,
        queue,
    } = gpu.clone();
    e2e_refuse(&device);
    // Another window may show a phone's picture on this device already.
    let held = crate::device_region::hold_submits();
    let set = renderer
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
        .map_err(|e| e.to_string());
    drop(held);
    let refused = REFUSED.with(|r| r.borrow_mut().take());
    if let Err(e) = set.and(refused.map_or(Ok(()), Err)) {
        // No surface at all is safe (Slint skips the frame); one that was never configured panics at the next frame.
        let _ = renderer.clear_graphics_context();
        return Err(e);
    }
    // Straight from the OS window: Slint still waits for the frame that was held back, so its own request does nothing.
    os.request_redraw();
    Ok(())
}

// ---- the tests' side ----------------------------------------------------------------------------------------------

/// wgpu calls this a validation error, as it does a surface Windows refuses.
fn provoke_error(device: &wgpu::Device) {
    let _ = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::MAP_WRITE,
        mapped_at_creation: false,
    });
}

/// `--e2e` only: the healthy device refuses something in the middle of [`fit`].
fn e2e_refuse(device: &wgpu::Device) {
    if E2E_REFUSE
        .try_update(SeqCst, SeqCst, |n| n.checked_sub(1))
        .is_ok()
    {
        provoke_error(device);
    }
}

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

#[cfg(test)]
pub fn luid_for_test(device: &wgpu::Device) -> i64 {
    luid(&raw_device(device).unwrap())
}

fn lose() -> Result<(), String> {
    let device = STATE.with(|s| {
        let s = s.borrow();
        let current = s.as_ref()?.current.as_ref()?;
        Some(current.gpu.device.clone())
    });
    remove_device(&device.ok_or("Flare has no GPU device")?)
}

/// `--e2e` only: loses the device, now or inside the next frame. `fail` tries for a new one then find no adapter, and
/// with `cpu` the next one found is the CPU adapter. `refuse` windows' surfaces are refused by the new device.
pub fn e2e_lose(in_frame: bool, fail: u32, refuse: u32, cpu: bool) -> Result<(), String> {
    E2E_FAIL.store(fail, SeqCst);
    E2E_REFUSE.store(refuse, SeqCst);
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
        let current = s.current.as_ref();
        serde_json::json!({
            "generation": s.generation,
            "recovering": s.recovering.is_some(),
            "lost": s.lost(),
            "losses": s.losses,
            "cpu": current.is_some_and(|c| c.card.cpu()),
            "adapter": current.map(|c| c.gpu.adapter.get_info().name),
            "luid": current.map(|c| format!("{:x}", c.card.luid)),
            "home": format!("{:x}", s.home.luid),
            "spare": s.born == SPARE,
            "held": HELD.load(SeqCst),
            "resized_again": RESIZED_AGAIN.get(),
            "windows": s.windows.iter().map(|f| f.generation).collect::<Vec<_>>(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_while_a_device_is_made_is_a_failed_try() {
        assert_eq!(caught(|| Ok(1)), Ok(1));
        assert_eq!(caught(|| Err::<u8, _>("none".into())), Err("none".into()));
        assert!(
            caught(|| -> Result<u8, String> { panic!("an adapter went away (test)") }).is_err()
        );
    }

    /// Rule 1826: only the one refusal that a second try heals is let through. Every other error still ends Flare.
    #[test]
    fn only_a_resize_refused_for_a_busy_gpu_is_tried_again() {
        use wgpu::wgc::{error::ContextError, present::ConfigureSurfaceError as E};
        let error = |source: E| {
            let description = source.to_string();
            wgpu::Error::Validation {
                source: Box::new(ContextError {
                    fn_ident: "Surface::configure",
                    source: Box::new(source),
                    label: String::new(),
                }),
                description,
            }
        };
        assert!(gpu_was_busy(&error(E::GpuWaitTimeout)));
        assert!(!gpu_was_busy(&error(E::ZeroArea)));
        assert!(!gpu_was_busy(&error(E::PreviousOutputExists)));
        // The words alone do not count.
        let words: Box<dyn std::error::Error + Send + Sync> = E::GpuWaitTimeout.to_string().into();
        assert!(!gpu_was_busy(&wgpu::Error::Validation {
            source: words,
            description: E::GpuWaitTimeout.to_string(),
        }));
    }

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
    fn the_looks_for_a_better_gpu_slow_down_to_one_a_minute() {
        let mut d = LOOK_FIRST;
        let mut all = vec![d.as_secs()];
        for _ in 0..5 {
            d = next_look(d);
            all.push(d.as_secs());
        }
        assert_eq!(all, [5, 10, 20, 40, 60, 60]);
    }

    #[test]
    fn a_better_card_is_looked_for_until_the_first_one_is_back() {
        let card = |vendor, luid, kind| Card {
            luid,
            vendor,
            device: 7,
            kind,
        };
        use wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu};
        let home = card(1, 10, DiscreteGpu);
        // One card listed twice, or listed anew by a driver install.
        let again = card(1, 11, DiscreteGpu);
        let other = card(3, 14, DiscreteGpu);
        let small = card(2, 12, IntegratedGpu);
        let cpu = card(9, 13, Cpu);
        assert!(!settles_for_less(home, home));
        assert!(!settles_for_less(home, again));
        for now in [other, small, cpu] {
            assert!(settles_for_less(home, now), "{now:?}");
            assert!(better(home, now, again), "{now:?}");
            assert!(!better(home, now, now), "{now:?}");
        }
        assert!(better(home, cpu, small), "a step up on the way home");
        assert!(!better(home, small, cpu));
        // A PC that started on its small GPU is glad of the big one.
        assert!(!settles_for_less(small, home));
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
        provoke_error(&gpu.device);
        let lost = Card::of(&gpu);
        let raw = raw_device(&gpu.device).unwrap();
        assert!(holders(&raw) > 1);
        drop((current, gpu));
        wait_until_released(raw);

        // Nothing holds the lost device any more, so Windows gives a new one on the very same adapter.
        let gpu = crate::backend::build_prepared_on(AlphaPlan::NONE, false).expect("a new device");
        assert_eq!(Card::of(&gpu), lost);
        // A working device that refuses something while a window is fitted to it: noted, no panic.
        let current = watch(gpu.clone(), 42);
        let fitting = Fitting::start();
        provoke_error(&gpu.device);
        drop(fitting);
        assert!(REFUSED.with(|r| r.borrow_mut().take()).is_some());
        drop((current, gpu));
        std::thread::sleep(Duration::from_millis(100)); // sync-ok: a test gives the watch thread time to end
        assert_eq!(LOST.load(SeqCst), 41, "a device let go is not a lost one");
    }

    /// The CPU adapter draws on after its device was removed, so that device must outlive its last frame. Only a lost one
    /// is kept: a healthy device goes when nobody uses it.
    #[test]
    fn a_lost_device_of_the_cpu_adapter_is_kept() {
        let Ok(gpu) = crate::backend::build_prepared_on(AlphaPlan::NONE, true) else {
            eprintln!("skipping: no CPU adapter");
            return;
        };
        let raw = raw_device(&gpu.device).unwrap();
        gpu.device.on_uncaptured_error(Arc::new(|_| {}));
        assert!(!lost_on_cpu(&gpu.device));
        let before = holders(&raw);
        keep_if_cpu(&gpu.device, &gpu.queue);
        remove_for_test(&gpu.device);
        assert!(lost_on_cpu(&gpu.device));
        keep_if_cpu(&gpu.device, &gpu.queue);
        drop(gpu);
        let left = holders(&raw);
        assert!(left > 1, "kept: {left} references, {before} before");
    }

    #[test]
    fn a_raise_before_the_first_show_waits_for_it() {
        assert!(!raise_waits());
        raise_when_shown(Rc::new(|| {}));
        assert!(raise_waits());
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
