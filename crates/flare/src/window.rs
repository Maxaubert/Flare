//! The Slint window: wires the chrome, the grid host, the renderer notifier, the winit filter,
//! the saved position and size, the hand-off server and the quit to [`AppCtl`].
//!
//! Source: M2 Task 27 (the winit filter, `shutdown`), Prism Terminal's `index.ts`
//! (`createWindow`, `win.on('close')`, `second-instance`) and `windowState.ts`.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use flare_render::glyph::GlyphSource;
use flare_render::raster::{DEFAULT_FAMILIES, Rasterizer};
use flare_render::stats::{FrameTrace, TracePhase};
use flare_settings::kv::{FileBackend, PrefStore};
use flare_settings::look::LookStore;
use flare_tabs::tabs_store::TabsStore;
use flare_term::caret_hold::CaretPos;
use flare_term::handle::TermHandle;
use flare_term::keys::KeyEvent;
use flare_term::pty::PortableSpawner;
use flare_term::session::{RealShells, SessionManager};
use flare_win::argv::{folders_from_argv, own_files};
use flare_win::clipboard_port::CLIPBOARD_WRITE_MAX;
use flare_win::dblclick::system_double_click;
use flare_win::edge_watch::{EdgeNear, EdgeWatch, FAR, PointF, RectF, real_cursor_phys};
#[cfg(not(target_os = "macos"))]
use flare_win::monitors::work_areas;
use flare_win::pick::{ParentWindow, PickOptions, pick_folder};
use flare_win::session_end::SessionEndWatch;
use flare_win::single_instance::{Handoff, InstanceGuard, InstanceNames, PipeServer, serve};
use flare_win::window_state::{Area, MIN_WINDOW, Observed, WindowState, WindowStateStore};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::dpi::{PhysicalPosition, PhysicalSize};
use slint::winit_030::winit::event::{
    ElementState, Ime, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent,
};
use slint::winit_030::winit::keyboard::ModifiersState;
use slint::winit_030::winit::window::WindowLevel;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{CloseRequestResponse, ComponentHandle, GraphicsAPI, RenderingState};
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW,
};

use crate::appctl::{AppCtl, Backends, CloseDecision, Deps, KeyOutcome, Post, TermPorts, UiMsg};
use crate::backend::BackendOutcome;
use crate::click_watch::{Areas, ClickWatch, Dead, Ran};
use crate::config::{Args, RendererChoice};
use crate::drawer_paint::DrawerPaint;
use crate::e2e;
use crate::font_ctl::FontCtl;
use crate::frame_ctl::{SlintWake, WindowFrame};
use crate::host::{GridHost, GridPainter};
use crate::ime::{CaretFollower, ime_area};
use crate::keymap::{key_event_from_parts, reserved_for_slint};
use crate::live::{
    LiveSource, ScrollPhase, WheelAccum, WheelGate, WheelStep, cell_at, wheel_is_terminals,
};
use crate::look_ctl::LookCtl;
use crate::memory::process_memory;
use crate::shell_drawer::{
    DrawerParts, DrawerView, Typing, drawer_options, typing_in, typing_target,
};
use crate::startup::{Profile, RaiseStep, raise_plan};
use crate::tab_host::TabHost;
use crate::{AppWindow, HelpBridge};
use flare_term::mac_keys::PtyKey;

/// How long the state files wait before they are written (Prism Terminal's debounce).
const SAVE_DELAY: Duration = Duration::from_millis(400);
/// How long after the start the orphaned console hosts are looked for: the start itself has the machine first.
#[cfg(windows)]
const CONSOLE_SWEEP_MS: u64 = 30_000;

/// The first instance's claim on the profile: the lock, kept for the whole run, and its
/// hand-off server.
pub struct Instance {
    pub profile: Profile,
    /// The hand-off server, started by `main` right after the lock, BEFORE the backend and the
    /// window: a second launch that starts while this one is still creating its window must
    /// find the pipe within its wait. Declared before `_guard`, so it stops first.
    /// Shared with the controller, which stops it at the start of the end of life: a hand-off
    /// that lands while the shells are being killed would be written, acknowledged and dropped.
    pub server: Rc<RefCell<Option<PipeServer>>>,
    /// Where the server's hand-offs wait until the controller exists.
    pub sink: HandoffSink,
    /// Held only so the lock lasts as long as the run.
    pub _guard: Option<InstanceGuard>,
}

impl Instance {
    /// Starts the hand-off server for `names`; a failure is logged and the run goes on without it.
    pub fn start(profile: Profile, names: InstanceNames, guard: Option<InstanceGuard>) -> Self {
        let sink = HandoffSink::default();
        let server = match serve(&names, {
            let sink = sink.clone();
            move |h| sink.deliver(h)
        }) {
            Ok(s) => Some(s),
            Err(e) => {
                log::warn!("the hand-off server did not start: {e}");
                None
            }
        };
        Self {
            profile,
            server: Rc::new(RefCell::new(server)),
            sink,
            _guard: guard,
        }
    }
}

/// Hand-offs that arrive before the controller exists are kept here; once attached, each goes
/// straight to `post` (in arrival order: both paths post under the lock).
#[derive(Clone, Default)]
pub struct HandoffSink(Arc<Mutex<SinkState>>);

#[derive(Default)]
struct SinkState {
    early: Vec<Handoff>,
    post: Option<Post>,
}

impl HandoffSink {
    fn lock(&self) -> std::sync::MutexGuard<'_, SinkState> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The pipe thread's callback.
    pub fn deliver(&self, h: Handoff) {
        let mut s = self.lock();
        match &s.post {
            Some(post) => post(UiMsg::Handoff(h)),
            None => s.early.push(h),
        }
    }

    /// The controller is ready: what came early is posted now, the rest as it arrives.
    pub fn attach(&self, post: Post) {
        let mut s = self.lock();
        for h in std::mem::take(&mut s.early) {
            post(UiMsg::Handoff(h));
        }
        s.post = Some(post);
    }
}

/// Where the window opens, made safe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InitialWindow {
    /// Physical position, `None` for "let the system place it".
    pub pos: Option<(i32, i32)>,
    /// Logical size.
    pub logical_size: (u32, u32),
    pub maximise: bool,
}

/// The saved state made safe: never under the minimum, and a position only when some monitor
/// would still show the window (`parse_window_state` did the same work already; this is the
/// belt for a state that did not come from the file).
pub fn initial_window(state: &WindowState, areas: &[Area]) -> InitialWindow {
    let w = state.width.max(MIN_WINDOW.0);
    let h = state.height.max(MIN_WINDOW.1);
    let scale = if state.scale.is_finite() && state.scale > 0.0 {
        state.scale
    } else {
        1.0
    };
    let pos = match (state.x, state.y) {
        (Some(x), Some(y)) => {
            let pw = (f64::from(w) * scale).round() as i32;
            let ph = (f64::from(h) * scale).round() as i32;
            let shown = areas.is_empty()
                || areas.iter().any(|a| {
                    x < a.x + a.width && x + pw > a.x && y < a.y + a.height && y + ph > a.y
                });
            shown.then_some((x, y))
        }
        _ => None,
    };
    InitialWindow {
        pos,
        logical_size: (w as u32, h as u32),
        maximise: state.maximised,
    }
}

/// The extended style of an `--e2e` window: it can never take the focus or the foreground, and
/// it stays off the taskbar.
#[cfg(windows)]
pub fn e2e_ex_style(current: u32) -> u32 {
    (current | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterAction {
    PreventDefault,
    Propagate,
}

/// What the winit filter does with an `AppCtl` key outcome, and whether the pty gets the key.
pub fn key_outcome_to_filter(o: KeyOutcome) -> (FilterAction, bool) {
    match o {
        KeyOutcome::Consumed => (FilterAction::PreventDefault, false),
        KeyOutcome::Pty => (FilterAction::PreventDefault, true),
        KeyOutcome::Slint => (FilterAction::Propagate, false),
    }
}

fn to_event_result(a: FilterAction) -> EventResult {
    match a {
        FilterAction::PreventDefault => EventResult::PreventDefault,
        FilterAction::Propagate => EventResult::Propagate,
    }
}

/// The overlay text: renderer, grid painter, frame statistics and memory.
fn overlay_text(
    effective: RendererChoice,
    fallback: Option<&str>,
    painter: GridPainter,
    frame: &str,
    memory: &str,
) -> String {
    let renderer = match (effective, fallback) {
        (RendererChoice::Gpu, _) => "GPU (femtovg-wgpu)".to_string(),
        (RendererChoice::Software, Some(reason)) => format!("software (fallback: {reason})"),
        (RendererChoice::Software, None) => "software".to_string(),
    };
    let grid = match painter {
        GridPainter::Gpu => "wgpu",
        GridPainter::Cpu => "cpu",
    };
    format!("renderer: {renderer}\ngrid: {grid}\nframe: {frame}\nmemory: {memory}")
}

/// Fires once: the first call to `fire` answers true, every later one false.
#[derive(Debug, Default)]
struct Once(bool);

impl Once {
    fn fire(&mut self) -> bool {
        !std::mem::replace(&mut self.0, true)
    }
}

/// Without a rendering notifier, a repaint is due when the grid is dirty.
fn repaint_due(dirty: bool) -> bool {
    dirty
}

/// How often the software path looks for a dirty grid (one display frame at 60 Hz).
const FRAME_POLL: Duration = Duration::from_millis(16);

/// The software path, a wake-up from a shell just landed: paint now when the grid is dirty and the
/// last paint is a whole frame ago; else leave it to the poll timer, which comes within one frame.
/// So output never waits for a wake AND then for the timer (M10 Task 67, step 3).
fn paint_on_wake(since_last_paint: Duration, dirty: bool) -> bool {
    dirty && since_last_paint >= FRAME_POLL
}

/// At most one `HostWake` is queued on the event loop however fast the output arrives: the shell
/// threads call `try_queue`, the UI thread calls `delivered` as it takes the message.
#[derive(Default)]
struct WakeGate(AtomicBool);

impl WakeGate {
    /// True when the caller must queue a wake-up; false when one is already on its way.
    fn try_queue(&self) -> bool {
        !self.0.swap(true, Ordering::SeqCst)
    }

    /// The queued wake-up is being handled: the next output may queue a new one.
    fn delivered(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

thread_local! {
    /// The software path's paint-on-wake hook (UI thread only); empty on the GPU path, where the
    /// notifier paints in `BeforeRendering` after the `request_redraw` a wake-up makes.
    static SOFTWARE_PAINT: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

type CtlRc = Rc<RefCell<AppCtl>>;

/// The render notifier's weak slot for the device panel's ring frames (like `slide_ctl`).
type DeviceFramesSlot =
    Rc<RefCell<Option<std::rc::Weak<RefCell<crate::device_frames::DeviceFrames>>>>>;

/// Runs `f` on the device frames when they exist and are free (`try_borrow_mut` only: the notifier never waits).
fn with_device_frames<R>(
    slot: &DeviceFramesSlot,
    f: impl FnOnce(&mut crate::device_frames::DeviceFrames) -> R,
) -> Option<R> {
    let rc = slot.borrow().as_ref().and_then(std::rc::Weak::upgrade)?;
    let mut frames = rc.try_borrow_mut().ok()?;
    Some(f(&mut frames))
}
/// The shell the grid shows now: kept by the `set_grid_source` dependency, read by the filter.
pub(crate) type FrontCell = Rc<RefCell<Option<Arc<TermHandle>>>>;

thread_local! {
    /// The controller the worker threads' messages land on. Filled at startup, emptied at exit.
    static APP_CTL: RefCell<Option<(CtlRc, slint::Weak<AppWindow>)>> = const { RefCell::new(None) };
}

/// The production `post`: a worker's message hops onto the event loop and lands on `AppCtl`.
/// Wake-ups are coalesced: at most one is queued however fast the output arrives.
fn make_post() -> Post {
    let gate = Arc::new(WakeGate::default());
    Arc::new(move |msg: UiMsg| {
        let is_wake = matches!(msg, UiMsg::HostWake);
        if is_wake && !gate.try_queue() {
            return;
        }
        let gate = Arc::clone(&gate);
        let queued = slint::invoke_from_event_loop(move || {
            if is_wake {
                gate.delivered();
            }
            deliver_on_ui(msg);
            if is_wake {
                // The software path has no notifier: paint what the wake-up changed.
                let hook = SOFTWARE_PAINT.with(|h| h.borrow().clone());
                if let Some(paint) = hook {
                    paint();
                }
            }
        });
        if queued.is_err() {
            log::debug!("post: event loop closed");
        }
    })
}

/// On the UI thread: hands `msg` to the controller. A message after the window closed is
/// dropped; one that finds the controller busy (a re-entrant moment) goes to the back of the
/// queue instead of being lost (a lost `RestoreDone` would leave placeholders forever).
fn deliver_on_ui(msg: UiMsg) {
    let target = APP_CTL.with(|cell| cell.borrow().clone());
    let Some((ctl, weak)) = target else { return };
    if weak.upgrade().is_none() {
        return;
    }
    match ctl.try_borrow_mut() {
        Ok(mut c) => c.on_msg(msg),
        Err(_) => {
            if slint::invoke_from_event_loop(move || deliver_on_ui(msg)).is_err() {
                log::debug!("post: event loop closed");
            }
        }
    }
}

/// The window's HWND, once it has one and was shown: winit writes its own styles at the first show, over what is set before.
pub(crate) fn hwnd_of(app: &AppWindow) -> Option<isize> {
    #[cfg(windows)]
    if crate::gpu_recovery::main_is_unshown() {
        return None;
    }
    app.window()
        .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        })
        .flatten()
}

/// The window's own handle, shown or not (its content view on a Mac): what the web views sit in. A child window minds
/// none of the styles winit writes at the first show, so it does not wait for it as [`hwnd_of`] does (rule 1987).
pub(crate) fn any_window_handle(app: &AppWindow) -> Option<isize> {
    app.window()
        .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            RawWindowHandle::AppKit(h) => Some(h.ns_view.as_ptr() as isize),
            _ => None,
        })
        .flatten()
}

/// The geometry of the frame about to be presented (rule 1324, the pulse watch).
fn present_geom(app: &AppWindow) -> crate::pulse_watch::PresentGeom {
    let win = app.window().size();
    let tex = app.get_grid_image().size();
    #[cfg(target_os = "macos")]
    let layer = native_view_of(app)
        .and_then(flare_win::metal_layer::geom)
        .map(|l| crate::pulse_watch::LayerGeom {
            drawable_w: l.drawable_w,
            drawable_h: l.drawable_h,
            bounds_w: l.bounds_w,
            bounds_h: l.bounds_h,
            scale: l.scale,
            window_scale: l.window_scale,
            opaque: l.opaque,
            tagged: l.tagged,
        });
    #[cfg(not(target_os = "macos"))]
    let layer = None;
    crate::pulse_watch::PresentGeom {
        win_w: win.width,
        win_h: win.height,
        box_x: app.get_grid_box_x_phx(),
        box_y: app.get_grid_box_y_phx(),
        box_w: app.get_grid_box_w_phx(),
        box_h: app.get_grid_box_h_phx(),
        tex_w: tex.width,
        tex_h: tex.height,
        frozen_w: app.get_grid_frozen_width() * app.window().scale_factor(),
        layer,
    }
}

/// The window's native handle for the window-level calls (park, frame, chrome): the HWND on
/// Windows, the content `NSView` on macOS (`flare_win::ns_window`, `chrome` and `window_park` take
/// that). Everything that needs a real HWND keeps `hwnd_of`.
pub(crate) fn native_view_of(app: &AppWindow) -> Option<isize> {
    #[cfg(windows)]
    if crate::gpu_recovery::main_is_unshown() {
        return None;
    }
    any_window_handle(app)
}

/// Where the window is put before its first show: the parking spot under `--e2e`, else nowhere
/// in particular (the saved or default place applies).
pub fn e2e_first_position(e2e: bool) -> Option<(i32, i32)> {
    e2e.then(flare_win::window_park::parked_origin)
}

/// Pure (rule 301): whether the window is born and kept parked: under `--e2e`, and for `--start-hidden` (a Flare started
/// hidden for a remote link or `flare open`) until its first raise. One park code for both.
pub fn parked_start(e2e: bool, background: bool) -> bool {
    e2e || background
}

/// The extended style a `--start-hidden` window gets back at its first raise: it may take the focus again and it is a
/// normal window with a taskbar button.
#[cfg(windows)]
pub fn background_raised_style(current: u32) -> u32 {
    (current & !(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW)) | WS_EX_APPWINDOW
}

/// A `--start-hidden` window's first raise (rules 301, 302): off the parking spot to its saved place (else near the
/// primary screen's corner), with its normal style and its taskbar button back, so the raise that follows brings it
/// forward. On a Mac the park lets go first: a regular app again, the window opaque and taking clicks.
fn unpark_background(app: &AppWindow, home: Option<(i32, i32)>) {
    // Without a handle yet (0) the park still lets go, so the park timer that finds it later parks nothing.
    #[cfg(target_os = "macos")]
    flare_win::window_park::unpark(native_view_of(app).unwrap_or(0));
    #[cfg(windows)]
    if let Some(h) = hwnd_of(app) {
        let hwnd = h as *mut std::ffi::c_void;
        // SAFETY: `hwnd` is this process's own live window on the UI thread; reading and writing its extended style
        // touches no memory of ours.
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, background_raised_style(current) as isize);
        }
    }
    let corner = app
        .window()
        .with_winit_window(|w| {
            #[cfg(windows)]
            {
                use slint::winit_030::winit::platform::windows::WindowExtWindows;
                w.set_skip_taskbar(false);
            }
            w.primary_monitor().map(|m| m.position())
        })
        .flatten()
        .map(|p| (p.x + 80, p.y + 80));
    if let Some((x, y)) = home.or(corner) {
        app.window()
            .set_position(slint::PhysicalPosition::new(x, y));
    }
}

/// Gives an `--e2e` window the no-activate style, so it can never take the foreground.
#[cfg(windows)]
fn apply_e2e_style_to(hwnd: isize) {
    let hwnd = hwnd as *mut std::ffi::c_void;
    // SAFETY: `hwnd` is this process's own live window on the UI thread; reading and writing its
    // extended style touches no memory of ours.
    unsafe {
        let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, e2e_ex_style(current) as isize);
    }
}

/// macOS: no window handle style to set (the Mac E2E is an accessory app, port plan "Ongoing").
#[cfg(not(windows))]
fn apply_e2e_style_to(_hwnd: isize) {}

/// How often the `--e2e` window looks for its handle, and how many looks it makes (about 10 s).
const E2E_HANDLE_POLL_MS: u64 = 10;
const E2E_HANDLE_POLLS: u32 = 1000;

/// What one look for the `--e2e` window's handle decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandlePoll {
    /// The window exists: style and park it.
    Found(isize),
    /// Not yet: look again.
    Wait,
    /// Looked `max` times in vain: say so and stop.
    GiveUp,
}

/// The debounced stores a run keeps: tabs, window, prefs, panels and the plugins' hub (its plugins' own stores).
type Stores = (
    Arc<TabsStore>,
    Arc<WindowStateStore>,
    PrefStore,
    Arc<flare_surfaces::store::PanelStore>,
    Arc<flare_mods::Hub>,
);

/// Every debounced store written now: the logoff closure and the end of `run`.
fn flush_stores(
    tabs: &TabsStore,
    window: &WindowStateStore,
    prefs: &PrefStore,
    panels: &flare_surfaces::store::PanelStore,
    plugins: &flare_mods::storage::Storage,
) {
    window.flush();
    tabs.flush();
    prefs.flush();
    panels.flush();
    // A plugin's last storage.set may still wait out its spacing on a writer the exit would end (rule 1328).
    plugins.flush_all();
}

/// Pure: the decision of look number `polls` (counted from 0) given what `hwnd_of` answered.
pub fn poll_handle(polls: u32, max: u32, hwnd: Option<isize>) -> HandlePoll {
    match hwnd {
        Some(h) => HandlePoll::Found(h),
        None if polls + 1 >= max => HandlePoll::GiveUp,
        None => HandlePoll::Wait,
    }
}

/// One look for the window's handle, counted in `polls`. While the window waits for its GPU device (rule 1824) the looks
/// do not count: what needs the handle must still be set up when that wait was a long one.
fn look_for_handle(polls: &mut u32, hwnd: Option<isize>) -> HandlePoll {
    #[cfg(windows)]
    if crate::gpu_recovery::main_is_unshown() {
        return HandlePoll::Wait;
    }
    let decision = poll_handle(*polls, E2E_HANDLE_POLLS, hwnd);
    *polls += 1;
    decision
}

/// Runs `f` with the window's handle, as `handle` reads it, as soon as it has one, or logs `give_up`. Right after
/// `show()` there is none: the winit backend makes the native window only once the event loop runs, so a short timer
/// looks until it exists. Keep the returned timer alive for the run.
fn run_when_handle_ready(
    app: &AppWindow,
    handle: fn(&AppWindow) -> Option<isize>,
    give_up: String,
    f: impl FnOnce(&AppWindow, isize) + 'static,
) -> Rc<slint::Timer> {
    let timer = Rc::new(slint::Timer::default());
    let weak_timer = Rc::downgrade(&timer);
    let weak = app.as_weak();
    let mut f = Some(f);
    let mut polls = 0u32;
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(E2E_HANDLE_POLL_MS),
        move || {
            let Some(app) = weak.upgrade() else { return };
            match look_for_handle(&mut polls, handle(&app)) {
                HandlePoll::Wait => return,
                HandlePoll::Found(h) => {
                    if let Some(f) = f.take() {
                        f(&app, h);
                    }
                }
                HandlePoll::GiveUp => log::warn!("{give_up}"),
            }
            if let Some(t) = weak_timer.upgrade() {
                t.stop();
            }
        },
    );
    timer
}

/// Styles and parks the `--e2e` window as soon as it has a handle. Keep the returned timer alive for the run.
fn park_e2e_window_when_ready(app: &AppWindow) -> Rc<slint::Timer> {
    run_when_handle_ready(
        app,
        native_view_of,
        "e2e: the window never got a handle, it is not parked".to_string(),
        |_, h| {
            apply_e2e_style_to(h);
            flare_win::window_park::park(h);
            log::info!("e2e: the window is styled and parked");
        },
    )
}

/// The window frame (Task 25): the edge and the dark or light frame. It needs the handle of the window.
/// Returns false when there is no handle yet (nothing is attached then).
fn attach_window_frame(
    app: &AppWindow,
    frame: &Rc<RefCell<Option<WindowFrame>>>,
    look: &Rc<RefCell<LookCtl>>,
    e2e: bool,
) -> bool {
    let now = Instant::now();
    let Some(mut m) = WindowFrame::new(app, e2e) else {
        return false;
    };
    // The handle exists: the frameless window gets its resize edges and corners (winit gives it no
    // non-client border, so Windows alone answers every point with the client). macOS: AppKit keeps
    // its own edges; the traffic lights move into the top row instead.
    if let Some(view) = native_view_of(app) {
        flare_win::resize_edges::install(view);
        #[cfg(target_os = "macos")]
        if !flare_win::chrome::install(view) {
            log::warn!("the traffic lights could not be placed in the top row");
        }
    }
    // No polling: the frame arms a one-shot wake only while the border is due.
    m.set_wake(Box::new(SlintWake::new(Rc::downgrade(frame))), now);
    m.on_window_state(
        app.window().is_maximized(),
        app.window().is_fullscreen(),
        now,
    );
    if let Ok(mut l) = look.try_borrow_mut() {
        l.attach_frame(m);
    }
    true
}

/// Attaches the window frame as soon as the window has a handle (looking as often as the
/// `--e2e` park timer does). Keep the returned timer alive for the run.
fn attach_frame_when_ready(
    app: &AppWindow,
    frame: &Rc<RefCell<Option<WindowFrame>>>,
    look: &Rc<RefCell<LookCtl>>,
    e2e: bool,
) -> Rc<slint::Timer> {
    let (frame, look) = (frame.clone(), look.clone());
    run_when_handle_ready(
        app,
        native_view_of,
        "the window never got a handle, so its edge follows no theme".to_string(),
        move |app, _| {
            attach_window_frame(app, &frame, &look, e2e);
        },
    )
}

/// Runs `f` with the window's handle as soon as it has one (looking as often as the `--e2e` park
/// timer does). Right after `show()` there is none: the winit backend makes the native window only
/// once the event loop runs, so a step that asked then got nothing and was skipped for good (the
/// taskbar badge never showed, 2026-10-26). Keep the returned timer alive for the run.
#[cfg(windows)]
fn when_handle_ready(
    app: &AppWindow,
    what: &'static str,
    f: impl FnOnce(&AppWindow, isize) + 'static,
) -> Rc<slint::Timer> {
    let give_up = format!("the window never got a handle, so {what} is not set up");
    run_when_handle_ready(app, hwnd_of, give_up, f)
}
/// macOS: what waits for an HWND (the hung-window watchdog, the exe's icon, the taskbar overlay) has no
/// Mac meaning, and `hwnd_of` never answers there: polling it only ended in a false "never got a handle"
/// warning 10 s into every run (seen in the Mac E2E, rule 1108). The Dock badge is set up without a handle.
#[cfg(not(windows))]
fn when_handle_ready(
    _app: &AppWindow,
    _what: &'static str,
    _f: impl FnOnce(&AppWindow, isize) + 'static,
) -> Rc<slint::Timer> {
    Rc::new(slint::Timer::default())
}

/// Pure (rule 1117): whether the window is minimised, from Slint's state and, when there is one, the
/// system's own answer. On macOS a window miniaturised by Cmd+M, the yellow light or the hook gets no
/// resize, so Slint's state, which it updates on a resize, stayed "not minimised" and the marks kept
/// moving behind the Dock (indicatorStyles on the runner). The system's answer wins when it gives one.
pub fn minimised_from(slint_says: bool, system_says: Option<bool>) -> bool {
    system_says.unwrap_or(slint_says)
}

/// Whether the window is minimised (see `minimised_from`): winit's `is_minimized`, read live from the native
/// window (`IsIconic` on Windows, `isMiniaturized` on macOS), else Slint's own state (a window with no winit
/// window, as in the tests).
///
/// Rule 1528: Windows read Slint's state alone, and Slint updates it only after the window hook has seen the
/// resize, so the geometry event of a minimise read "not minimised" and the one of a restore read "minimised".
/// The controller missed the change and the agent marks stood still after a restore.
pub fn is_minimised(window: &slint::Window) -> bool {
    use slint::winit_030::WinitWindowAccessor;
    let system = window.with_winit_window(|w| w.is_minimized()).flatten();
    minimised_from(window.is_minimized(), system)
}

/// Brings the window forward the way `raise_plan` says (under `--e2e` it only shows).
fn raise_window(app: &AppWindow, e2e: bool) {
    let minimised = is_minimised(app.window());
    for step in raise_plan(e2e, minimised) {
        app.window().with_winit_window(|w| match step {
            RaiseStep::ShowInactive | RaiseStep::Show => w.set_visible(true),
            RaiseStep::Restore => w.set_minimized(false),
            RaiseStep::TopmostOn => w.set_window_level(WindowLevel::AlwaysOnTop),
            RaiseStep::Focus => w.focus_window(),
            RaiseStep::TopmostOff => w.set_window_level(WindowLevel::Normal),
        });
    }
}

/// What the window says about itself, for the saved bounds.
fn observe(window: &slint::Window) -> Observed {
    let size = window.size();
    let pos = window.position();
    Observed {
        width_phys: size.width as i32,
        height_phys: size.height as i32,
        x: pos.x,
        y: pos.y,
        scale: f64::from(window.scale_factor()),
        maximised: window.is_maximized(),
        minimised: is_minimised(window),
        fullscreen: window.is_fullscreen(),
    }
}

/// The Settings controller's ports (Task 41), made real in Task 44: the diagnostics control on the
/// profile folder and the copyright line of the licence.
#[allow(clippy::too_many_arguments)] // one call site; each port is a different thing
fn settings_deps(
    app: &AppWindow,
    prefs: &PrefStore,
    post: Post,
    profile: PathBuf,
    open_url: Rc<dyn Fn(&str)>,
    e2e_on: bool,
    verb: Arc<dyn flare_settings::verb::ExplorerVerb>,
) -> crate::settings_ctl::SettingsDeps {
    let weak = app.as_weak();
    crate::settings_ctl::SettingsDeps {
        prefs: prefs.clone(),
        look: LookStore::new(prefs.clone()),
        diag: Rc::new(crate::startup::DiagPort(
            flare_diag::control::DiagControl::with_log(&profile, flare_diag::writer::main()),
        )),
        verb,
        // Under --e2e a stand-in: a scenario never restarts Explorer (rule 1263).
        shell_restart: if e2e_on {
            Arc::new(flare_settings::app_icon::FakeShellRestart::new())
        } else {
            Arc::new(flare_win::shell_restart::SystemShellRestart)
        },
        dictation: Rc::new(crate::dictation_page::DictationPageProvider),
        pick_folder: Rc::new(move |default_dir, answer| {
            let parent = weak
                .upgrade()
                .and_then(|a| hwnd_of(&a))
                .map(|hwnd| ParentWindow { hwnd });
            // Under --e2e an unset seam is a cancel (an empty value): no real dialog shows.
            let seam = e2e::global().dialog_seam(&["FLARE_E2E", "_PICK"].concat(), "", |_| true);
            pick_folder(
                PickOptions {
                    parent,
                    default_dir,
                    fallback_dir: None,
                    seam,
                },
                move |p| answer(p),
            );
        }),
        open_path: Rc::new(move |p: &Path| {
            let text = p.to_string_lossy();
            if flare_term::web_url::is_web_url(&text) {
                open_url(&text);
            } else if e2e_on {
                // Under --e2e nothing opens; the attempt is recorded in the log instead.
                log::info!("e2e: open {text} (nothing opened)");
                crate::openers::record_window_open(p);
            } else {
                // Explorer by its absolute path (never the bare name, which a copy beside the exe
                // would answer), started on a worker so the window never waits on it.
                let path = text.into_owned();
                let spawned = std::thread::Builder::new()
                    .name("flare-open-path".into())
                    .spawn(move || {
                        if let Err(e) = flare_win::openers::explorer_open_path(&path) {
                            log::warn!("open failed: {e}");
                        }
                    });
                if let Err(e) = spawned {
                    log::warn!("open did not start: {e}");
                }
            }
        }),
        clipboard: Rc::new(|_: &str| {}),
        shell_list: Arc::new(|| {
            flare_shells::detect::cached_shells()
                .iter()
                .map(|d| (d.id.clone(), d.name.clone()))
                .collect()
        }),
        face_of: Rc::new(|id: &str| {
            flare_theme::fonts::font_families(id)
                .into_iter()
                .next()
                .unwrap_or_default()
        }),
        agent_colours: {
            let prefs = prefs.clone();
            Rc::new(move || crate::settings_ctl::agent_colours_in_force(&prefs))
        },
        post,
        version: crate::app_facts::version().to_string(),
        copyright: crate::startup::copyright_line(crate::startup::LICENCE),
        e2e: e2e_on,
        clock: Rc::new(crate::ui_clock::monotonic_ms),
        still: Rc::new(|| !crate::e2e::animations_enabled()),
    }
}

/// Hands the probes the renderer the run really got (`Hello` and `app.state` report it).
fn tell_renderer(effective: RendererChoice, fallback: Option<&str>, scale: f32) {
    let word = match (effective, fallback) {
        (_, Some(why)) => format!("software (fallback: {why})"),
        (RendererChoice::Gpu, None) => "gpu".to_string(),
        (RendererChoice::Software, None) => "software".to_string(),
    };
    crate::e2e_hook::set_hello_info(&word, scale);
}

/// Under `--e2e`, hands the probes the grid host's cell size after each frame.
fn note_cell_for_e2e(host: &GridHost) {
    if crate::e2e::global().on() {
        let m = host.metrics();
        crate::e2e_hook::set_cell(m.cell_w, m.cell_h);
    }
}

/// The face a grid draws with.
fn grid_glyphs(app: &slint::Weak<AppWindow>) -> Box<dyn GlyphSource> {
    let mut rasterizer = Rasterizer::new(DEFAULT_FAMILIES, 1.0);
    // A fallback font found off the UI thread must repaint an idle window (GPU path).
    let weak = app.clone();
    rasterizer.set_fallback_waker(Arc::new(move || {
        let _ = weak.upgrade_in_event_loop(|app| app.window().request_redraw());
    }));
    Box::new(rasterizer)
}

/// Runs the window until it closes. `start` is main's start time, for the first-frame log.
/// `args.sample` keeps M1's sample grid instead of the tabs; then `instance` is `None`.
pub fn run_window(
    outcome: BackendOutcome,
    start: Instant,
    args: &Args,
    instance: Option<Instance>,
) -> Result<(), slint::PlatformError> {
    // The window is made here, in a small frame, and `run_window_with` (whose debug frame is tens of KB) runs after.
    // In a debug build Slint's generated constructor holds four copies of the window's inner struct (246,512 bytes,
    // measured 2026-11-24) on the stack: two in `InnerAppWindow::new`'s frame and two in `VRc::new`'s, about
    // 986,000 bytes. Windows gives the main thread 1 MiB, so with a big frame under it the debug app overflowed its
    // stack at start (CI, PR #346). Every 1 KB added to the window costs about 4 KB of main stack here.
    let app = AppWindow::new()?;
    run_window_with(app, outcome, start, args, instance)
}

#[inline(never)]
fn run_window_with(
    app: AppWindow,
    outcome: BackendOutcome,
    start: Instant,
    args: &Args,
    instance: Option<Instance>,
) -> Result<(), slint::PlatformError> {
    let sample = args.sample;
    crate::startup_trace::mark(crate::startup_trace::Phase::Component);
    let painter = match outcome.effective {
        RendererChoice::Gpu => GridPainter::Gpu,
        RendererChoice::Software => GridPainter::Cpu,
    };
    let glyphs = grid_glyphs(&app.as_weak());
    let host = Rc::new(RefCell::new(GridHost::new(glyphs, painter)));
    // The caret's tick (rule 1233): armed after every painted frame for the next on or off, stopped when
    // nothing ticks, so a background tab or an unfocused window costs no frames.
    let blink_timer = Rc::new(slint::Timer::default());
    // Why the grid is not on the GPU even though it was asked for, set by the notifier.
    let note: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(outcome.fallback_reason.clone()));
    let effective = outcome.effective;

    let refresh_overlay = {
        let host = host.clone();
        let note = note.clone();
        let weak = app.as_weak();
        move || {
            let Some(app) = weak.upgrade() else { return };
            let host = host.borrow();
            let mut memory =
                process_memory().map_or_else(|| "unavailable".to_string(), |m| m.summary());
            if let Some(b) = crate::memory::breakdown() {
                memory = format!("{memory}\nparts: {}", b.line());
            }
            let text = overlay_text(
                effective,
                note.borrow().as_deref(),
                host.painter(),
                &host.stats.summary(),
                &memory,
            );
            app.set_overlay_text(text.into());
        }
    };

    // The tab in front. Declared here so every rendered frame can place the IME area (Task 24b).
    let front: FrontCell = Rc::new(RefCell::new(None));
    // The second shell's drawer of the tab in front, and the grid that draws it. `front` never is a second shell.
    let drawer_view: Rc<DrawerView> = Rc::default();
    let drawer_paint = {
        let weak = app.as_weak();
        Rc::new(DrawerPaint::new(
            Rc::clone(&drawer_view),
            host.clone(),
            Box::new(move || grid_glyphs(&weak)),
        ))
    };
    // The IME caret hold, and the grid size the last frame had (a resize releases the hold).
    let caret: Rc<RefCell<CaretFollower>> = Rc::new(RefCell::new(CaretFollower::new()));
    let ime_dims: Rc<Cell<(usize, usize)>> = Rc::new(Cell::new((0, 0)));

    // Renders into the window's image now.
    let no_notifier = Rc::new(Cell::new(false));
    let first_software_frame = Rc::new(RefCell::new(Once::default()));
    let render_now = {
        let host = host.clone();
        let weak = app.as_weak();
        let no_notifier = no_notifier.clone();
        let first_software_frame = first_software_frame.clone();
        let front = front.clone();
        let caret = caret.clone();
        let ime_dims = ime_dims.clone();
        let blink_timer = blink_timer.clone();
        let drawer_view = drawer_view.clone();
        let drawer_paint = drawer_paint.clone();
        move || {
            crate::e2e_glue::on_render(crate::e2e_glue::RenderPhase::Before);
            let Some(app) = weak.upgrade() else { return };
            sync_caret_shape(&app, &host);
            #[cfg(windows)]
            crate::uia_glue::keys(&app, &front);
            #[cfg(target_os = "macos")]
            ax_out_of_sight(&app);
            drawer_paint.draw(&app);
            let image = host.borrow_mut().render();
            arm_blink(&host, &blink_timer, &weak);
            if let Some(image) = image {
                FrameTrace::global().time(TracePhase::SetImage, || app.set_grid_image(image));
                note_cell_for_e2e(&host.borrow());
                crate::e2e_glue::on_render(crate::e2e_glue::RenderPhase::After);
                FrameTrace::global().end_frame();
                let ime_here = !drawer_view.keys.get();
                place_ime(&app, &front, &caret, &host.borrow(), &ime_dims, ime_here);
                crate::scrollbar::place(&app, &front);
                // No notifier means no AfterRendering: log the first frame from here.
                if no_notifier.get() && first_software_frame.borrow_mut().fire() {
                    crate::startup_trace::mark(crate::startup_trace::Phase::FirstFrame);
                    log::info!("first frame after {} ms", start.elapsed().as_millis());
                }
            }
        }
    };

    // The controller, once made: the GPU path's frames step the sidebar's slide (audit V3).
    let slide_ctl: Rc<RefCell<Option<std::rc::Weak<RefCell<AppCtl>>>>> = Rc::default();
    // The device panel's ring frames (PR 4b, rule 1311): the controller's `DeviceFrames`, set once it is made.
    let device_frames: DeviceFramesSlot = Rc::default();
    let notifier_result = {
        let host = host.clone();
        let note = note.clone();
        let slide_ctl = slide_ctl.clone();
        let device_frames = device_frames.clone();
        let weak = app.as_weak();
        let front = front.clone();
        let caret = caret.clone();
        let ime_dims = ime_dims.clone();
        let blink_timer = blink_timer.clone();
        let drawer_view = drawer_view.clone();
        let drawer_paint = drawer_paint.clone();
        let mut first_frame = true;
        // The frame trace (FLARE_TRACE_FRAME=1): when the render began and when the last one ended.
        let mut render_began: Option<std::time::Instant> = None;
        let mut last_ended: Option<std::time::Instant> = None;
        // The presented frame's geometry, for a pulse from scaling or a half pixel (rule 1324).
        let mut present_watch = crate::pulse_watch::PresentWatch::default();
        app.window()
            .set_rendering_notifier(move |state, api| match state {
                RenderingState::RenderingSetup => {
                    if let GraphicsAPI::WGPU30 { device, queue, .. } = api {
                        #[cfg(target_os = "macos")]
                        crate::gpu_resize::watch(device);
                        host.borrow_mut().attach_gpu(device, queue);
                        with_device_frames(&device_frames, |f| f.attach_gpu(device, queue));
                        *note.borrow_mut() = None;
                    } else {
                        host.borrow_mut().detach_gpu();
                        with_device_frames(&device_frames, |f| f.detach_gpu());
                        *note.borrow_mut() = Some("Slint renderer has no wgpu device".to_string());
                        log::warn!("renderer: grid on the CPU (Slint renderer has no wgpu device)");
                    }
                    crate::startup_trace::mark(crate::startup_trace::Phase::RenderSetup);
                    if let Some(app) = weak.upgrade() {
                        tell_renderer(
                            effective,
                            note.borrow().as_deref(),
                            app.window().scale_factor(),
                        );
                    }
                }
                RenderingState::BeforeRendering => {
                    #[cfg(windows)]
                    crate::gpu_recovery::before_frame();
                    // The sidebar's slide takes its place here: after the swap chain gave the frame its
                    // buffer (the vsync wait), right before the items are drawn.
                    if let Some(rc) = slide_ctl.borrow().as_ref().and_then(std::rc::Weak::upgrade)
                        && let Ok(mut c) = rc.try_borrow_mut()
                    {
                        c.on_frame();
                    }
                    crate::e2e_glue::on_render(crate::e2e_glue::RenderPhase::Before);
                    let trace = FrameTrace::global();
                    if trace.on() {
                        let now = std::time::Instant::now();
                        render_began = Some(now);
                        if let Some(ended) = last_ended {
                            trace.add(TracePhase::Gap, now.duration_since(ended));
                        }
                    }
                    let Some(app) = weak.upgrade() else { return };
                    // The device panel's newest ring frame, the slot itself as the image (no CPU copy).
                    let now_ms = crate::ui_clock::monotonic_ms_f64() as u64;
                    let device = with_device_frames(&device_frames, |f| {
                        (f.frame_image(now_ms), f.wants_redraw())
                    });
                    if let Some((image, again)) = device {
                        if let Some(image) = image {
                            app.set_panel_device_frame(image);
                        }
                        if again {
                            app.window().request_redraw();
                        }
                    }
                    sync_caret_shape(&app, &host);
                    #[cfg(windows)]
                    crate::uia_glue::keys(&app, &front);
                    #[cfg(target_os = "macos")]
                    ax_out_of_sight(&app);
                    if drawer_paint.draw(&app) {
                        app.window().request_redraw();
                    }
                    if host.borrow().is_dirty() {
                        let image = host.borrow_mut().render();
                        arm_blink(&host, &blink_timer, &weak);
                        if let Some(image) = image {
                            trace.time(TracePhase::SetImage, || app.set_grid_image(image));
                            note_cell_for_e2e(&host.borrow());
                            let ime_here = !drawer_view.keys.get();
                            place_ime(&app, &front, &caret, &host.borrow(), &ime_dims, ime_here);
                            crate::scrollbar::place(&app, &front);
                            app.window().request_redraw();
                        }
                    }
                    let notes =
                        present_watch.observe(present_geom(&app), std::time::Instant::now());
                    crate::pulse_watch::log_present(&notes);
                }
                RenderingState::AfterRendering => {
                    // The slots this frame no longer samples go back once its GPU work is done.
                    with_device_frames(&device_frames, |f| f.after_render());
                    crate::e2e_glue::on_render(crate::e2e_glue::RenderPhase::After);
                    let trace = FrameTrace::global();
                    if trace.on() {
                        let now = std::time::Instant::now();
                        if let Some(began) = render_began.take() {
                            trace.add(TracePhase::Render, now.duration_since(began));
                        }
                        last_ended = Some(now);
                        trace.end_frame();
                    }
                    if first_frame {
                        first_frame = false;
                        crate::startup_trace::mark(crate::startup_trace::Phase::FirstFrame);
                        log::info!("first frame after {} ms", start.elapsed().as_millis());
                    }
                }
                RenderingState::RenderingTeardown => {
                    // The window is getting another device (rule 1824): no picture made on this one may stay in it. Not at
                    // a quit: Slint holds the window then, and a changed property would panic.
                    #[cfg(windows)]
                    if crate::gpu_recovery::fitting()
                        && let Some(app) = weak.upgrade()
                    {
                        app.set_grid_image(slint::Image::default());
                        app.set_drawer_image(slint::Image::default());
                        // Ask the picture itself: a paused, hidden or broken device has no frame path, but its last
                        // texture is still here. A CPU picture stays.
                        if app.get_panel_device_frame().to_wgpu_30_texture().is_some() {
                            app.set_panel_device_frame(slint::Image::default());
                        }
                    }
                    host.borrow_mut().detach_gpu();
                    drawer_paint.detach();
                    with_device_frames(&device_frames, |f| f.detach_gpu());
                }
                _ => {}
            })
    };
    if let Err(e) = notifier_result {
        no_notifier.set(true);
        crate::e2e_glue::series_from_redraws();
        host.borrow_mut().detach_gpu();
        *note.borrow_mut() = Some(format!("no rendering notifier: {e}"));
        log::info!("grid on the CPU: no rendering notifier ({e})");
    }
    #[cfg(windows)]
    if !no_notifier.get() {
        crate::gpu_recovery::follow(app.window(), true);
    }
    #[cfg(target_os = "macos")]
    crate::gpu_resize::follow(app.window());

    // ---- the native chrome (macOS): the traffic lights in the top row, applied BEFORE show() -----
    #[cfg(target_os = "macos")]
    {
        app.set_native_caption(true);
        app.set_caption_gap(flare_win::chrome::CAPTION_GAP);
    }

    // ---- the saved position and size, applied BEFORE show() -----------------------------------
    let profile_window_file = instance.as_ref().map(|i| i.profile.window_file());
    #[cfg(not(target_os = "macos"))]
    let initial = profile_window_file.as_ref().map(|file| {
        let areas = work_areas();
        initial_window(&WindowStateStore::read(file, &areas), &areas)
    });
    // macOS: the saved position is points times the saved window's scale, so the screens are asked
    // for in that same space (regression rule 1011).
    #[cfg(target_os = "macos")]
    let initial = profile_window_file.as_ref().map(|file| {
        let (state, areas) = WindowStateStore::read_at(file, flare_win::monitors::work_areas_at);
        initial_window(&state, &areas)
    });
    // `--start-hidden` (remote sessions PR 5, rule 301): the window is parked like an `--e2e` window, by the same code,
    // and never takes the focus; its first raise (a later normal launch) takes it off the parking spot.
    let parked = parked_start(args.e2e, args.start_hidden);
    let background_parked = Rc::new(Cell::new(args.start_hidden && !args.e2e));
    let home_position = initial.as_ref().and_then(|i| i.pos);
    if let Some(init) = &initial {
        apply_initial(&app, init, parked);
    }

    // ---- the controller -----------------------------------------------------------------------
    let mut ctl: Option<CtlRc> = None;
    // The clipboard the controller uses; the e2e glue writes the in-memory one under `--e2e`.
    let mut backends_clip: Option<Arc<dyn flare_win::clipboard_port::ClipboardPort>> = None;
    let mut session_end = None;
    // The control channel's server (Surfaces stage 2); stopped right after the loop ends.
    let mut ctl_server: Option<crate::ctl_app::CtlServer> = None;
    // The Explorer verb (reconciled on a worker after the restore) and the update engine (started
    // after the window is shown), both made with the controller (M9 Task 32).
    let mut verb_switch: Option<Arc<flare_win::verb_switch::VerbSwitch>> = None;
    let mut update_engine: Option<(
        Arc<flare_update::engine::Engine>,
        Option<flare_update::types::Offer>,
    )> = None;
    let mut stores: Option<Stores> = None;
    // The app icon picker's listener (rule 1230), kept as long as the window.
    let mut _app_icon_sub: Option<flare_settings::kv::Subscription> = None;
    if let (false, Some(inst)) = (sample, instance.as_ref()) {
        let post = make_post();
        let prefs = PrefStore::new(Arc::new(FileBackend::open(
            inst.profile.settings_file(),
            SAVE_DELAY,
        )));
        // The first-run import (Task 44) runs before anything reads a setting: the tabs, the look and
        // the controllers below all read the settings it may have just written.
        let import_seam = e2e::global().env(&["FLARE_E2E", "_IMPORT_APPDATA"].concat());
        let plan = crate::startup::import_plan(
            args,
            import_seam.as_deref(),
            std::env::var("APPDATA").ok().as_deref(),
        );
        if let Some(report) = crate::startup::import_at_start(&prefs, &plan, &std::env::temp_dir())
        {
            log::info!(
                "first-run import: {:?} in {} ms",
                report.status,
                report.elapsed_ms
            );
        }
        let tabs_store = Arc::new(TabsStore::new(inst.profile.tabs_file(), SAVE_DELAY));
        let window_store = Arc::new(WindowStateStore::new(
            inst.profile.window_file(),
            SAVE_DELAY,
        ));
        let waker: Arc<dyn Fn() + Send + Sync> = {
            let post = Arc::clone(&post);
            Arc::new(move || post(UiMsg::HostWake))
        };
        let e2e_on = args.e2e;
        // The control channel's name is per user and per profile; every shell is told it, with its own
        // secret (Surfaces stage 2). A run that cannot name it (no SID) has no channel.
        let ctl_pipe = crate::ctl_app::pipe_for(args.user_data_dir.as_deref(), &inst.profile.dir);
        let ctl_instance = ctl_pipe
            .clone()
            .map(|pipe| flare_term::session::CtlInstance {
                pipe,
                pid: std::process::id(),
                mcp_exe: std::env::current_exe() // sync-ok: startup, before the window shows
                    .ok()
                    .and_then(|exe| crate::ctl_app::mcp_exe_beside(&exe)),
            });
        // Shells are told about the channel only once its server is really serving (set below): a server
        // that failed to start leaves no tab with a secret and a pipe name someone else might own.
        let ctl_up = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // A remote tab's pty goes to the link (remote sessions PR 3); every other spec starts a local shell. Under
        // --e2e a scenario may join the link to a loopback `flare --serve-remote` of another profile instead of ssh.
        // The same links list a machine's folders and sessions for the folder window (rule 1282).
        let connector: Arc<dyn crate::remote_link::Connector> =
            Arc::new(crate::remote_link::SshConnector::new(
                &inst.profile.dir,
                crate::remote_link::e2e_loopback(
                    e2e::global()
                        .env(&["FLARE_E2E", "_REMOTE_COMMAND"].concat())
                        .as_deref(),
                ),
            ));
        let far_links = Arc::clone(&connector);
        let remote_closes = crate::remote_closes::Closes::new(
            &inst.profile.dir,
            Arc::clone(&connector),
            crate::remote_closes::Times::default(),
        );
        let remote_spawner = crate::remote_link::RemoteSpawner::new(
            connector,
            crate::remote_link::Timing::default(),
        )
        // A remote tab's status from its host wakes the window (remote sessions PR 4).
        .with_wake(Arc::clone(&waker))
        .with_closes(Arc::clone(&remote_closes));
        // The environment as the person started Flare with: a mini-app's browser takes some WEBVIEW2_* variables out of
        // this process for good (its walls), and a shell must still get them.
        let base_env = flare_term::session::process_env();
        let tab_host = TabHost::with_options(
            Arc::new(flare_term::pty::RoutingSpawner {
                local: Arc::new(PortableSpawner),
                remote: Arc::new(remote_spawner),
            }),
            Arc::new(RealShells),
            prefs.clone(),
            Arc::clone(&waker),
            crate::startup::production_plugin_dir(e2e_on),
            flare_term::session::SessionOptions {
                ctl: ctl_instance.clone(),
                ctl_up: Some(Arc::clone(&ctl_up)),
                base_env: Some(base_env.clone()),
                ..flare_term::session::SessionOptions::default()
            },
        );
        let ctl_mgr = tab_host.manager();
        // The second shells' own session manager, made when the first one opens.
        let drawer_mgr: Arc<OnceLock<Arc<SessionManager>>> = Arc::default();
        // The memory watch sums the shells' memory through the live pids of the tabs and of the second shells.
        {
            let mgr = tab_host.manager();
            let second = Arc::clone(&drawer_mgr);
            crate::diag_ctl::set_shell_pids(Arc::new(move || {
                let mut pids = mgr.live_pids();
                if let Some(m) = second.get() {
                    pids.extend(m.live_pids());
                }
                pids.into_iter().map(|(_, pid)| pid).collect()
            }));
        }
        let drawer_parts = DrawerParts {
            // A plain local spawner: a second shell is never a remote one.
            make_mgr: Box::new(move || {
                Arc::clone(drawer_mgr.get_or_init(|| {
                    SessionManager::new(
                        Arc::new(PortableSpawner),
                        Arc::new(RealShells),
                        drawer_options(base_env.clone()),
                    )
                }))
            }),
            view: Rc::clone(&drawer_view),
            waker,
        };
        let argv: Vec<String> = crate::startup::args();
        let cwd = std::env::current_dir().unwrap_or_default(); // sync-ok: startup, before any window
        let launch_folders = folders_from_argv(&argv, &own_files(), &cwd); // sync-ok: startup, before any window
        // The clipboard and the openers are the real ones; under --e2e in-memory stand-ins that never
        // touch the desktop, and a url click is only recorded.
        let backends = Backends::new(e2e_on);
        backends_clip = Some(Arc::clone(&backends.clip_port));
        // Filled right after the controller exists: the grid source paints the controller's decoration.
        let inputs_cell: Rc<RefCell<Option<Rc<RefCell<crate::term_ui::DecorInputs>>>>> =
            Rc::default();
        let deps = Deps {
            prefs: prefs.clone(),
            tabs_store: Arc::clone(&tabs_store),
            window_store: Arc::clone(&window_store),
            host: tab_host,
            // Under --e2e nothing resumes the owner's real conversations, unless a scenario hands
            // over a sandboxed HOME with FLARE_E2E_SESSIONS=1.
            lookup: crate::startup::session_lookup_in(
                e2e_on,
                e2e::global()
                    .env(&["FLARE_E2E", "_SESSIONS"].concat())
                    .as_deref(),
                Some(inst.profile.dir.clone()),
            ),
            // sync-ok: runs on the stat workers, never on the UI thread
            is_dir: Arc::new(|p: &str| Path::new(p).is_dir()),
            home: crate::app_facts::home().to_string(),
            clock: Rc::new(crate::ui_clock::monotonic_ms),
            post: Arc::clone(&post),
            clipboard: {
                let port = Arc::clone(&backends.clip_port);
                Rc::new(move |text: &str| {
                    // The clipboard can be busy for a moment: a worker does the retries.
                    let text = text.to_string();
                    let port = Arc::clone(&port);
                    let r = std::thread::Builder::new()
                        .name("flare-clipboard".into())
                        .spawn(move || {
                            if let Err(e) = port.write_text(&text, CLIPBOARD_WRITE_MAX) {
                                log::warn!("copy failed: {e}");
                            }
                        });
                    if let Err(e) = r {
                        log::warn!("could not start the clipboard worker: {e}");
                    }
                })
            },
            open_url: backends.open_url(),
            set_grid_source: {
                let host = host.clone();
                let front = front.clone();
                let weak = app.as_weak();
                let inputs_cell = inputs_cell.clone();
                Rc::new(move |handle: Option<Arc<TermHandle>>| {
                    *front.borrow_mut() = handle.clone();
                    match handle {
                        Some(h) => {
                            let source = match inputs_cell.borrow().clone() {
                                Some(inputs) => LiveSource::with_inputs(h, inputs),
                                None => LiveSource::new(h),
                            };
                            host.borrow_mut().set_source(Box::new(source));
                        }
                        None => host
                            .borrow_mut()
                            .set_source(Box::new(crate::host::SampleSource::new())),
                    }
                    if let Some(app) = weak.upgrade() {
                        app.window().request_redraw();
                    }
                })
            },
            raise: {
                let weak = app.as_weak();
                let background_parked = background_parked.clone();
                let raise: Rc<dyn Fn()> = Rc::new(move || {
                    if let Some(app) = weak.upgrade() {
                        // A `--start-hidden` window comes off its parking spot at its first raise (rule 301).
                        if background_parked.replace(false) {
                            unpark_background(&app, home_position);
                        }
                        raise_window(&app, e2e_on);
                    }
                });
                // It still waits for its GPU device and has no picture: the raise comes after its first show (rule 1824).
                #[cfg(windows)]
                let raise: Rc<dyn Fn()> = Rc::new(move || {
                    if crate::gpu_recovery::main_is_unshown() {
                        crate::gpu_recovery::raise_when_shown(raise.clone());
                    } else {
                        raise();
                    }
                });
                raise
            },
            quit: Rc::new(|| {
                if let Err(e) = slint::quit_event_loop() {
                    log::debug!("quit: {e}");
                }
            }),
            hide: {
                let weak = app.as_weak();
                Rc::new(move || {
                    if let Some(app) = weak.upgrade() {
                        let _ = app.hide();
                    }
                })
            },
            // The folder menu's starters are the owner's real folders: under --e2e there are none, so a scenario
            // sees only what it set up.
            starter_folders: Rc::new(move |answer| {
                if e2e_on {
                    return;
                }
                let r = std::thread::Builder::new()
                    .name("flare-starters".into())
                    .spawn(move || {
                        let found = flare_win::paths::starter_folders();
                        answer(
                            found
                                .into_iter()
                                .map(|p| p.to_string_lossy().into_owned())
                                .collect(),
                        );
                    });
                if let Err(e) = r {
                    log::warn!("could not start the starter folders worker: {e}");
                }
            }),
            launch_folders,
            e2e: e2e_on,
            term: TermPorts {
                clip_port: Arc::clone(&backends.clip_port),
                openers: Arc::clone(&backends.openers),
                agent: None,
                dbl: system_double_click(),
                metrics: {
                    let host = host.clone();
                    Rc::new(move || host.borrow().metrics())
                },
                mark_grid_dirty: {
                    let host = host.clone();
                    Rc::new(move || {
                        if let Ok(mut h) = host.try_borrow_mut() {
                            h.mark_dirty();
                        }
                    })
                },
            },
        };
        let rc = AppCtl::new(&app, deps);
        rc.borrow_mut().set_drawer(drawer_parts);
        // Rule 296: the system stays awake while a remote session works, or any agent here with the switch on (so a run
        // without the control channel has it too). Under --e2e a counter stands in, so no test run holds this machine's
        // sleep.
        rc.borrow_mut().set_keep_awake(if args.e2e {
            Arc::new(flare_win::keep_awake::FakeAwake::new())
        } else {
            Arc::new(flare_win::keep_awake::SystemAwake::new())
        });
        // The server answers on its own threads and reaches the window through `post`. A failure
        // (the name is taken, no SID) is logged and the run goes on without the channel.
        // Mini-apps (stage 5) live in `<profile>\apps`. The folders of an earlier run have no panel: the
        // folder is renamed aside (one cheap call, so the channel can write a fresh root at once) and
        // the renamed ones are deleted on a worker.
        let apps_root = flare_surfaces::app::apps_root(&inst.profile.dir);
        flare_surfaces::app::retire_root(&apps_root); // sync-ok: startup, before the window shows
        rc.borrow_mut().set_apps_root(apps_root.clone());
        // Mods (stage 8) and plugins (plugins phase 2): all in `<profile>\plugins` (phase 2c), found on a worker at
        // start and when Settings > Plugins opens; the first scan moves the old `<profile>\mods` in. Off until the
        // person turns one on.
        let mods_hub = Arc::new(flare_mods::Hub::new(flare_mods::hub::Config {
            dir: inst.profile.plugins_dir(),
            old_mods_dir: Some(inst.profile.old_mods_dir()),
            state_file: inst.profile.mods_file(),
        }));
        // Safe mode (design 13): `--no-plugins`, Shift held at launch, or two unclean ends in a row with plugins on
        // keep every plugin off this start. The e2e runs are killed at will, so only the flag counts there.
        let asked = args.no_plugins || (!args.e2e && crate::plugin_safe::shift_held());
        let safe = if args.e2e {
            asked.then_some(crate::plugin_safe::WHY_ASKED)
        } else {
            crate::plugin_safe::start(&inst.profile.dir, asked)
        };
        if let Some(why) = safe {
            log::warn!("plugins are off for this start (safe mode)");
            mods_hub.set_safe_mode(why);
        }
        let run_record = (!args.e2e).then(|| crate::plugin_safe::path_in(&inst.profile.dir));
        // None on macOS: its panel's folder was always under the profile (rule 1125).
        let old_web_dir = flare_surfaces::web::old_webview_folder_here(
            args.user_data_dir.as_deref(),
            flare_win::paths::local_app_data()
                .map(|p| p.to_string_lossy().into_owned())
                .as_deref(),
        );
        // A removal (or a change of maker) deletes the plugin's browser profile in both of the plugins' browsers.
        {
            let new_dir = flare_surfaces::web::webview_folder(&inst.profile.dir);
            // The default run kept its browsers in the install folder until 2026-11-10, where a reinstall deleted
            // every login (rule 261): they move under the profile, all or none, before any browser starts. A set the
            // run before still holds stays in use where it is and is tried again when the first browser is made
            // (rule 262).
            if let Some(old) = &old_web_dir {
                crate::web_ctl::log_web_move(flare_surfaces::web::move_old_webview_folders(
                    old, &new_dir,
                ));
            }
            let old_dir = old_web_dir.clone();
            mods_hub.set_profile_dirs(Arc::new(move |id: &str| {
                let name = flare_surfaces::modview::profile_name(id);
                let web_dir = flare_surfaces::web::webview_place(old_dir.as_deref(), &new_dir);
                [
                    flare_surfaces::modview::env_folder(&web_dir),
                    flare_surfaces::modview::net_env_folder(&web_dir),
                ]
                .into_iter()
                .map(|env| env.join("EBWebView").join(&name))
                .collect()
            }));
        }
        let mut mods_dispatcher = None;
        let mut owner_events = None;
        if let Some(instance) = &ctl_instance {
            let tabs = Arc::clone(&ctl_mgr);
            // Remote sessions (PR 2): a fresh bridge key in the profile, for `flare --serve-remote` (rule 284). Without it
            // written, this run serves no remote sessions.
            let remote = crate::remote_host::RemoteHost::new();
            let remote = match crate::remote_host::write_bridge_key(&inst.profile.dir, remote.key())
            {
                Ok(()) => Some(remote),
                Err(e) => {
                    log::warn!(
                        "the remote bridge key could not be written; no remote sessions this run: {e}"
                    );
                    None
                }
            };
            // The session list's key (issue #61), for `flare sessions`. Without it written, this run lists nothing.
            let list_key = flare_term::session::new_ctl_token();
            let list_key = match crate::session_list::write_key(&inst.profile.dir, &list_key) {
                Ok(()) => Some(list_key),
                Err(e) => {
                    log::warn!(
                        "the session list key could not be written; no flare sessions this run: {e}"
                    );
                    None
                }
            };
            match crate::ctl_app::CtlServer::start(
                &instance.pipe,
                Arc::clone(&post),
                Arc::new(move |token: &str| tabs.tab_for_ctl_token(token)),
                crate::app_facts::home().to_string(),
                {
                    let prefs = prefs.clone();
                    Arc::new(move || flare_settings::term_prefs::agent_eval(&prefs))
                },
                {
                    let cfg = crate::ctl_app::AppsCfg::new(
                        apps_root,
                        Arc::new(flare_term::path_open::resolve_html_file),
                        crate::ctl_app::real_resolve_model(),
                        {
                            let prefs = prefs.clone();
                            Arc::new(move || flare_settings::term_prefs::app_network(&prefs))
                        },
                        crate::ctl_app::MERMAID,
                    );
                    // The e2e's seam (read only under --e2e): pages without their policy.
                    if crate::ship_ctl::e2e_var("APP_NO_POLICY").is_some() {
                        cfg.without_policy()
                    } else {
                        cfg
                    }
                },
                Some(Arc::clone(&mods_hub)),
                remote.clone(),
                // `open.remote` (remote sessions PR 5) names a machine of the profile's `machines.json`.
                Arc::new(crate::machines::FileMachines::new(&inst.profile.dir)),
                // `open.claude` (rule 1827): the person's own shell where Claude can be started in it.
                {
                    let (prefs, mgr) = (prefs.clone(), Arc::clone(&ctl_mgr));
                    Arc::new(move || {
                        let saved = crate::tab_host::shell_id_of(&prefs);
                        flare_shells::first::pick_shell(saved.as_deref(), &mgr.shells())
                    })
                },
                list_key,
            ) {
                Ok(server) => {
                    if let Some(r) = remote {
                        let mut c = rc.borrow_mut();
                        c.set_remote_host(r);
                        // Rule 1392: no App Nap while a remote viewer follows a tab here. An e2e run holds it off
                        // for its whole life already (`hold_off_app_nap`), so a counter stands in.
                        c.set_no_nap(if args.e2e {
                            Arc::new(flare_win::app_nap::FakeNoNap::new())
                        } else {
                            Arc::new(flare_win::app_nap::SystemNoNap)
                        });
                    }
                    mods_dispatcher = Some(server.dispatcher());
                    owner_events = Some(server.owner_events());
                    // Device panel PR 5: `hello` lists the agent's device tools while they work here (a window
                    // that shows, never a `--start-hidden` run that was not raised).
                    rc.borrow_mut()
                        .set_device_gate(server.device_gate(), background_parked.clone());
                    rc.borrow_mut().set_ctl(
                        server.events(),
                        crate::appctl::CtlInfo {
                            pipe: instance.pipe.clone(),
                            mcp_exe: instance.mcp_exe.clone(),
                        },
                    );
                    ctl_server = Some(server);
                    ctl_up.store(true, std::sync::atomic::Ordering::Release);
                }
                Err(e) => log::warn!("the control channel did not start: {e}"),
            }
        }
        let plugin_limits = mods_hub.limits();
        let plugin_logs = mods_hub.logs_dir();
        let plugins_hub = Arc::clone(&mods_hub);
        rc.borrow_mut().set_mods(mods_hub, mods_dispatcher);
        rc.borrow_mut().set_plugin_run_record(run_record);
        // Plugins phase 7: helpers need the channel (their pipe), and Install from file its picker.
        if let (Some(events), Some(instance)) = (owner_events, &ctl_instance) {
            rc.borrow_mut().set_plugin_owner_events(events);
            rc.borrow_mut()
                .set_plugin_helpers(plugin_logs, instance.pipe.clone());
        }
        {
            let weak = app.as_weak();
            rc.borrow_mut().set_pick_zip(Rc::new(move |folder, answer| {
                let parent = weak
                    .upgrade()
                    .and_then(|a| hwnd_of(&a))
                    .map(|hwnd| ParentWindow { hwnd });
                // Under --e2e an unset seam is a cancel: no real dialog shows.
                let seam =
                    e2e::global().dialog_seam(&["FLARE_E2E", "_PICK_ZIP"].concat(), "", |_| true);
                // Where the zip was last installed from while it is there, else Downloads, never the folder
                // Windows used last (rule 1271).
                flare_win::pick::pick_file(
                    PickOptions {
                        parent,
                        default_dir: folder,
                        fallback_dir: flare_win::paths::downloads_folder(),
                        seam,
                    },
                    ("Plugin (.zip)", &["zip"]),
                    move |p| answer(p),
                );
            }));
        }
        {
            // The panel launcher's "Open a file..." (rule 1386): the system's Open dialog, parented to the window,
            // starting in the tab's folder. Under --e2e an unset seam is a cancel: no real dialog shows.
            let weak = app.as_weak();
            rc.borrow_mut()
                .set_pick_file(Rc::new(move |folder, answer| {
                    let parent = weak
                        .upgrade()
                        .and_then(|a| hwnd_of(&a))
                        .map(|hwnd| ParentWindow { hwnd });
                    let seam = e2e::global().dialog_seam(
                        &["FLARE_E2E", "_PICK_FILE"].concat(),
                        "",
                        |_| true,
                    );
                    flare_win::pick::pick_any_file(
                        PickOptions {
                            parent,
                            default_dir: folder,
                            fallback_dir: None,
                            seam,
                        },
                        move |p| answer(p),
                    );
                }));
        }
        {
            // The terminal menu's Attach rows (issue #66): the system's picker on this window (`native_view_of`: a
            // sheet needs the view on a Mac, where `hwnd_of` is None), starting in the tab's folder, else in the
            // user's home. Under --e2e an unset seam is a cancel: no real dialog shows.
            let weak = app.as_weak();
            rc.borrow_mut()
                .set_pick_attach(Rc::new(move |what, folder, answer| {
                    let parent = weak
                        .upgrade()
                        .and_then(|a| native_view_of(&a))
                        .map(|hwnd| ParentWindow { hwnd });
                    let seam = e2e::global().dialog_seam(
                        &["FLARE_E2E", "_PICK_ATTACH"].concat(),
                        "",
                        |_| true,
                    );
                    flare_win::pick::pick_attach(
                        PickOptions {
                            parent,
                            default_dir: folder,
                            fallback_dir: Some(PathBuf::from(crate::app_facts::home())),
                            seam,
                        },
                        what,
                        move |paths| answer(paths),
                    );
                }));
        }
        // The panels' file is read here, at start, before the restore gives the tabs their panels.
        let panels_store = Arc::new(flare_surfaces::store::PanelStore::new(
            inst.profile.panels_file(),
            SAVE_DELAY,
        ));
        rc.borrow_mut().set_panel_store(Arc::clone(&panels_store));
        // The web panel's browser is made by the first web panel, never before.
        rc.borrow_mut()
            .set_web_factory(crate::web_ctl::production_factory(
                app.as_weak(),
                inst.profile.dir.clone(),
                old_web_dir.clone(),
                Some(plugin_limits),
            ));
        // A linked computer's browsers, while remote tabs use them (`remote_browser::on`). Never a real ssh under --e2e.
        if !args.e2e {
            let web = flare_surfaces::web::webview_folder(&inst.profile.dir);
            rc.borrow_mut().set_remote_browsers(
                Arc::new(|m| crate::remote_tunnel::open_door(m, crate::remote_tunnel::TUNNEL_WAIT)),
                crate::remote_browser::Folders {
                    web: std::iter::once(web).chain(old_web_dir.clone()).collect(),
                    machines: crate::machines::machines_file(&inst.profile.dir),
                },
            );
        }
        // The device panel's real sources: the simulator (PR 4b, macOS on Apple silicon) and the Android emulator
        // (Android plan PR A4), found on a worker.
        #[cfg(any(target_os = "macos", windows))]
        rc.borrow_mut().install_device(&inst.profile.dir);
        // An app link the person allowed opens through the Windows shell; under --e2e the recorder stays and nothing
        // opens outside the app (rule 252).
        if !args.e2e {
            rc.borrow_mut()
                .set_app_launcher(Rc::new(crate::app_ask::ShellLauncher));
        }
        // Windows' notifications and the system's listening table (stage 7); under --e2e a recorder.
        crate::appctl::install_surfaces7(&rc, Arc::clone(&post), args.e2e);
        #[cfg(feature = "chat")]
        rc.borrow_mut().set_chats(crate::chat_ctl::Outside::real());
        rc.borrow_mut()
            .set_here_ports(crate::folder_here::HerePorts::real());
        rc.borrow_mut().set_far_links(far_links);
        rc.borrow_mut().set_remote_closes(remote_closes);
        // The sidebar's slide reads the curve at each frame's own moment, to the fraction of a ms.
        rc.borrow_mut()
            .set_frame_clock(Rc::new(crate::ui_clock::monotonic_ms_f64));
        *slide_ctl.borrow_mut() = Some(Rc::downgrade(&rc));
        *device_frames.borrow_mut() = Some(Rc::downgrade(&rc.borrow().device_frames()));
        crate::dictation_ctl::install(&app, &rc, args);
        // What this run is: installed or not, e2e or not (M9 Task 32). The verb and the update
        // engine follow from it.
        let ship = crate::ship_ctl::Ship::detect(
            std::env::current_exe().unwrap_or_default(), // sync-ok: startup, before the window shows
            args.e2e,
            args.preview_update,
        );
        let switch = ship.real_verb_switch(&inst.profile.dir);
        verb_switch = Some(Arc::clone(&switch));
        if args.e2e {
            crate::e2e_probes::chrome::note_verb_switch(Arc::clone(&switch), ship.root.clone());
        }
        {
            let choice =
                crate::ship_ctl::choose_feed(&ship, &|suffix| crate::ship_ctl::e2e_var(suffix));
            // The installed version when Velopack knows it, so the offer is measured as Velopack
            // measures it (rule 1144).
            let current = choice.current_version(crate::app_facts::version());
            let engine = crate::ship_ctl::build_engine(
                &choice,
                &current,
                args.user_data_dir.clone(),
                Arc::new(crate::update_ctl::PostEvents {
                    post: Arc::clone(&post),
                }),
            );
            AppCtl::attach_update(
                &app,
                &rc,
                crate::appctl::UpdateParts {
                    engine: Arc::clone(&engine),
                    current_version: current,
                    e2e_dir: args.e2e.then(|| inst.profile.dir.clone()),
                    profile: Some(inst.profile.dir.clone()),
                    spawn: crate::update_ctl::std_spawn(),
                },
            );
            update_engine = Some((engine, choice.preset_offer));
        }
        // Install when idle (2026-10-29): an installed copy watches for a build the agent staged.
        if let Some((layout, start)) = crate::appctl::staged_glue::started() {
            AppCtl::attach_staged(
                &rc,
                crate::appctl::staged_glue::StagedParts {
                    layout,
                    start,
                    times: crate::appctl::staged_glue::times(),
                    spawn: crate::update_ctl::std_spawn(),
                    restart: crate::appctl::staged_glue::spawn_exe(),
                    watch: true,
                    user_data_dir: args.user_data_dir.clone(),
                    argv: crate::startup::args_after_exe(),
                    e2e_dir: args.e2e.then(|| inst.profile.dir.clone()),
                },
            );
        }
        // The Settings controller (Task 41). Task 44 swaps the stand-ins (the diagnostics control,
        // the shell list) for the real ones.
        {
            let sdeps = settings_deps(
                &app,
                &prefs,
                Arc::clone(&post),
                inst.profile.dir.clone(),
                backends.open_url(),
                e2e_on,
                Arc::new(flare_win::verb_switch::RegistryVerb::new(switch)),
            );
            let settings = crate::settings_ctl::SettingsCtl::new(&app, sdeps);
            if let Some(port) = rc.borrow().mods_port() {
                settings.borrow_mut().set_mods(port);
            }
            // Settings > Machines (remote sessions PR 7): the profile's machines, the ssh config's hosts, and link checks
            // over ssh (under --e2e over the scenario's loopback, never a real ssh).
            let machines_io: Arc<dyn crate::machines_page::MachinesIo> = Arc::new(
                crate::machines_page::RealMachinesIo::new(
                    &inst.profile.dir,
                    PathBuf::from(crate::app_facts::home()),
                    crate::remote_link::e2e_loopback(
                        e2e::global()
                            .env(&["FLARE_E2E", "_REMOTE_COMMAND"].concat())
                            .as_deref(),
                    ),
                )
                // The SSH hosts' systems are looked up (rule 1278), never under --e2e.
                .with_os_lookup(!e2e::global().on()),
            );
            // The Computer sharing switch's OS calls (machine pairing PR 2): the real setup, except under --e2e, where
            // the switch sets nothing up.
            let sharing_os: Arc<dyn crate::sharing::SharingOs> = if e2e::global().on() {
                Arc::new(crate::sharing::NoSharingOs)
            } else {
                Arc::new(crate::sharing::RealSharingOs::new(PathBuf::from(
                    crate::app_facts::home(),
                )))
            };
            // Pairing (machine pairing PR 3): mDNS and the pairing port on the real network, nothing under --e2e (no
            // announcement, no listener, no nearby computer). Flare's key and known hosts live in the profile.
            let pair_net: Arc<dyn crate::pairing::PairNet> = if e2e::global().on() {
                Arc::new(crate::pairing::NoPairNet)
            } else {
                Arc::new(crate::pairing::RealPairNet::default())
            };
            settings.borrow_mut().set_machines(
                crate::machines_page::MachinesPage::new(
                    Arc::clone(&machines_io),
                    Arc::clone(&post),
                )
                .with_sharing_os(sharing_os)
                .with_pairing(
                    pair_net,
                    crate::pair_keys::PairFiles::new(&inst.profile.dir),
                    crate::pairing::Me::this_computer(),
                ),
            );
            // The + menu and the remote tabs' logos need the machines from the start: read once on a worker.
            let p = Arc::clone(&post);
            let list = crate::machines::machines_file(&inst.profile.dir);
            let started = std::thread::Builder::new()
                .name("flare-machines-start".into())
                .spawn(move || p(crate::appctl::machines_at_start(&list)));
            if let Err(e) = started {
                log::warn!("could not read the machines: {e}");
            }
            // Console hosts a Flare that died left behind (#396, rule 1821): once, a while after the start, on a worker.
            // Never under --e2e: the test build's console file is not only this run's.
            #[cfg(windows)]
            if !e2e::global().on() {
                crate::timer_registry::set("console.sweep", CONSOLE_SWEEP_MS, false, || {
                    let started = std::thread::Builder::new()
                        .name("flare-console-sweep".into())
                        .spawn(|| {
                            if let Ok(b) = flare_term::conpty::load_bundled() {
                                flare_term::orphan_hosts::sweep(&b.open_console);
                            }
                        });
                    if let Err(e) = started {
                        log::warn!("could not look for orphaned console hosts: {e}");
                    }
                });
            }
            // The CPU temperature helper (rule 1485): the real OS calls, none under --e2e (no pipe read, no UAC
            // prompt). Settings' row reads the window's state.
            rc.borrow_mut()
                .set_temp_os(crate::temp_helper::os_for(e2e::global().on()));
            settings
                .borrow_mut()
                .set_temp_helper(rc.borrow().temp_helper());
            // Settings > Accounts and the quick view's account row (rules 1533 to 1541): the real door, except under
            // --e2e, where a fake with placeholder addresses reads nothing and runs nothing.
            let accounts_io: crate::accounts::Io = if e2e::global().on() {
                Arc::new(crate::accounts::FakeIo::sample(inst.profile.dir.clone()))
            } else {
                Arc::new(crate::accounts::RealIo {
                    profile: inst.profile.dir.clone(),
                    home: Some(PathBuf::from(crate::app_facts::home())),
                })
            };
            let accounts = Rc::new(RefCell::new(crate::accounts_page::AccountsHub::new(
                accounts_io,
                Arc::clone(&post),
            )));
            // The live account switch (rules 1660 to 1666 and 1730): Claude tabs read the one live login and follow a
            // switch on their next call. Windows (a file) and macOS (a keychain item, rule 1934), never under --e2e,
            // never over the person's own ANTHROPIC_BASE_URL or CLAUDE_CONFIG_DIR. The relay is only the hidden fallback
            // (rule 1731, read once at start): its ANTHROPIC_BASE_URL turns Remote Control off in every tab.
            if !e2e::global().on() {
                match crate::claude_relay::launch_allowed(crate::live_switch::supported(), &|k| {
                    std::env::var_os(k)
                }) {
                    Ok(()) => {
                        accounts.borrow_mut().set_live(true);
                        if flare_settings::agent_prefs::live_relay_on(&prefs)
                            && let Some(relay) = crate::claude_relay::launch()
                        {
                            accounts.borrow_mut().set_relay(Some(relay.env()));
                        }
                    }
                    Err(why) => log::info!("live account switch: {why}"),
                }
            }
            {
                // "Change avatar…" (rule 1541): the system's Open dialog for a PNG or JPG, parented to the window.
                // Under --e2e an unset seam is a cancel: no real dialog shows.
                let weak = app.as_weak();
                accounts.borrow_mut().set_pick(Rc::new(move |answer| {
                    let parent = weak
                        .upgrade()
                        .and_then(|a| hwnd_of(&a))
                        .map(|hwnd| ParentWindow { hwnd });
                    let seam = e2e::global().dialog_seam(
                        &["FLARE_E2E", "_PICK_AVATAR"].concat(),
                        "",
                        |_| true,
                    );
                    flare_win::pick::pick_file(
                        PickOptions {
                            parent,
                            default_dir: None,
                            fallback_dir: None,
                            seam,
                        },
                        ("Picture (PNG or JPG)", &["png", "jpg", "jpeg"]),
                        answer,
                    );
                }));
            }
            accounts.borrow().start();
            settings.borrow_mut().set_accounts(Rc::clone(&accounts));
            rc.borrow_mut().set_accounts(accounts);
            rc.borrow_mut().set_settings(settings);
        }
        *inputs_cell.borrow_mut() = Some(rc.borrow().decor_inputs());
        APP_CTL.with(|cell| *cell.borrow_mut() = Some((rc.clone(), app.as_weak())));
        // The second launch's folders arrive on the pipe thread (running since main took the
        // lock) and hop onto the event loop; any that came while the window was being made go now.
        inst.sink.attach(Arc::clone(&post));
        // macOS: Finder's "Open in Flare" service and `open -a Flare <folder>` make the request a second launch
        // makes, into the same sink (port phase 6, rule 1061). Before the loop runs: the first launch's
        // open-documents event comes while AppKit finishes launching.
        #[cfg(target_os = "macos")]
        {
            let sink = inst.sink.clone();
            if !flare_win::open_in::install(Rc::new(move |h| sink.deliver(h))) {
                log::warn!("Open in Flare is not installed (not on the main thread)");
            }
        }
        // A logoff or shutdown flushes both stores synchronously (the OS ends us right after).
        session_end = match SessionEndWatch::start_with_power(
            {
                let tabs = Arc::clone(&tabs_store);
                let window = Arc::clone(&window_store);
                let prefs = prefs.clone();
                let panels = Arc::clone(&panels_store);
                let plugins = Arc::clone(&plugins_hub);
                move || {
                    flush_stores(&tabs, &window, &prefs, &panels, plugins.storage());
                    // The log says so last, and is on the disk before the OS ends us.
                    crate::diag_ctl::session_end();
                }
            },
            // A sleep is not a stall: the watchdog drops the gap across it.
            crate::diag_ctl::power_events(),
        ) {
            Ok(w) => Some(w),
            Err(e) => {
                log::warn!("no session-end watcher: {e}");
                None
            }
        };
        // The grid's face and size (Task 27): the settings, or this run's --font and --font-pct.
        rc.borrow_mut().set_font_ctl(
            FontCtl::new(LookStore::new(prefs.clone()), host.clone())
                .with_overrides(args.look.font.clone(), args.look.font_pct),
        );
        // A font setting changed: the controller's own look listener (`LookChanged`) has the grid
        // wear the new face and size, Settings open or not.
        // The app icon picker's choice (rule 1230): the Dock or the window wears it now and after every pick.
        // An installed Windows run also puts it on this profile's Start menu shortcut, on a worker (rule 1272); a Mac
        // app bundle shares its picture for the Dock tile plugin and Huddle (rule 1276).
        _app_icon_sub = Some(crate::app_icon::start(
            &prefs,
            crate::start_menu_icon::for_run(&ship, &inst.profile.dir),
            crate::app_icon::sharer_for_run(&ship),
        ));
        stores = Some((tabs_store, window_store, prefs, panels_store, plugins_hub));
        crate::startup_trace::mark(crate::startup_trace::Phase::Profile);
        // The memory breakdown (F12 overlay, probe `memory.breakdown`) reads the grid host and each
        // tab's scrollback.
        {
            let host = host.clone();
            let drawer_paint = drawer_paint.clone();
            let weak = Rc::downgrade(&rc);
            crate::memory::set_breakdown_source(Rc::new(move || {
                let mut b = crate::memory::Breakdown::default();
                if let Ok(h) = host.try_borrow() {
                    h.fill_breakdown(&mut b);
                }
                drawer_paint.fill_breakdown(&mut b);
                if let Some(c) = weak.upgrade()
                    && let Ok(c) = c.try_borrow()
                {
                    b.scrollback = c.scrollbacks();
                }
                b.help_index = flare_help::search::index_bytes();
                b.settings_catalogue = flare_settings::rows::all_rows().count()
                    * size_of::<flare_settings::rows::RowDef>();
                b
            }));
        }
        {
            // The end of life stops listening first, so a late launch finds no pipe, waits for
            // the lock and becomes the first instance (rule 32: every argv path is taken).
            let slot = inst.server.clone();
            rc.borrow_mut().set_handoff_stop(Rc::new(move || {
                let s = slot.borrow_mut().take();
                if let Some(s) = s {
                    s.stop();
                }
            }));
        }
        ctl = Some(rc);
    }

    // ---- the callbacks the controller leaves to the window -----------------------------------
    app.on_grid_resized({
        let host = host.clone();
        let render_now = render_now.clone();
        let ctl = ctl.as_ref().map(Rc::downgrade);
        move |w, h, scale| {
            crate::diag_ctl::timed("on_grid_resized", || {
                host.borrow_mut()
                    .resize(w.max(0) as u32, h.max(0) as u32, scale);
                render_now();
                let (cols, rows) = host.borrow().dims();
                if cols == 0 || rows == 0 {
                    return;
                }
                if let Some(rc) = ctl.as_ref().and_then(std::rc::Weak::upgrade)
                    && let Ok(mut c) = rc.try_borrow_mut()
                {
                    c.on_grid_dims(cols, rows);
                }
            });
        }
    });
    app.on_minimize_clicked({
        let weak = app.as_weak();
        move || {
            if let Some(app) = weak.upgrade() {
                app.window().set_minimized(true);
            }
        }
    });
    app.on_maximize_clicked({
        let weak = app.as_weak();
        move || {
            if let Some(app) = weak.upgrade() {
                let window = app.window();
                window.set_maximized(!window.is_maximized());
            }
        }
    });
    // Every route out of the window ends at the controller's close handler (rule 27).
    let close_decision = {
        let ctl = ctl.as_ref().map(Rc::downgrade);
        move || -> CloseDecision {
            match &ctl {
                None => CloseDecision::Close,
                Some(weak) => match weak.upgrade() {
                    None => CloseDecision::Close,
                    Some(rc) => match rc.try_borrow_mut() {
                        Ok(mut c) => c.on_close_requested(),
                        Err(_) => CloseDecision::KeepOpen,
                    },
                },
            }
        }
    };
    app.on_close_clicked({
        let weak = app.as_weak();
        let close_decision = close_decision.clone();
        move || {
            if close_decision() == CloseDecision::Close {
                if let Some(app) = weak.upgrade() {
                    let _ = app.hide();
                }
                let _ = slint::quit_event_loop();
            }
        }
    });
    app.window().on_close_requested(move || {
        crate::diag_ctl::timed("on_close_requested", || match close_decision() {
            CloseDecision::KeepOpen => CloseRequestResponse::KeepWindowShown,
            CloseDecision::Close => CloseRequestResponse::HideWindow,
        })
    });
    let window_frame: Rc<RefCell<Option<WindowFrame>>> = Rc::new(RefCell::new(None));
    let key_path: Option<Rc<KeyPath>> = ctl.as_ref().map(|rc| {
        install_window_filter(
            &app,
            FilterState {
                ctl: Rc::downgrade(rc),
                front: front.clone(),
                host: host.clone(),
                initial: initial.clone(),
                window_frame: window_frame.clone(),
                caret: caret.clone(),
                drawer: drawer_view.clone(),
                e2e: parked,
                background_parked: background_parked.clone(),
                software: no_notifier.clone(),
            },
        )
    });
    // macOS: the menu bar, once the event loop runs (winit sets its own default menu at launch).
    #[cfg(target_os = "macos")]
    if let Some(kp) = &key_path {
        install_mac_menu(&app, kp.clone());
    }
    app.on_toggle_grid_renderer({
        let host = host.clone();
        let render_now = render_now.clone();
        let refresh_overlay = refresh_overlay.clone();
        move || {
            crate::diag_ctl::timed("on_toggle_grid_renderer", || {
                host.borrow_mut().toggle_painter();
                render_now();
                refresh_overlay();
            });
        }
    });

    // The overlay refreshes twice a second, and only while it is shown.
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(500), {
        let weak = app.as_weak();
        let refresh_overlay = refresh_overlay.clone();
        move || {
            if weak.upgrade().is_some_and(|app| app.get_overlay_visible()) {
                crate::diag_ctl::timed("overlay_refresh", &refresh_overlay);
            }
        }
    });

    // Without a notifier nothing re-renders a dirty grid, so poll for it (M2's live output).
    let frame_timer = slint::Timer::default();
    if no_notifier.get() {
        // When the grid was last painted, by the timer or by a wake-up.
        let last_paint = Rc::new(Cell::new(std::time::Instant::now()));
        // The caret shape is read here too: a popup opening does not dirty the grid by itself.
        let caret_weak = app.as_weak();
        frame_timer.start(slint::TimerMode::Repeated, FRAME_POLL, {
            let host = host.clone();
            let render_now = render_now.clone();
            let last_paint = last_paint.clone();
            let caret_weak = caret_weak.clone();
            let drawer_paint = drawer_paint.clone();
            #[cfg(windows)]
            let front = front.clone();
            move || {
                if let Some(app) = caret_weak.upgrade() {
                    sync_caret_shape(&app, &host);
                    #[cfg(windows)]
                    crate::uia_glue::keys(&app, &front);
                    #[cfg(target_os = "macos")]
                    ax_out_of_sight(&app);
                }
                let second = caret_weak.upgrade().filter(|a| drawer_paint.is_due(a));
                if repaint_due(host.borrow().is_dirty()) {
                    last_paint.set(std::time::Instant::now());
                    crate::diag_ctl::timed("frame_render", &render_now);
                } else if let Some(app) = second {
                    // The second shell alone: the tab's grid is not painted again for it.
                    last_paint.set(std::time::Instant::now());
                    crate::diag_ctl::timed("frame_render", || drawer_paint.draw(&app));
                }
            }
        });
        let hook: Rc<dyn Fn()> = {
            let host = host.clone();
            let render_now = render_now.clone();
            let caret_weak = caret_weak.clone();
            let drawer_paint = drawer_paint.clone();
            #[cfg(windows)]
            let front = front.clone();
            Rc::new(move || {
                if let Some(app) = caret_weak.upgrade() {
                    sync_caret_shape(&app, &host);
                    #[cfg(windows)]
                    crate::uia_glue::keys(&app, &front);
                    #[cfg(target_os = "macos")]
                    ax_out_of_sight(&app);
                }
                let second = caret_weak.upgrade().filter(|a| drawer_paint.is_due(a));
                let since = last_paint.get().elapsed();
                if paint_on_wake(since, host.borrow().is_dirty()) {
                    last_paint.set(std::time::Instant::now());
                    crate::diag_ctl::timed("frame_render", &render_now);
                } else if let Some(app) = second.filter(|_| paint_on_wake(since, true)) {
                    last_paint.set(std::time::Instant::now());
                    crate::diag_ctl::timed("frame_render", || drawer_paint.draw(&app));
                }
            })
        };
        SOFTWARE_PAINT.with(|h| *h.borrow_mut() = Some(hook));
    }

    // The look (Task 26): the first frame wears the saved theme, opaque (no flash of the default), because
    // the controller applies BEFORE the show. The window frame needs a handle, so it joins after.
    let look_prefs = stores
        .as_ref()
        .map_or_else(PrefStore::memory, |(_, _, p, _, _)| p.clone());
    let look = {
        let ctl = LookCtl::new(
            &app,
            LookStore::new(look_prefs),
            host.clone(),
            window_frame.clone(),
            args.look.clone(),
        );
        if sample {
            // Headless-style runs apply once, with their overrides, and never listen. An `--e2e` run
            // listens like the real app: PT's e2e drives Settings and reads the live chrome, and a
            // picked accent or background must reach the window (FLARE-DEFECT, Task 34).
            let rc = ctl.install_quiet();
            rc.borrow_mut().apply_now();
            rc
        } else {
            let rc = ctl.install();
            rc.borrow_mut().apply_now();
            rc
        }
    };
    // An `--e2e` window is placed on the parking spot BEFORE it first shows, so it is never on a
    // monitor, not even for the few ticks until its handle exists and the timer styles it.
    if let Some((x, y)) = e2e_first_position(parked) {
        app.window()
            .set_position(slint::PhysicalPosition::new(x, y));
    }
    app.show()?;
    // The watchdog: the UI thread beats every 50 ms, and the hung-window poll looks at this window.
    let beat_timer = crate::diag_ctl::beat_timer();
    // A bell flashes the taskbar button while the window is not in front (no sound). Under --e2e the
    // window is parked and has no button, so the flash is only counted.
    if let Some(rc) = &ctl {
        let weak = app.as_weak();
        let e2e = args.e2e;
        rc.borrow_mut().set_flash(Rc::new(move || {
            // The HWND on Windows; on macOS the content view, which only says the window exists (the
            // Dock's attention is the app's, `flare_win::dock`).
            let Some(hwnd) = weak.upgrade().and_then(|a| native_view_of(&a)) else {
                return;
            };
            if e2e {
                if !flare_win::taskbar_flash::is_foreground(hwnd) {
                    crate::e2e_probes::core::record_flash();
                }
            } else {
                flare_win::taskbar_flash::flash_unless_foreground(hwnd);
            }
        }));
    }
    // The handle does not exist before the event loop runs: style and park when it appears.
    // `--start-hidden` takes the same park as `--e2e` (rule 301), and nothing else of the e2e.
    let park_timer = parked.then(|| park_e2e_window_when_ready(&app));
    if args.e2e {
        tell_renderer(
            effective,
            note.borrow().as_deref(),
            app.window().scale_factor(),
        );
        if let (Some(rc), Some(kp)) = (&ctl, &key_path) {
            crate::e2e_glue::install(&app, rc, args, kp, backends_clip.clone());
        }
    }
    // The agent: the process poll, and the taskbar overlay. Under --e2e the real overlay is never
    // touched: a recording shell stands in, so the badge's text can be read.
    if let Some(rc) = &ctl {
        let mut c = rc.borrow_mut();
        c.start_agent_poll();
        if args.e2e {
            c.set_taskbar_badge(flare_win::taskbar::TaskbarBadge::with_shell(Box::new(
                flare_win::taskbar::RecordShell,
            )));
        } else {
            // macOS: the badge is the Dock tile's, which needs no window handle (Windows waits for
            // the HWND below).
            #[cfg(target_os = "macos")]
            c.set_taskbar_badge(flare_win::taskbar::TaskbarBadge::new(0));
            // macOS (rule 1155): the agent's cursor, the glow round the page and the agent's arrow are click-through
            // views over the content view, found when first drawn (the window has its view by then), so they need
            // no handle now. The pad is never shown: "Draw arrow" is not offered on the Mac (rule 1124).
            #[cfg(target_os = "macos")]
            {
                use flare_win::page_overlay::{OverlayCursor, OverlayGlow, ViewSource};
                let weak = app.as_weak();
                let source: ViewSource = std::rc::Rc::new(move || {
                    let app = weak.upgrade()?;
                    let view = native_view_of(&app)?;
                    Some((view, f64::from(app.window().scale_factor())))
                });
                c.set_agent_border(Box::new(OverlayGlow::new(source.clone())));
                c.set_agent_cursor(Box::new(OverlayCursor::new(source.clone())));
                c.set_agent_arrows(
                    Box::new(OverlayCursor::new(source.clone())),
                    Box::new(OverlayCursor::new(source)),
                    Box::new(flare_win::agent_cursor::RecordPad),
                );
            }
        }
        // macOS: no pad catches the mouse over the page and the pointer is not read yet, so "Draw arrow" is not
        // offered (rule 1124); the agent's arrow still points and its look still carries it.
        #[cfg(not(windows))]
        c.set_draw_offered(false);
    }
    // What needs the window's handle, once it has one: the watchdog's hung-window poll, the exe's
    // own icon on the window (again on every scale-factor change) and the taskbar overlay.
    let handle_timer = {
        let ctl = ctl.clone();
        let e2e = args.e2e;
        when_handle_ready(
            &app,
            "the watchdog, the icon and the badge",
            move |_, hwnd| {
                crate::diag_ctl::set_window(hwnd);
                crate::startup::apply_window_icon(Some(hwnd));
                // No subclass for `TaskbarButtonCreated`: one beside AccessKit's crashed the window
                // as the first overlay was set (2026-10-26). A gained focus redraws the badge instead.
                if let Some(rc) = ctl.filter(|_| !e2e) {
                    let mut c = rc.borrow_mut();
                    c.set_taskbar_badge(flare_win::taskbar::TaskbarBadge::new(hwnd));
                    // The agent's cursor and the border round the page while it works: windows owned
                    // by this one (under --e2e the recording stand-ins WebCtl starts with stay).
                    // macOS has its own views, set up without a handle above (rule 1155).
                    #[cfg(windows)]
                    {
                        c.set_agent_border(Box::new(flare_win::agent_cursor::GlowWindow::new(
                            hwnd,
                        )));
                        c.set_agent_cursor(Box::new(flare_win::agent_cursor::CursorWindow::new(
                            hwnd,
                        )));
                    }
                    // The arrows over the page and the pad the person draws on (rules 254 to 256).
                    #[cfg(windows)]
                    c.set_agent_arrows(
                        Box::new(flare_win::agent_cursor::ArrowWindow::new(hwnd)),
                        Box::new(flare_win::agent_cursor::ArrowWindow::new(hwnd)),
                        Box::new(flare_win::agent_cursor::PadWindow::new(hwnd)),
                    );
                }
            },
        )
    };
    if initial.as_ref().is_some_and(|i| i.maximise) {
        app.window().set_maximized(true);
    }
    if !sample {
        app.window().with_winit_window(|w| w.set_ime_allowed(true));
    }
    // The window frame (Task 25): the edge and the dark or light frame. It needs the handle of the window,
    // so it is made after the show; the look controller (Task 26) drives it from the settings.
    // The handle can be missing right after the show (the winit backend makes the native window
    // once the event loop runs, as under `--e2e`): a short timer then attaches the frame the
    // moment the handle exists, or the edge would never follow the theme.
    let window_frame_timer = (!attach_window_frame(&app, &window_frame, &look, args.e2e))
        .then(|| attach_frame_when_ready(&app, &window_frame, &look, args.e2e));
    // The first size, before Slint's `changed` callbacks have fired.
    host.borrow_mut().resize(
        app.get_grid_phys_width().max(0) as u32,
        app.get_grid_phys_height().max(0) as u32,
        app.get_scale(),
    );
    render_now();
    refresh_overlay();
    if let Some(rc) = &ctl {
        // Placeholders are drawn already; the restore answers on a worker and settles in place.
        AppCtl::start_restore(rc);
    }
    // The window is up and the restore is under way: the update engine starts (an e2e offer is set
    // once, so the chip shows with no check made), and the verb is repaired on a worker.
    if let Some((engine, preset)) = &update_engine {
        engine.start();
        if let Some(offer) = preset {
            engine.set_offer(offer.clone());
        }
    }
    if let Some(switch) = verb_switch.take() {
        // The Explorer verb is repaired on a worker once the first frame is up (M10 Task 63).
        crate::startup_trace::after_first_frame("verb_reconcile", move || switch.reconcile());
    }
    // Windows: the window comes up once it has its GPU device (rule 1824).
    #[cfg(windows)]
    let result = crate::gpu_recovery::run(&app);
    #[cfg(not(windows))]
    let result = app.run();
    // The control channel stops first of all: no call may reach the window once it is going (a waiting
    // one answers `unavailable` within 50 ms; the stop is bounded by its own 2 s, inside the quit).
    if let Some(server) = ctl_server.take() {
        let left = server.stop();
        if left > 0 {
            log::warn!("control channel: {left} call(s) still running at quit");
        }
    }
    // Dictation stops next: engine, host, hook and link are gone before the shells are killed.
    crate::dictation_ctl::stop_all();
    if let Some((engine, _)) = &update_engine {
        engine.stop();
    }

    // After run(): the end of life once more (idempotent), so no path leaves a shell behind.
    // Never through on_close_requested: a working agent would ask again with no window left to
    // answer it, and the shells would outlive the app.
    if let Some(rc) = &ctl
        && let Ok(mut c) = rc.try_borrow_mut()
    {
        c.end();
    }
    if let Some((tabs, window, prefs, panels, plugins)) = &stores {
        flush_stores(tabs, window, prefs, panels, plugins.storage());
    }
    // The mini-apps' folders go with the run (one a browser still holds is renamed aside and deleted
    // by the next start).
    if let Some(inst) = instance.as_ref() {
        flare_surfaces::app::clean_root(&flare_surfaces::app::apps_root(&inst.profile.dir)); // sync-ok: quit path, after the window and the channel are gone
        // A clean quit: the plugins' run record is closed (safe mode counts the runs that end without this).
        if !args.e2e {
            crate::plugin_safe::clean_exit(&inst.profile.dir); // sync-ok: quit path, after the window and the channel are gone
        }
    }
    APP_CTL.with(|cell| *cell.borrow_mut() = None);
    LookCtl::uninstall();
    let mut instance = instance;
    let server = instance.as_mut().and_then(|i| i.server.borrow_mut().take());
    if let Some(s) = server {
        s.stop();
    }
    if let Some(w) = session_end {
        w.stop();
    }
    drop(timer);
    drop(frame_timer);
    SOFTWARE_PAINT.with(|h| *h.borrow_mut() = None);
    drop(beat_timer);
    drop(park_timer);
    drop(handle_timer);
    drop(window_frame_timer);
    drop(instance); // the lock is released last
    result
}

/// The size (logical) and position (physical) the window opens with.
/// The saved position to apply, if any. An `--e2e` run never applies one: its window stays parked
/// off every monitor (the size is still applied).
pub fn saved_position(init: &InitialWindow, e2e: bool) -> Option<(i32, i32)> {
    if e2e { None } else { init.pos }
}

fn apply_initial(app: &AppWindow, init: &InitialWindow, e2e: bool) {
    let window = app.window();
    window.set_size(slint::LogicalSize::new(
        init.logical_size.0 as f32,
        init.logical_size.1 as f32,
    ));
    if let Some((x, y)) = saved_position(init, e2e) {
        window.set_position(slint::PhysicalPosition::new(x, y));
    }
}

/// How long after the window is made a scale change may still re-apply the saved bounds.
const REAPPLY_WINDOW: Duration = Duration::from_secs(3);

/// The saved bounds, re-applied ONCE on a scale change at startup (the saved scale may differ
/// from the monitor the window opens on). Later, a scale change means the user moved the window
/// to another monitor, and snapping it back to the saved spot would be wrong: so the chance
/// ends at the first key or click, or after `REAPPLY_WINDOW`.
struct Reapply<T> {
    value: Option<T>,
    since: Instant,
}

impl<T> Reapply<T> {
    fn new(value: Option<T>, since: Instant) -> Self {
        Self { value, since }
    }

    fn user_acted(&mut self) {
        self.value = None;
    }

    fn take(&mut self, now: Instant) -> Option<T> {
        let v = self.value.take()?;
        (now.saturating_duration_since(self.since) <= REAPPLY_WINDOW).then_some(v)
    }
}

struct FilterState {
    ctl: std::rc::Weak<RefCell<AppCtl>>,
    front: FrontCell,
    host: Rc<RefCell<GridHost>>,
    initial: Option<InitialWindow>,
    /// Filled after the show, when the window has its handle.
    window_frame: Rc<RefCell<Option<WindowFrame>>>,
    /// The IME caret hold (Task 24b): a typed key opens its window.
    caret: Rc<RefCell<CaretFollower>>,
    /// The second shell of the tab in front, and whether it has the keyboard.
    drawer: Rc<DrawerView>,
    /// `--e2e` or `--start-hidden`: the saved position is never applied (the window stays parked).
    e2e: bool,
    /// A `--start-hidden` window not raised yet: its parked place is never saved as the person's (rule 301).
    background_parked: Rc<Cell<bool>>,
    /// Slint's software renderer draws (it has no rendering notifier).
    software: Rc<Cell<bool>>,
}

/// Everything a key (and a focus change) needs: the winit filter and the e2e glue both go through
/// it, so a test key takes exactly the path of a real one.
pub(crate) struct KeyPath {
    pub ctl: std::rc::Weak<RefCell<AppCtl>>,
    pub front: FrontCell,
    /// The IME caret hold (Task 24b): a typed key opens its window.
    pub caret: Rc<RefCell<CaretFollower>>,
    /// The second shell of the tab in front, and whether it has the keyboard. `front` never is a second shell.
    pub drawer: Rc<DrawerView>,
    /// Codes whose press the app consumed: their release must not reach the shell either.
    pub consumed: RefCell<HashSet<String>>,
    /// Codes whose press went on to Slint: their release goes there too, or Slint keeps the key held (a modifier
    /// stays down for its fields until the window loses the focus, rule 1238). Emptied when the focus goes.
    pub slint_down: RefCell<HashSet<String>>,
    pub app: slint::Weak<AppWindow>,
    /// The grid's cell metrics and size: a wheel turn is placed on a cell with them.
    pub host: Rc<RefCell<GridHost>>,
    /// The wheel's fractional remainders (lines and touchpad pixels).
    pub wheel_accum: RefCell<WheelAccum>,
}

/// One wheel turn as the window or the e2e glue receives it: wheel lines (a mouse notch is 1.0, a
/// smooth touchpad sends fractions) or physical touchpad pixels.
pub(crate) type WheelDelta = crate::live::ScrollDelta;

impl KeyPath {
    pub(crate) fn new(
        ctl: std::rc::Weak<RefCell<AppCtl>>,
        front: FrontCell,
        caret: Rc<RefCell<CaretFollower>>,
        drawer: Rc<DrawerView>,
        app: slint::Weak<AppWindow>,
        host: Rc<RefCell<GridHost>>,
    ) -> Self {
        Self {
            ctl,
            front,
            caret,
            drawer,
            consumed: RefCell::new(HashSet::new()),
            slint_down: RefCell::new(HashSet::new()),
            app,
            host,
            wheel_accum: RefCell::new(WheelAccum::new()),
        }
    }

    /// The terminal a typed key and an input method's text go to: the tab's own, or its second shell while it can be seen.
    fn typing_to(&self) -> Option<Arc<TermHandle>> {
        let app = self.app.upgrade()?;
        typing_target(
            self.front.borrow().as_ref(),
            self.drawer.front.borrow().as_ref(),
            typing_now(&app),
        )
    }

    /// Whether a point (css px) is the terminal's to scroll: the one gate the real wheel and the e2e
    /// wheel share. Over the strip, the sidebar's tab list, the help sheet, a menu or any popup the
    /// wheel stays with Slint (audit 2026-10-20: M5).
    pub(crate) fn wheel_is_terminals_at(&self, app: &AppWindow, p_css: (f32, f32)) -> bool {
        // The chat stands over it.
        if app.get_chat_on() {
            return false;
        }
        let k = app.get_scale().max(0.01);
        let grid = (
            app.get_grid_left(),
            app.get_grid_top(),
            app.get_grid_phys_width() as f32 / k,
            app.get_grid_phys_height() as f32 / k,
        );
        self.wheel_is_grids_at(app, p_css, grid)
    }

    /// The second shell, when a wheel turn at a point (css px) is its to scroll: the same gate over the drawer's grid.
    fn second_shell_at(&self, app: &AppWindow, p_css: (f32, f32)) -> Option<Arc<TermHandle>> {
        let k = app.get_scale().max(0.01);
        let grid = (
            app.get_drawer_left(),
            app.get_drawer_top(),
            app.get_drawer_phys_width() as f32 / k,
            app.get_drawer_phys_height() as f32 / k,
        );
        let over = app.get_drawer_shown() && self.wheel_is_grids_at(app, p_css, grid);
        self.drawer.front.borrow().clone().filter(|_| over)
    }

    /// `grid`: left, top, width and height in css px.
    fn wheel_is_grids_at(
        &self,
        app: &AppWindow,
        p_css: (f32, f32),
        grid: (f32, f32, f32, f32),
    ) -> bool {
        let k = app.get_scale().max(0.01);
        let help_open = app.global::<HelpBridge>().get_open();
        let window_w = app.window().size().width as f32 / k;
        let gate = WheelGate {
            front_is_grid: app.get_front_kind() == 0,
            chrome_focus: app.get_chrome_has_focus(),
            menu_open: app.get_menu_open(),
            grid,
            help_from: help_open.then(|| window_w - app.get_help_sheet_w()),
        };
        wheel_is_terminals(p_css, &gate)
    }

    /// One wheel turn at `cursor_phys` (window pixels), through the path the real window takes and
    /// the e2e glue shares: the gate, the notches (whole ones, the remainder kept), Ctrl zooms, else
    /// the shell under the pointer, the front tab's or its second one, scrolls at the cell there (the
    /// grid's own origin, not a repeated layout) and the GPU path is woken.
    ///
    /// On macOS `phase` filters it first (rule 1129): momentum moves nothing, and a trackpad drag
    /// moves one line per cell height, as in Terminal.app. Off macOS the phase is never read.
    /// `shift` moves the main screen's view even when a program owns the mouse (rule 1710).
    /// Over the panel's picture Ctrl zooms the picture: Slint gets that turn, told by `wheel-zoom`.
    pub(crate) fn wheel(
        &self,
        delta: WheelDelta,
        phase: ScrollPhase,
        cursor_phys: (f64, f64),
        ctrl: bool,
        shift: bool,
    ) -> EventResult {
        let Some(app) = self.app.upgrade() else {
            return EventResult::Propagate;
        };
        let k = f64::from(app.get_scale()).max(0.01);
        let (x, y) = cursor_phys;
        // Slint does not hear Ctrl while the terminal has the keys, so its own event would not say it.
        app.set_wheel_zoom(ctrl && picture_at(&app, ((x / k) as f32, (y / k) as f32)));
        let Some(handle) = self.front.borrow().clone() else {
            return EventResult::Propagate;
        };
        let at = ((x / k) as f32, (y / k) as f32);
        let second = self.second_shell_at(&app, at);
        if second.is_none() && !self.wheel_is_terminals_at(&app, at) {
            return EventResult::Propagate;
        }
        // Both grids have the same cells.
        let (m, dims) = {
            let h = self.host.borrow();
            (h.metrics(), h.dims())
        };
        let (handle, (cols, rows), corner) = match second {
            Some(shell) => {
                let dims = shell.size();
                (shell, dims, (app.get_drawer_left(), app.get_drawer_top()))
            }
            None => (handle, dims, (app.get_grid_left(), app.get_grid_top())),
        };
        let step = if cfg!(target_os = "macos") {
            self.wheel_accum
                .borrow_mut()
                .add_mac(delta, phase, m.cell_h, ctrl)
        } else {
            let _ = phase;
            WheelStep::Notches(match delta {
                WheelDelta::Lines(l) => self.wheel_accum.borrow_mut().add_lines(l),
                WheelDelta::Pixels(px) => self.wheel_accum.borrow_mut().add(px, m.cell_h),
            })
        };
        let notches = match step {
            WheelStep::Notches(n) | WheelStep::Lines(n) => n,
        };
        // Ctrl+wheel (Cmd on the Mac) zooms every tab at once, a pixel a notch, unsaved (rule 1154).
        if ctrl {
            for _ in 0..notches.unsigned_abs().min(64) {
                self.with_ctl(&mut |c| {
                    c.zoom_front(f64::from(notches.signum()));
                });
            }
            return EventResult::PreventDefault;
        }
        if notches != 0 {
            let origin = (f64::from(corner.0) * k, f64::from(corner.1) * k);
            let (col, row) = cell_at(x, y, origin, &m, cols, rows);
            let moved = match step {
                WheelStep::Notches(n) => handle.wheel(n, col, row, shift),
                WheelStep::Lines(n) => handle.wheel_lines(n, col, row, shift),
            };
            if moved {
                app.window().request_redraw();
            }
        }
        EventResult::PreventDefault
    }

    fn with_ctl(&self, f: &mut dyn FnMut(&mut AppCtl)) {
        if let Some(rc) = self.ctl.upgrade()
            && let Ok(mut c) = rc.try_borrow_mut()
        {
            f(&mut c);
        }
    }
}

/// An edge is held with the pointer: the panel's or the second shell's drawer's.
pub(crate) fn splitting(app: &AppWindow) -> bool {
    app.get_panel_splitting() || app.get_drawer_splitting()
}

/// Whether the panel shows a picture at `p_css` (css px), the space beside the picture included. What lies over it is
/// Slint's to find.
pub(crate) fn picture_at(app: &AppWindow, p_css: (f32, f32)) -> bool {
    let (l, t) = (app.get_panel_body_x(), app.get_panel_body_y());
    app.get_panel_shown()
        && app.get_panel_kind() == 1
        && (l..=l + app.get_panel_body_w()).contains(&p_css.0)
        && (t..=t + app.get_panel_body_h()).contains(&p_css.1)
}

/// Makes Flare's menu the Mac menu bar (`mac_menu`), after winit's launch has set its default one.
/// Each item runs on the next turn of the loop, never inside AppKit's menu tracking.
#[cfg(target_os = "macos")]
fn install_mac_menu(app: &AppWindow, kp: Rc<KeyPath>) {
    let weak = app.as_weak();
    slint::Timer::single_shot(Duration::ZERO, move || {
        let kp = kp.clone();
        let live_kp = kp.clone();
        let weak = weak.clone();
        let handler: flare_win::menu_bar::MenuHandler = Rc::new(move |tag, held| {
            let Some(cmd) = crate::mac_menu::from_tag(tag) else {
                return;
            };
            let kp = kp.clone();
            let weak = weak.clone();
            slint::Timer::single_shot(Duration::ZERO, move || run_menu_cmd(&kp, &weak, cmd, held));
        });
        if !flare_win::menu_bar::install(&crate::mac_menu::main_menu(), handler) {
            log::warn!("the menu bar could not be installed");
            return;
        }
        install_sessions_menu(live_kp);
    });
}

/// The Sessions menu is made again from the Flare mark's rows each time it opens (rule 1972): counts, greyed rows
/// with their reasons and the Remote Control submenu. A pick runs on the next turn of the loop, as the mark's would.
#[cfg(target_os = "macos")]
fn install_sessions_menu(kp: Rc<KeyPath>) {
    let paths: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
    let (kp2, paths2) = (kp.clone(), paths.clone());
    let source: flare_win::menu_bar::LiveSource = Rc::new(move || {
        let mut rows = None;
        kp2.with_ctl(&mut |c| rows = Some(c.mark_menu_rows()));
        let (items, p) = crate::mac_menu::sessions_items(&rows?);
        *paths2.borrow_mut() = p;
        Some(items)
    });
    let handler: flare_win::menu_bar::LiveHandler = Rc::new(move |id| {
        let Some(path) = paths.borrow().get(id).cloned() else {
            return;
        };
        let kp = kp.clone();
        slint::Timer::single_shot(Duration::ZERO, move || {
            kp.with_ctl(&mut |c| c.mac_session_picked(&path));
        });
    });
    if !flare_win::menu_bar::make_live("Sessions", source, handler) {
        log::warn!("the Sessions menu could not be made live");
    }
}

/// A menu item: a key item is its key press, through the same path a typed key takes (a key a
/// Slint field has goes on to Slint, as Cmd, which Slint calls Control on macOS); Quit is the
/// window's close route; Command help is the title button's. `held`: the item's key is repeating.
#[cfg(target_os = "macos")]
fn run_menu_cmd(
    kp: &KeyPath,
    app: &slint::Weak<AppWindow>,
    cmd: crate::mac_menu::MenuCmd,
    held: bool,
) {
    use crate::mac_menu::MenuCmd;
    match cmd {
        MenuCmd::Quit => {
            if let Some(a) = app.upgrade() {
                a.invoke_close_clicked();
            }
        }
        MenuCmd::CommandHelp => kp.with_ctl(&mut |c| c.menu_command_help()),
        MenuCmd::CompactAllSessions | MenuCmd::EndAllSessions | MenuCmd::StartAllSessions => {
            if let Some(pick) = crate::mac_menu::session_pick(cmd) {
                kp.with_ctl(&mut |c| c.session_pick("", pick));
            }
        }
        _ => {
            let Some(mut ev) = crate::mac_menu::key_event(cmd) else {
                return;
            };
            ev.repeat = held;
            let down = handle_key(kp, &ev);
            let mut up = ev.clone();
            up.pressed = false;
            up.repeat = false;
            let _ = handle_key(kp, &up);
            if matches!(down, EventResult::Propagate)
                && let Some(a) = app.upgrade()
            {
                forward_to_slint(&a, &ev);
            }
        }
    }
}

/// A Cmd key press for a Slint field (copy, paste, select all there).
#[cfg(target_os = "macos")]
fn forward_to_slint(app: &AppWindow, ev: &KeyEvent) {
    use slint::platform::{Key, WindowEvent};
    let w = app.window();
    let mut mods: Vec<slint::SharedString> = vec![Key::Control.into()];
    if ev.shift {
        mods.push(Key::Shift.into());
    }
    let key: slint::SharedString = ev.key.to_lowercase().into();
    for m in &mods {
        w.dispatch_event(WindowEvent::KeyPressed { text: m.clone() });
    }
    w.dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
    w.dispatch_event(WindowEvent::KeyReleased { text: key });
    for m in mods.iter().rev() {
        w.dispatch_event(WindowEvent::KeyReleased { text: m.clone() });
    }
}

/// One key event, from winit or from the test hook: the controller first, then the shell.
/// Returns what the window should do with the event.
pub(crate) fn handle_key(kp: &KeyPath, ev: &KeyEvent) -> EventResult {
    if reserved_for_slint(&ev.code) {
        return EventResult::Propagate;
    }
    if ev.pressed {
        // A typed key opens the IME caret hold (Task 24b) of the terminal it goes to.
        let hold = if kp.drawer.keys.get() {
            &kp.drawer.caret
        } else {
            &*kp.caret
        };
        hold.borrow_mut()
            .on_key(crate::ui_clock::monotonic_ms() as i64);
    }
    let mut chrome_focus = kp
        .app
        .upgrade()
        .is_some_and(|a| a.get_chrome_has_focus() || a.get_find_input_focused());
    // macOS: the page drawn in the panel has the keys: their key ups are its own too.
    if !ev.pressed && !chrome_focus {
        kp.with_ctl(&mut |c| chrome_focus = c.page_has_keys());
    }
    let outcome = if ev.pressed {
        let mut out = KeyOutcome::Slint;
        kp.with_ctl(&mut |c| out = c.on_key(ev));
        match out {
            KeyOutcome::Consumed => {
                kp.consumed.borrow_mut().insert(ev.code.clone());
            }
            KeyOutcome::Slint => {
                kp.slint_down.borrow_mut().insert(ev.code.clone());
            }
            KeyOutcome::Pty => {}
        }
        out
    } else {
        kp.with_ctl(&mut |c| c.on_key_up(ev));
        let consumed = kp.consumed.borrow_mut().remove(&ev.code);
        let slint_had_press = kp.slint_down.borrow_mut().remove(&ev.code);
        release_outcome(consumed, slint_had_press, chrome_focus)
    };
    // A modifier let go reaches Slint unless the app took its press: Slint clears a held modifier only on
    // its key-up or on a focus loss, so a swallowed one breaks typing in its fields (rule 1238).
    let modifier_up =
        !ev.pressed && crate::keymap::is_modifier_code(&ev.code) && outcome != KeyOutcome::Consumed;
    let (action, to_pty) = key_outcome_to_filter(outcome);
    if !to_pty {
        return to_event_result(action);
    }
    let Some(handle) = kp.typing_to() else {
        // Nothing to type into (Settings, the start screen): swallow the key, never a modifier's release.
        return if modifier_up {
            EventResult::Propagate
        } else {
            EventResult::PreventDefault
        };
    };
    // AppCtl decided (copy, paste, delete over a selection and the agent's newline are
    // its own); what is left for the shell is typed here, the Mac way on macOS (Cmd never types).
    // A remote tab's host may read the editing keys another way (rule 1391); a full-screen program gets them as is.
    let mut key = crate::keymap::pty_key(crate::keymap::app_key_os(), ev, false);
    kp.with_ctl(&mut |c| key = c.front_pty_key(ev, &handle));
    match key {
        PtyKey::Event(e) => {
            handle.send_key(&e);
        }
        PtyKey::Text(t) => handle.send_text(&t),
        PtyKey::Nothing => {}
    }
    // A key lights the caret at once, even when nothing echoes (rule 1233): the caret of the terminal that got it.
    if ev.pressed {
        let relit = if kp.drawer.keys.get() {
            // The second grid is its painter's: it lights the caret at the frame asked for here.
            kp.drawer.lit.set(true);
            true
        } else {
            kp.host
                .try_borrow_mut()
                .is_ok_and(|mut h| h.caret_activity(Instant::now()))
        };
        if relit && let Some(app) = kp.app.upgrade() {
            app.window().request_redraw();
        }
    }
    if modifier_up {
        // The shell had the release; Slint lets go of the modifier too.
        return EventResult::Propagate;
    }
    EventResult::PreventDefault
}

/// Text an input method made, for the terminal with the keyboard.
pub(crate) fn ime_text(kp: &KeyPath, text: &str) -> EventResult {
    match kp.typing_to() {
        Some(handle) => {
            handle.send_text(text);
            EventResult::PreventDefault
        }
        None => {
            // The tab in front may show its chat: the text is its field's.
            let mut taken = false;
            kp.with_ctl(&mut |c| taken = c.chat_ime(text));
            if taken {
                EventResult::PreventDefault
            } else {
                EventResult::Propagate
            }
        }
    }
}

/// Pure (rule 1238): where a key's release goes. A key whose press Slint had is let go there, whatever has the keys
/// now; then a release the app consumed the press of stays the app's; then a Slint field with the keys takes it; else
/// the shell.
pub(crate) fn release_outcome(
    consumed: bool,
    slint_had_press: bool,
    chrome_focus: bool,
) -> KeyOutcome {
    if slint_had_press {
        KeyOutcome::Slint
    } else if consumed {
        KeyOutcome::Consumed
    } else if chrome_focus {
        KeyOutcome::Slint
    } else {
        KeyOutcome::Pty
    }
}

/// Pure (rule 1113): whether winit's own `Focused` is dropped. macOS under `--e2e` only: the parked
/// window is an accessory's that is never key, so AppKit reports it as having lost the focus when it is
/// parked, and every "the person is looking" rule then read the run as away (a visited tab kept its
/// Finished mark on the Mac runner). The Windows e2e window, no-activate, never gets either event; on
/// both systems the scenarios move the focus with the hook's `Focus` alone.
pub(crate) fn e2e_drops_native_focus(mac: bool, e2e: bool) -> bool {
    mac && e2e
}

/// The window gained or lost the focus (winit's `Focused`, or the test hook's `Focus`).
pub(crate) fn handle_focus(kp: &KeyPath, on: bool) {
    // Slint lets go of every key it held when the window loses the focus: the releases owed to it are void (rule 1238).
    if !on {
        kp.slint_down.borrow_mut().clear();
    }
    // The caret ticks only in a focused window, lit the moment the focus comes back (rule 1233).
    if let Ok(mut h) = kp.host.try_borrow_mut() {
        h.set_window_focus(on, Instant::now());
    }
    if let Some(app) = kp.app.upgrade() {
        app.window().request_redraw();
        system_caret(&app, |p| p.focus(on));
        #[cfg(windows)]
        if !on {
            crate::uia_glue::lose_keys();
        }
        #[cfg(target_os = "macos")]
        if let Some(view) = native_view_of(&app) {
            flare_win::ax_terminal::focus(view, on && terminal_has_keys(&app));
        }
    }
    if on {
        // Coming back to the window is a look at the tab in front.
        kp.with_ctl(&mut |c| c.on_focus(true));
    } else {
        kp.with_ctl(&mut |c| c.on_focus_lost());
    }
}

thread_local! {
    /// The Win32 system caret (issue #70): it follows the IME area, so magnifiers and screen readers see where the
    /// typing goes. Kept on the UI thread, which owns the window and so the caret.
    static SYSTEM_CARET: RefCell<flare_win::system_caret::CaretPlan> = RefCell::default();
}

/// Plans a change to the system caret and makes its calls on the window.
fn system_caret(
    app: &AppWindow,
    step: impl FnOnce(&mut flare_win::system_caret::CaretPlan) -> Vec<flare_win::system_caret::CaretOp>,
) {
    let ops = SYSTEM_CARET.with(|p| step(&mut p.borrow_mut()));
    if ops.is_empty() {
        return;
    }
    if let Some(hwnd) = hwnd_of(app) {
        flare_win::system_caret::apply(hwnd, &ops);
    }
}

/// Arms the caret's tick (rule 1233) for the moment the caret next turns on or off, or stops it when nothing ticks:
/// no terminal in front, a hidden or hollow caret, Blink off, a window without the focus or a minimised one. The
/// timer only marks the grid dirty and asks for a redraw when the caret changes; the frame that follows arms it
/// again.
pub(crate) fn arm_blink(
    host: &Rc<RefCell<GridHost>>,
    timer: &Rc<slint::Timer>,
    app: &slint::Weak<AppWindow>,
) {
    let delay = match host.try_borrow() {
        Ok(h) => h.blink_delay(Instant::now()),
        Err(_) => return,
    };
    let minimised = app.upgrade().is_none_or(|a| is_minimised(a.window()));
    let Some(delay) = delay.filter(|_| !minimised) else {
        timer.stop();
        return;
    };
    let (h, t, w) = (Rc::downgrade(host), Rc::downgrade(timer), app.clone());
    timer.start(slint::TimerMode::SingleShot, delay, move || {
        let (Some(host), Some(timer)) = (h.upgrade(), t.upgrade()) else {
            return;
        };
        let changed = host
            .try_borrow_mut()
            .is_ok_and(|mut g| g.blink_tick(Instant::now()));
        if changed && let Some(app) = w.upgrade() {
            app.window().request_redraw();
        }
        arm_blink(&host, &timer, &w);
    });
}

/// The caret follows the keyboard: an outline while a popup, a dialog or a field holds it (audit V11).
pub(crate) fn sync_caret_shape(app: &AppWindow, host: &RefCell<GridHost>) {
    host.borrow_mut()
        .set_hollow_cursor(caret_hollow(app, false));
}

/// Whether the second shell has room on the page: its grid, not only the drawer's edge.
pub(crate) fn second_shell_seen(app: &AppWindow) -> bool {
    app.get_drawer_phys_width() > 0 && app.get_drawer_phys_height() > 0
}

/// Which of the tab's two terminals is typed in now ([`typing_in`]).
pub(crate) fn typing_now(app: &AppWindow) -> Typing {
    match typing_in(app.get_drawer_keys(), second_shell_seen(app)) {
        // The tab shows its chat: nobody types in the terminal behind it.
        Typing::Main if app.get_chat_on() => Typing::Nobody,
        t => t,
    }
}

/// Whether a terminal's caret is an outline: something else holds the keyboard, the other of the two terminals
/// included. `second`: the second shell's caret, else the tab's own. Both are while nobody is typed in.
pub(crate) fn caret_hollow(app: &AppWindow, second: bool) -> bool {
    let own = if second { Typing::Second } else { Typing::Main };
    crate::live::caret_is_hollow(
        app.get_chrome_has_focus(),
        app.get_find_input_focused(),
        app.get_menu_open(),
    ) || typing_now(app) != own
}

/// Each rendered frame: the IME rectangle goes to the cell the caret holds (Task 24b). The hold is
/// released on the alternate screen, after a resize and on a scrolled-back view. Nothing to place
/// without a tab in front. `ime_here` is false while the tab's second shell has the keyboard: the input method, the
/// system caret and the accessibility element are its (`place_drawer_ime`).
pub(crate) fn place_ime(
    app: &AppWindow,
    front: &FrontCell,
    caret: &RefCell<CaretFollower>,
    host: &GridHost,
    last_dims: &Cell<(usize, usize)>,
    ime_here: bool,
) {
    let Some(handle) = front.borrow().clone() else {
        // No terminal in front (Settings, the start screen): accessibility has no text cursor to follow.
        #[cfg(target_os = "macos")]
        ax_terminal_sync(app, None);
        #[cfg(windows)]
        crate::uia_glue::clear();
        return;
    };
    let dims = host.dims();
    let resized = last_dims.replace(dims) != dims;
    let held = held_caret(&handle, caret, resized);
    let scale = app.get_scale();
    let origin = (
        (app.get_grid_left() * scale).round() as i32,
        (app.get_grid_top() * scale).round() as i32,
    );
    if ime_here {
        place_caret(app, &handle, held, host, origin);
    }
}

/// Tells the system where the caret of the terminal with the keyboard is, the tab's own or the second shell: the input
/// method, the system caret and accessibility, which has one element for the two. `held` is the caret's cell and
/// `origin` the grid's corner in the window, device pixels.
fn place_caret(
    app: &AppWindow,
    handle: &Arc<TermHandle>,
    held: CaretPos,
    host: &GridHost,
    origin: (i32, i32),
) {
    let area = ime_area(
        held.line.max(0) as usize,
        held.x.max(0) as usize,
        &host.metrics(),
        origin,
    );
    give_ime(app, area);
    // Windows: the same cell is the cursor of the terminal's UI Automation element (issue #70, part 2).
    #[cfg(windows)]
    {
        let view = handle.with_emu_quiet(|e| (e.display_offset(), e.sel_generation()));
        crate::uia_glue::place(app, handle, held, view, host, origin);
    }
    // macOS: the same cell is the accessibility text cursor (issue #201, rule 1187), so Zoom, VoiceOver and Wind
    // follow typing. The cursor's line is its text.
    #[cfg(target_os = "macos")]
    {
        // The column is a cell; the line skips wide spacers, so the caret's index is the char that cell holds
        // (rule 1352).
        let (line, col) = handle.with_emu_quiet(|e| {
            let row = held.line.clamp(0, i64::from(i32::MAX)) as i32;
            (
                e.row_text(row),
                e.row_char_index(row, held.x.max(0) as usize),
            )
        });
        let (m, dims) = (host.metrics(), host.dims());
        let to_i32 =
            |v: usize, by: u32| (v as i64 * i64::from(by)).clamp(0, i64::from(i32::MAX)) as i32;
        ax_terminal_sync(
            app,
            Some(flare_win::ax_terminal::AxFrame {
                cell: flare_win::ax_caret::AxCell {
                    x: area.x,
                    y: area.y,
                    w: area.w as i32,
                    h: area.h as i32,
                },
                grid: flare_win::ax_caret::AxCell {
                    x: origin.0,
                    y: origin.1,
                    w: to_i32(dims.0, m.cell_w),
                    h: to_i32(dims.1, m.cell_h),
                },
                line,
                col,
            }),
        );
    }
}

/// `place_ime` for the second shell while it has the keyboard, after each drawn grid of the drawer. `resized`: its grid
/// got other columns or rows, which lets the hold go.
pub(crate) fn place_drawer_ime(
    app: &AppWindow,
    shell: &Arc<TermHandle>,
    caret: &RefCell<CaretFollower>,
    host: &GridHost,
    resized: bool,
) {
    let held = held_caret(shell, caret, resized);
    let scale = app.get_scale();
    let origin = (
        (app.get_drawer_left() * scale).round() as i32,
        (app.get_drawer_top() * scale).round() as i32,
    );
    place_caret(app, shell, held, host, origin);
}

/// The cell the caret of `handle` holds this frame (Task 24b).
fn held_caret(handle: &TermHandle, caret: &RefCell<CaretFollower>, resized: bool) -> CaretPos {
    let (cursor, scrolled, alt) = handle.with_emu_quiet(|e| {
        let (line, col) = e.cursor();
        (
            CaretPos {
                line: i64::from(line),
                x: col as i64,
            },
            e.display_offset() > 0,
            e.mode().alt_screen,
        )
    });
    let stops = crate::ime::hold_stops(&handle.take_cursor_stops());
    let mut caret = caret.borrow_mut();
    caret.on_stops(&stops);
    caret.on_frame(
        cursor,
        resized || scrolled || alt,
        crate::ui_clock::monotonic_ms() as i64,
    )
}

/// Puts the input method and the system caret at a cell of the window.
fn give_ime(app: &AppWindow, area: crate::ime::ImeArea) {
    crate::ime::record_area(area);
    // The focus is read here too, from Windows: a window that had it before the filter was installed never saw the
    // event.
    let focused = hwnd_of(app).is_some_and(flare_win::system_caret::has_focus);
    system_caret(app, |p| {
        let mut ops = p.focus(focused);
        ops.extend(p.place(area.x, area.y, area.h as i32));
        ops
    });
    let _ = app.window().with_winit_window(|w| {
        w.set_ime_cursor_area(
            PhysicalPosition::new(area.x, area.y),
            PhysicalSize::new(area.w, area.h),
        );
    });
}

/// For accessibility: whether the terminal holds the keyboard inside the window (no field, dialog, menu, panel or page
/// does, and it is no second shell out of sight).
#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn terminal_has_keys(app: &AppWindow) -> bool {
    let hollow = crate::live::caret_is_hollow(
        app.get_chrome_has_focus(),
        app.get_find_input_focused(),
        app.get_menu_open(),
    );
    crate::live::terminal_has_keys(
        hollow,
        app.get_panel_has_focus(),
        app.get_panel_web_focused(),
    ) && typing_now(app) != Typing::Nobody
}

/// macOS, at every frame: a second shell that has the keyboard and is out of sight draws no grid that would tell the
/// element, so the element gives the focus up here (posted once). The next drawn grid with the keyboard takes it back.
#[cfg(target_os = "macos")]
fn ax_out_of_sight(app: &AppWindow) {
    if typing_now(app) == Typing::Nobody
        && let Some(view) = native_view_of(app)
    {
        flare_win::ax_terminal::focus(view, false);
    }
}

/// macOS: tells the terminal's accessibility element (`flare_win::ax_terminal`) the frame: whether the terminal
/// holds the keyboard (the window has it and no field, panel or menu does) and what it shows (None with no terminal
/// in front). The first call hooks the window's view and gives the element a live probe of the keys, so a tracker
/// that asks between frames is told right.
#[cfg(target_os = "macos")]
fn ax_terminal_sync(app: &AppWindow, frame: Option<flare_win::ax_terminal::AxFrame>) {
    let Some(view) = native_view_of(app) else {
        return;
    };
    let window_keys = app
        .window()
        .with_winit_window(|w| w.has_focus())
        .unwrap_or(false);
    flare_win::ax_terminal::sync(view, window_keys && terminal_has_keys(app), frame);
    if !flare_win::ax_terminal::has_keys_probe() {
        let weak = app.as_weak();
        flare_win::ax_terminal::set_keys_probe(move || {
            weak.upgrade().is_some_and(|a| terminal_has_keys(&a))
        });
    }
}

/// One winit filter. It only converts: keys go to `AppCtl::on_key`, and the pointer, the files and
/// the window's own movements are reported to it. Physical keys, IME text and the wheel reach the
/// FRONT shell; a chord never does (the controller consumes it first).
fn install_window_filter(app: &AppWindow, st: FilterState) -> Rc<KeyPath> {
    let FilterState {
        ctl,
        front,
        host,
        initial,
        window_frame,
        caret,
        drawer,
        e2e,
        background_parked,
        software,
    } = st;
    let mods = Cell::new(ModifiersState::empty());
    let cursor = Cell::new((0.0_f64, 0.0_f64));
    // The key path (and the codes whose press the app consumed) is shared with the e2e glue.
    let kp = Rc::new(KeyPath::new(
        ctl.clone(),
        front,
        caret,
        drawer,
        app.as_weak(),
        host.clone(),
    ));
    let kp_out = kp.clone();
    let reapply = RefCell::new(Reapply::new(
        initial.filter(|i| !i.maximise),
        Instant::now(),
    ));
    let weak = app.as_weak();

    // While the pointer is OUTSIDE the window and the sidebar is collapsed, the cursor is read from
    // the system every 50 ms so the reveal zone just outside the edge still works.
    let edge_timer = Rc::new(slint::Timer::default());
    let edge = Rc::new(RefCell::new(EdgeWatch::new(
        Box::new({
            let weak = weak.clone();
            move || {
                let app = weak.upgrade()?;
                let w = app.window();
                let scale = f64::from(w.scale_factor()).max(0.01);
                let (p, s) = (w.position(), w.size());
                Some(RectF {
                    x: f64::from(p.x) / scale,
                    y: f64::from(p.y) / scale,
                    width: f64::from(s.width) / scale,
                    height: f64::from(s.height) / scale,
                })
            }
        }),
        Box::new({
            let weak = weak.clone();
            move || {
                let scale = weak
                    .upgrade()
                    .map_or(1.0, |a| f64::from(a.window().scale_factor()))
                    .max(0.01);
                real_cursor_phys().map_or(
                    PointF {
                        x: -1.0e6,
                        y: -1.0e6,
                    },
                    |(x, y)| PointF {
                        x: f64::from(x) / scale,
                        y: f64::from(y) / scale,
                    },
                )
            }
        }),
        Box::new({
            let ctl = ctl.clone();
            move |near: EdgeNear| {
                let Some(rc) = ctl.upgrade() else { return };
                let Ok(mut c) = rc.try_borrow_mut() else {
                    return;
                };
                if near.x == FAR.x && near.y == FAR.y {
                    c.on_cursor_left();
                } else {
                    c.on_cursor(near.x as f32, near.y as f32);
                }
            }
        }),
    )));

    // The pointer left the window: hover ends, and a collapsed sidebar starts watching the edge.
    let leave_held = Rc::new(Cell::new(false));
    let pointer_left: Rc<dyn Fn()> = {
        let ctl = ctl.clone();
        let weak = app.as_weak();
        let edge = edge.clone();
        let edge_timer = edge_timer.clone();
        Rc::new(move || {
            if let Some(rc) = ctl.upgrade()
                && let Ok(mut c) = rc.try_borrow_mut()
            {
                c.on_cursor_left();
            }
            if weak.upgrade().is_some_and(|a| a.get_sidebar_collapsed()) {
                edge.borrow_mut().set(true);
                let edge = edge.clone();
                edge_timer.start(
                    slint::TimerMode::Repeated,
                    Duration::from_millis(flare_win::edge_watch::EDGE_EVERY_MS),
                    move || edge.borrow_mut().tick(),
                );
            }
        })
    };
    let clicks = Rc::new(RefCell::new(ClickWatch::default()));
    // untimed: winit events arrive per pixel, so the handler keeps its own cheap path
    app.window().on_winit_window_event(move |window, event| {
        // The GPU device is gone (rule 1824): no frame before there is a new one.
        #[cfg(windows)]
        if matches!(event, WindowEvent::RedrawRequested) && crate::gpu_recovery::hold_frame(window)
        {
            return EventResult::PreventDefault;
        }
        // The card does not answer (rule 2034): a new size would wait for it without end.
        #[cfg(windows)]
        if matches!(event, WindowEvent::Resized(s) if s.width > 0 && s.height > 0)
            && crate::gpu_recovery::hold_resize(window)
        {
            return EventResult::PreventDefault;
        }
        // A phone's picture may have made wgpu refuse the window's new size (rule 1826).
        #[cfg(target_os = "macos")]
        crate::gpu_resize::before_frame();
        let with_ctl = |f: &mut dyn FnMut(&mut AppCtl)| {
            if let Some(rc) = ctl.upgrade()
                && let Ok(mut c) = rc.try_borrow_mut()
            {
                f(&mut c);
            }
        };
        let scale = f64::from(window.scale_factor()).max(0.01);
        match event {
            WindowEvent::RedrawRequested => {
                // The sidebar's slide (audit V3): while it runs, the next frame is asked for straight from
                // the OS window, not through Slint's frame timer, and each present paces it (the GPU path on
                // vsync, the software path on the compositor; measured 2026-10-20, an added wait for the next
                // refresh only doubled some gaps). The software renderer has no notifier, so its frame steps
                // the slide here (its start the first time, its place on the curve now); the GPU path's
                // BeforeRendering does, after the vsync wait.
                let mut more = false;
                with_ctl(&mut |c| {
                    more = if software.get() {
                        c.on_frame()
                    } else {
                        c.slide_running()
                    }
                });
                if more {
                    window.request_redraw();
                }
                // The software renderer's frames, for the e2e's series (a no-op unless it asked for them).
                crate::e2e_glue::on_redraw();
                EventResult::Propagate
            }
            WindowEvent::Occluded(hidden) => {
                // macOS (rule 1117): a miniaturise or its undo sends no resize, only this, so the marks'
                // pause is read again here (Windows has its resize to zero for it, and logs nothing new).
                if cfg!(target_os = "macos") {
                    // Said once per change: a window the system holds as hidden gets no frames (the Mac
                    // E2E's clear window, rule 1115).
                    log::info!("window occluded: {hidden}");
                    let minimised = is_minimised(window);
                    with_ctl(&mut |c| c.on_minimised(minimised));
                    with_ctl(&mut |c| c.on_occluded(*hidden));
                }
                EventResult::Propagate
            }
            WindowEvent::ModifiersChanged(m) => {
                mods.set(m.state());
                EventResult::Propagate
            }
            WindowEvent::CursorEntered { .. } => {
                // The pointer is back: a leave held back during a drag is no longer owed.
                leave_held.set(false);
                edge_timer.stop();
                edge.borrow_mut().set(false);
                EventResult::Propagate
            }
            WindowEvent::CursorLeft { .. } => {
                // A splitter drag (the panel's edge or the drawer's) keeps tracking under the OS capture, as every
                // native one does: the pointer past the window's edge is still the drag's, and the release settles
                // it (rule 219).
                if weak.upgrade().is_some_and(|a| splitting(&a)) {
                    leave_held.set(true);
                    return EventResult::PreventDefault;
                }
                pointer_left();
                EventResult::Propagate
            }
            WindowEvent::CursorMoved { position, .. } => {
                cursor.set((position.x, position.y));
                let (x, y) = ((position.x / scale) as f32, (position.y / scale) as f32);
                with_ctl(&mut |c| c.on_cursor(x, y));
                EventResult::Propagate
            }
            // Slint's TouchArea drops its grab on ANY button's release, so another button's press or
            // release mid-drag never reaches it: the drag would freeze.
            WindowEvent::MouseInput { button, .. }
                if !matches!(button, MouseButton::Left)
                    && weak.upgrade().is_some_and(|a| splitting(&a)) =>
            {
                EventResult::PreventDefault
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button,
                ..
            } => {
                if matches!(button, MouseButton::Left)
                    && let Some(a) = weak.upgrade()
                {
                    let (x, y) = (
                        (cursor.get().0 / scale) as f32,
                        (cursor.get().1 / scale) as f32,
                    );
                    let area = click_areas(&a).at(x, y);
                    clicks
                        .borrow_mut()
                        .press(x, y, area, ran_so_far(), Instant::now());
                }
                reapply.borrow_mut().user_acted();
                with_ctl(&mut |c| c.on_pointer_down());
                EventResult::Propagate
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                let (x, y) = (
                    (cursor.get().0 / scale) as f32,
                    (cursor.get().1 / scale) as f32,
                );
                let click = clicks.borrow_mut().release(x, y, Instant::now());
                if let Some(c) = click {
                    let clicks = clicks.clone();
                    slint::Timer::single_shot(crate::click_watch::SETTLE, move || {
                        let dead = clicks.borrow_mut().judge(c, ran_so_far(), Instant::now());
                        if let Some(d) = dead {
                            dead_click_crumb(&d);
                        }
                    });
                }
                // The left button up ends a splitter drag wherever the pointer is, before Slint sees it:
                // Slint drops its grab on any button's release, so this is the drag's one sure end.
                if let Some(a) = weak.upgrade() {
                    a.invoke_end_splitter();
                }
                // A leave held back during the drag is owed now, once Slint has the release.
                if leave_held.replace(false) {
                    let (weak, pointer_left) = (weak.clone(), pointer_left.clone());
                    slint::Timer::single_shot(Duration::ZERO, move || {
                        if let Some(a) = weak.upgrade() {
                            a.window()
                                .dispatch_event(slint::platform::WindowEvent::PointerExited);
                        }
                        pointer_left();
                    });
                }
                EventResult::Propagate
            }
            WindowEvent::DroppedFile(path) => {
                // File drags send no CursorMoved: read where the pointer is now.
                let at = real_cursor_phys()
                    .map(|(x, y)| {
                        let p = window.position();
                        (f64::from(x - p.x) / scale, f64::from(y - p.y) / scale)
                    })
                    .unwrap_or_else(|| (cursor.get().0 / scale, cursor.get().1 / scale));
                let path: PathBuf = path.clone();
                with_ctl(&mut |c| c.on_dropped_path(path.clone(), (at.0 as f32, at.1 as f32)));
                EventResult::Propagate
            }
            WindowEvent::Focused(on) => {
                if !e2e_drops_native_focus(cfg!(target_os = "macos"), crate::e2e::global().on()) {
                    handle_focus(&kp, *on);
                }
                EventResult::Propagate
            }
            WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
                // The software window reads 1.0 until its first resize at the monitor's scale (audit V6).
                crate::e2e_hook::set_hello_scale(window.scale_factor());
                let (maximised, fullscreen) = (window.is_maximized(), window.is_fullscreen());
                // The look controller keeps the UI and the frame in step; without one
                // the frame alone follows.
                if !LookCtl::with_current(|l| l.window_state(maximised, fullscreen, Instant::now()))
                    && let Ok(mut m) = window_frame.try_borrow_mut()
                    && let Some(m) = m.as_mut()
                {
                    m.on_window_state(maximised, fullscreen, Instant::now());
                }
                // A parked `--start-hidden` window's place is not the person's: it is never saved (rule 301).
                if !background_parked.get() {
                    let o = observe(window);
                    with_ctl(&mut |c| c.on_geometry(o));
                }
                EventResult::Propagate
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                // Hello reports the window's own scale, not the 1.0 read before the monitor's arrived.
                crate::e2e_hook::set_hello_scale(*scale_factor as f32);
                // The saved scale may differ from the monitor the window opened on: set the
                // saved logical size and physical position once more at the real scale.
                if let Some(init) = reapply.borrow_mut().take(Instant::now()) {
                    window.set_size(slint::LogicalSize::new(
                        init.logical_size.0 as f32,
                        init.logical_size.1 as f32,
                    ));
                    if let Some((x, y)) = saved_position(&init, e2e) {
                        window.set_position(slint::PhysicalPosition::new(x, y));
                    }
                }
                // The icon sizes follow the new monitor's DPI.
                let hwnd = window
                    .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
                        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
                        _ => None,
                    })
                    .flatten();
                crate::startup::apply_window_icon(hwnd);
                let o = observe(window);
                with_ctl(&mut |c| c.on_geometry(o));
                crate::scale_guard::follow(window, event);
                EventResult::Propagate
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => {
                reapply.borrow_mut().user_acted();
                let mut ev = key_event_from_parts(
                    event.state == ElementState::Pressed,
                    &event.physical_key,
                    &event.logical_key,
                    event.text.as_deref(),
                    mods.get(),
                );
                ev.repeat = event.repeat;
                handle_key(&kp, &ev)
            }
            // macOS: the page drawn in the panel has the keys: the input method's text being composed and chosen is
            // the page's (it shows the composition itself), never the shell's.
            WindowEvent::Ime(Ime::Preedit(text, cursor)) => {
                let mut taken = false;
                with_ctl(&mut |c| taken = c.page_ime(text, cursor.map(|c| c.1), false));
                if taken {
                    EventResult::PreventDefault
                } else {
                    EventResult::Propagate
                }
            }
            WindowEvent::Ime(Ime::Commit(s)) => {
                let mut taken = false;
                with_ctl(&mut |c| taken = c.page_ime(s, None, true));
                if taken {
                    return EventResult::PreventDefault;
                }
                if weak
                    .upgrade()
                    .is_some_and(|a| a.get_chrome_has_focus() || a.get_find_input_focused())
                {
                    return EventResult::Propagate;
                }
                ime_text(&kp, s)
            }
            WindowEvent::MouseWheel { delta, phase, .. } => {
                let shift = mods.get().shift_key();
                let mac = cfg!(target_os = "macos");
                let delta = match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        WheelDelta::Lines(shift_wheel_y(*x, *y, shift, mac))
                    }
                    MouseScrollDelta::PixelDelta(p) => {
                        WheelDelta::Pixels(shift_wheel_y(p.x, p.y, shift, mac))
                    }
                };
                let phase = wheel_phase(delta, *phase);
                let mut os = crate::keymap::app_key_os();
                // The wheel takes the tooltip away and keeps tips quiet until the pointer moves (rule 1773).
                kp.with_ctl(&mut |c| {
                    os = c.key_os();
                    c.tip_wheel();
                });
                let zoom = crate::keymap::zoom_wheel_held(os, mods.get());
                kp.wheel(delta, phase, cursor.get(), zoom, shift)
            }
            _ => EventResult::Propagate,
        }
    });
    kp_out
}

/// The vertical wheel delta, with Shift (rule 1710). AppKit turns Shift plus a plain mouse wheel
/// into a sideways scroll (y is 0, x carries the turn), so on macOS that x stands in for y; Windows
/// keeps the wheel vertical with Shift, and a sideways tilt there is never read.
fn shift_wheel_y<T: PartialEq + Default + Copy>(x: T, y: T, shift: bool, mac: bool) -> T {
    if mac && shift && y == T::default() {
        x
    } else {
        y
    }
}

/// A wheel event's gesture phase (rule 1129). On macOS it is read from the NSEvent AppKit is
/// dispatching, since winit's `TouchPhase` cannot tell momentum from a finger move; if that event is
/// not the scroll, winit's phase stands in. Off macOS every event is a plain wheel.
fn wheel_phase(delta: WheelDelta, winit_phase: TouchPhase) -> ScrollPhase {
    #[cfg(target_os = "macos")]
    if let Some(p) = flare_win::scroll_phase::current() {
        return p;
    }
    phase_from_winit(cfg!(target_os = "macos"), delta, winit_phase)
}

/// Pure: winit's phase as a [`ScrollPhase`], the fallback when the NSEvent is not at hand. Off macOS,
/// and for a line delta (a mouse wheel), it is `Wheel`, so the Windows path never changes.
fn phase_from_winit(mac: bool, delta: WheelDelta, winit_phase: TouchPhase) -> ScrollPhase {
    if !mac || matches!(delta, WheelDelta::Lines(_)) {
        return ScrollPhase::Wheel;
    }
    match winit_phase {
        TouchPhase::Started => ScrollPhase::Began,
        TouchPhase::Moved => ScrollPhase::Changed,
        TouchPhase::Ended | TouchPhase::Cancelled => ScrollPhase::Ended,
    }
}

/// The window's areas now, for the word a dead click carries.
fn click_areas(a: &AppWindow) -> Areas {
    Areas {
        overlay: a.get_overlay_open(),
        settings: a.get_front_kind() == 1,
        sidebar_w: a.get_sidebar_slot_visual(),
        panel: a.get_panel_shown(),
        drawer: a.get_drawer_shown(),
        drawer_top: a.get_drawer_top(),
        grid: (a.get_grid_left(), a.get_grid_top()),
        grid_right: a.get_grid_right(),
    }
}

fn ran_so_far() -> Ran {
    Ran {
        acts: crate::diag_ctl::acts(),
        losses: crate::diag_ctl::losses().0,
    }
}

/// The `click-dead` crumb (rule 2046): fixed words and numbers only.
fn dead_click_crumb(d: &Dead) {
    use crate::diag_ctl::txt;
    let mut f = vec![
        ("area", txt(d.click.area)),
        ("x", (d.click.x.round() as i64).into()),
        ("y", (d.click.y.round() as i64).into()),
        ("n", d.n.into()),
    ];
    if d.busy {
        f.push(("lost", txt(crate::diag_ctl::losses().1)));
    }
    crate::diag_ctl::crumb("click-dead", &f);
}

#[cfg(test)]
mod tests {
    use super::*;

    // Rule 1129: off macOS, and for a mouse wheel, the phase is always a plain wheel.
    #[test]
    fn winits_phase_is_a_plain_wheel_off_the_mac_and_for_a_mouse() {
        for p in [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended] {
            assert_eq!(
                phase_from_winit(false, WheelDelta::Pixels(10.0), p),
                ScrollPhase::Wheel
            );
            assert_eq!(
                phase_from_winit(true, WheelDelta::Lines(1.0), p),
                ScrollPhase::Wheel
            );
        }
        assert_eq!(
            phase_from_winit(true, WheelDelta::Pixels(1.0), TouchPhase::Started),
            ScrollPhase::Began
        );
        assert_eq!(
            phase_from_winit(true, WheelDelta::Pixels(1.0), TouchPhase::Moved),
            ScrollPhase::Changed
        );
    }

    // Rule 1117: the system's answer wins; without one Slint's state stands.
    #[test]
    fn the_systems_minimised_answer_wins_over_slints() {
        assert!(minimised_from(false, Some(true)));
        assert!(!minimised_from(true, Some(false)));
        assert!(minimised_from(true, None));
        assert!(!minimised_from(false, None));
    }

    // Rule 1113: only a Mac --e2e run drops winit's focus events; the real app and Windows keep them.
    #[test]
    fn only_a_mac_e2e_run_drops_the_native_focus() {
        assert!(e2e_drops_native_focus(true, true));
        assert!(!e2e_drops_native_focus(true, false));
        assert!(!e2e_drops_native_focus(false, true));
        assert!(!e2e_drops_native_focus(false, false));
    }

    #[test]
    fn a_session_end_flushes_the_panels_file_too() {
        // Rule 36: a panel change still inside its debounce must be on the disk at logoff.
        let dir = tempfile::tempdir().unwrap();
        let long = Duration::from_secs(60);
        let tabs = TabsStore::new(dir.path().join("tabs.json"), long);
        let window = WindowStateStore::new(dir.path().join("window.json"), long);
        let prefs = PrefStore::memory();
        let file = dir.path().join("panels.json");
        let panels = Arc::new(flare_surfaces::store::PanelStore::new(&file, long));
        panels.save(&[flare_surfaces::store::SavedTabPanel {
            home: Default::default(),
            cwd: "C:/a".into(),
            panel: flare_surfaces::state::TabPanel::new(
                flare_surfaces::PanelKind::Text,
                "C:/a/n.txt",
            ),
        }]);
        assert!(!file.exists(), "inside the debounce nothing is written yet");
        let plugins = flare_mods::storage::Storage::new(dir.path().join("plugins-storage"));
        flush_stores(&tabs, &window, &prefs, &panels, &plugins);
        assert!(file.exists());
    }

    #[test]
    fn a_session_end_flushes_a_plugin_storage_set_that_waits_for_its_spacing() {
        // Rule 1328: a plugin's storage.set that waits out its write spacing must be on the disk at quit and logoff.
        let dir = tempfile::tempdir().unwrap();
        let long = Duration::from_secs(60);
        let tabs = TabsStore::new(dir.path().join("tabs.json"), long);
        let window = WindowStateStore::new(dir.path().join("window.json"), long);
        let prefs = PrefStore::memory();
        let panels = flare_surfaces::store::PanelStore::new(dir.path().join("panels.json"), long);
        let plugins = flare_mods::storage::Storage::new(dir.path().join("plugins-storage"))
            .with_write_every(long);
        // The first set is written at once; the next waits out the spacing.
        plugins
            .set("todo", Some("n"), serde_json::json!(1))
            .unwrap();
        let stored = plugins.file_of("todo");
        let read = || std::fs::read_to_string(&stored).unwrap_or_default();
        let t = std::time::Instant::now();
        while read() != r#"{"n":1}"# {
            assert!(
                t.elapsed() < Duration::from_secs(5),
                "the first write never landed"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        plugins
            .set("todo", Some("n"), serde_json::json!(2))
            .unwrap();
        flush_stores(&tabs, &window, &prefs, &panels, &plugins);
        assert_eq!(read(), r#"{"n":2}"#);
    }

    #[test]
    fn the_e2e_window_is_parked_when_its_handle_appears_not_before() {
        // No handle yet (the first looks after show()): wait, until the budget is spent.
        assert_eq!(poll_handle(0, 3, None), HandlePoll::Wait);
        assert_eq!(poll_handle(1, 3, None), HandlePoll::Wait);
        assert_eq!(poll_handle(2, 3, None), HandlePoll::GiveUp);
        // The handle shows up on any look: that look parks it.
        assert_eq!(poll_handle(0, 3, Some(77)), HandlePoll::Found(77));
        assert_eq!(poll_handle(2, 3, Some(77)), HandlePoll::Found(77));
        // The wait is long enough for a slow start and short enough to give up.
        assert!(E2E_HANDLE_POLL_MS * u64::from(E2E_HANDLE_POLLS) >= 5_000);
    }

    #[test]
    fn the_e2e_window_is_placed_off_screen_before_its_first_show() {
        assert_eq!(e2e_first_position(true), Some((-32000, -32000)));
        assert_eq!(e2e_first_position(false), None);
        let src = include_str!("window.rs").replace("\r\n", "\n");
        // `parked` is `--e2e` or `--start-hidden` (rule 301): the same spot for both.
        let set = src.find("e2e_first_position(parked)").expect("used");
        let show = src
            .find("    app.show()?;\n    // The watchdog")
            .expect("show");
        assert!(set < show, "the position is set before show()");
    }

    fn h(cwd: &str) -> Handoff {
        Handoff {
            cwd: cwd.to_string(),
            args: vec![],
        }
    }

    #[test]
    fn a_handoff_before_the_controller_waits_and_arrives_in_order() {
        let sink = HandoffSink::default();
        sink.deliver(h("C:\\one"));
        sink.deliver(h("C:\\two"));
        let got: Arc<Mutex<Vec<String>>> = Arc::default();
        let post: Post = {
            let got = Arc::clone(&got);
            Arc::new(move |m| {
                if let UiMsg::Handoff(x) = m {
                    got.lock().unwrap().push(x.cwd);
                }
            })
        };
        assert!(got.lock().unwrap().is_empty());
        sink.attach(post);
        sink.deliver(h("C:\\three"));
        assert_eq!(*got.lock().unwrap(), ["C:\\one", "C:\\two", "C:\\three"]);
    }

    #[test]
    fn an_e2e_run_never_applies_a_saved_position() {
        let init = InitialWindow {
            pos: Some((120, 80)),
            logical_size: (900, 600),
            maximise: false,
        };
        assert_eq!(saved_position(&init, false), Some((120, 80)));
        assert_eq!(saved_position(&init, true), None);
    }

    /// A wheel scroll makes no output, so nothing else wakes the GPU path: the shared wheel asks for
    /// the redraw itself when the view moved (M10 Task 70, B5 counted no GPU frame at all before
    /// this). The winit arm and the e2e wheel both go through that one function (audit 2026-10-20).
    /// Rule 1710: Shift reaches the terminal's wheel from the real arm, Ctrl still zooms first, and
    /// on macOS a Shift+wheel's sideways delta (AppKit's swap) is read as the vertical turn.
    #[test]
    fn shift_reaches_the_terminal_wheel_and_a_mac_shift_wheel_is_vertical() {
        assert_eq!(shift_wheel_y(0.0f32, 2.0, true, false), 2.0);
        assert_eq!(shift_wheel_y(3.0f32, 0.0, true, false), 0.0, "Windows tilt");
        assert_eq!(shift_wheel_y(3.0f64, 0.0, true, true), 3.0, "AppKit's swap");
        assert_eq!(shift_wheel_y(-1.5f64, 0.0, true, true), -1.5);
        assert_eq!(shift_wheel_y(3.0f64, 0.0, false, true), 0.0, "no Shift");
        assert_eq!(shift_wheel_y(3.0f32, 1.0, true, true), 1.0, "a real y wins");
        let src = include_str!("window.rs").replace("\r\n", "\n");
        let arm = &src[src
            .find("WindowEvent::MouseWheel {")
            .expect("the wheel arm")..];
        let arm = &arm[..arm.find("_ => EventResult::Propagate").expect("end")];
        assert!(arm.contains("let shift = mods.get().shift_key();"));
        assert!(arm.contains("kp.wheel(delta, phase, cursor.get(), zoom, shift)"));
        let from = src.find("pub(crate) fn wheel(").expect("the shared wheel");
        let body = &src[from..from + src[from..].find("\n    }\n").expect("end")];
        let zoom = body.find("if ctrl {").expect("Ctrl zooms");
        let term = body
            .find("handle.wheel(n, col, row, shift)")
            .expect("Shift is passed");
        assert!(zoom < term, "Ctrl+Shift+wheel still zooms");
    }

    /// Slint does not know about Ctrl while the terminal has the keys, so every turn says whether it zooms the picture,
    /// also with no shell in front, and before anything can end the turn.
    #[test]
    fn every_wheel_turn_says_first_whether_it_zooms_the_picture() {
        let src = include_str!("window.rs").replace("\r\n", "\n");
        let from = src.find("pub(crate) fn wheel(").expect("the shared wheel");
        let body = &src[from..from + src[from..].find("\n    }\n").expect("end")];
        let said = body
            .find("app.set_wheel_zoom(ctrl && picture_at(")
            .expect("the turn says it");
        let front = body.find("self.front.borrow()").expect("the front shell");
        assert!(said < front, "said before the first way out");
        assert_eq!(
            body[..said].matches("return ").count(),
            1,
            "only a window that is gone ends the turn before"
        );
    }

    #[test]
    fn a_wheel_that_moves_the_view_asks_for_a_redraw() {
        let src = include_str!("window.rs").replace("\r\n", "\n");
        let from = src.find("pub(crate) fn wheel(").expect("the shared wheel");
        let body = &src[from..from + src[from..].find("\n    }\n").expect("end")];
        let call = body
            .find("WheelStep::Notches(n) => handle.wheel(n, col, row, shift),")
            .expect("the wheel's answer is used");
        assert!(
            body[call..].contains("WheelStep::Lines(n) => handle.wheel_lines(n, col, row, shift),"),
            "a Mac trackpad's lines are used too (rule 1129)"
        );
        assert!(body[call..].contains("if moved {"), "the answer decides");
        assert!(
            body[call..].contains("app.window().request_redraw();"),
            "the wheel asks for a redraw"
        );
        let arm = &src[src
            .find("WindowEvent::MouseWheel {")
            .expect("the filter has a wheel arm")..];
        let arm = &arm[..arm.find("_ => EventResult::Propagate").expect("end")];
        assert!(
            arm.contains("kp.wheel("),
            "the real arm uses the shared wheel"
        );
        let glue = include_str!("e2e_glue.rs").replace("\r\n", "\n");
        let from = glue.find("fn term_wheel(").expect("the e2e wheel");
        let body = &glue[from..from + glue[from..].find("\n    }\n").expect("end")];
        assert!(
            body.contains(".wheel(") && !body.contains("handle.wheel("),
            "the e2e wheel uses the shared wheel, not its own copy"
        );
    }

    /// Issue #70, part 2: a menu or a field takes the keyboard without a new grid, so every path that reads the caret's
    /// shape for a frame tells the terminal's UI Automation element too, and a Mac's that the second shell is out of sight.
    #[test]
    fn every_frame_path_tells_the_accessibility_element_who_has_the_keys() {
        let src = include_str!("window.rs").replace("\r\n", "\n");
        let code = src.split("#[cfg(test)]\nmod tests {").next().expect("code");
        let squash = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        for path in [
            "let render_now = {",
            "RenderingState::BeforeRendering => {",
            "frame_timer.start(",
            "let hook: Rc<dyn Fn()> = {",
        ] {
            let body = &code[code.find(path).unwrap_or_else(|| panic!("no {path}"))..];
            let (_, after) = body
                .split_once("sync_caret_shape(&app, &host);")
                .expect("the caret's shape is read");
            assert!(
                squash(after).starts_with(
                    "#[cfg(windows)] crate::uia_glue::keys(&app, &front); \
                     #[cfg(target_os = \"macos\")] ax_out_of_sight(&app);"
                ),
                "{path} does not tell the element"
            );
        }
        assert_eq!(
            code.matches("sync_caret_shape(&app, &host);").count(),
            4,
            "a new frame path belongs in the list above"
        );
    }

    /// The second shell's grid is painted on every path the tab's is, also when only the second shell printed, and lets
    /// go of a lost GPU device with it.
    #[test]
    fn every_frame_path_paints_the_second_shells_drawer() {
        let src = include_str!("window.rs").replace("\r\n", "\n");
        let block = |from: &str, to: &str| {
            let at = src.find(from).unwrap_or_else(|| panic!("no {from}"));
            let end = src[at..].find(to).unwrap_or_else(|| panic!("no {to}"));
            &src[at..at + end]
        };
        let draw = "drawer_paint.draw(&app)";
        assert!(block("let render_now = {", "let notifier_result = {").contains(draw));
        let frame = block(
            "RenderingState::BeforeRendering => {",
            "RenderingState::AfterRendering => {",
        );
        assert!(
            frame.contains(&format!("if {draw} {{")),
            "it asks for a frame"
        );
        for (from, to) in [
            ("frame_timer.start(", "let hook: Rc<dyn Fn()> = {"),
            ("let hook: Rc<dyn Fn()> = {", "SOFTWARE_PAINT.with("),
        ] {
            let body = block(from, to);
            assert!(body.contains("drawer_paint.is_due("), "{from}");
            assert!(body.contains(draw), "{from}");
        }
        let teardown = block(
            "RenderingState::RenderingTeardown => {",
            "if let Err(e) = notifier_result",
        );
        assert!(teardown.contains("drawer_paint.detach();"));
        assert!(teardown.contains("app.set_drawer_image(slint::Image::default());"));
    }

    #[test]
    fn the_winit_filter_calls_handle_key_and_nothing_else() {
        let src = include_str!("window.rs");
        let from = src
            .find("WindowEvent::KeyboardInput {")
            .expect("the filter has a keyboard arm");
        let rest = &src[from..];
        let to = rest.find("WindowEvent::Ime(").expect("the Ime arm follows");
        let arm = &rest[..to];
        for needed in [
            "user_acted",
            "key_event_from_parts",
            "ev.repeat = event.repeat",
            "handle_key",
        ] {
            assert!(arm.contains(needed), "the arm lacks {needed}");
        }
        for banned in [".on_key(", ".on_key_up(", ".send_key(", "consumed"] {
            assert!(!arm.contains(banned), "the arm still has {banned}");
        }
    }

    /// Open in Flare (macOS, rule 1061) feeds the hand-off sink, and is installed before the loop runs, so the open
    /// request of the launch itself is not missed.
    #[test]
    fn open_in_flare_feeds_the_hand_off_sink_before_the_loop_runs() {
        let src = include_str!("window.rs");
        let install = src
            .find("flare_win::open_in::install(Rc::new(move |h| sink.deliver(h)))")
            .expect("Open in Flare delivers to the sink");
        let attach = src
            .find("inst.sink.attach(Arc::clone(&post));")
            .expect("the sink attaches");
        let run = src
            .find("let result = crate::gpu_recovery::run(&app);")
            .expect("the loop");
        assert!(attach < install && install < run);
    }

    #[test]
    fn the_saved_bounds_are_reapplied_only_at_startup() {
        let t0 = Instant::now();
        let mut r = Reapply::new(Some(5), t0);
        // A user action ends the startup window: a later monitor move must not snap back.
        r.user_acted();
        assert_eq!(r.take(t0), None);
        let mut r = Reapply::new(Some(5), t0);
        assert_eq!(r.take(t0 + REAPPLY_WINDOW + Duration::from_millis(1)), None);
        let mut r = Reapply::new(Some(5), t0);
        assert_eq!(r.take(t0 + Duration::from_millis(100)), Some(5));
        assert_eq!(r.take(t0 + Duration::from_millis(200)), None);
    }
    use flare_win::window_state::parse_window_state;

    const NO_AREAS: &[Area] = &[];

    #[test]
    fn overlay_names_the_fallback() {
        let text = overlay_text(
            RendererChoice::Software,
            Some("no adapter"),
            GridPainter::Cpu,
            "no frames",
            "WS 1.0 MB, private 2.0 MB",
        );
        assert!(text.starts_with("renderer: software (fallback: no adapter)\n"));
        assert!(text.contains("grid: cpu"));
        assert!(text.contains("frame: no frames"));
    }

    #[test]
    fn once_fires_a_single_time() {
        let mut once = Once::default();
        assert!(once.fire());
        assert!(!once.fire());
        assert!(!once.fire());
    }

    #[test]
    fn repaint_follows_dirty() {
        assert!(repaint_due(true));
        assert!(!repaint_due(false));
    }

    #[test]
    fn software_output_after_a_quiet_frame_is_painted_at_once() {
        assert!(paint_on_wake(Duration::from_millis(16), true));
        assert!(paint_on_wake(Duration::from_secs(5), true));
        assert!(!paint_on_wake(Duration::from_millis(15), true));
        assert!(!paint_on_wake(Duration::ZERO, true));
        assert!(!paint_on_wake(Duration::from_secs(5), false), "clean grid");
    }

    /// The moment (ms) output that arrives at `wake_at` is painted on the software path: at once when
    /// the last paint is a frame old, else at the poll timer's next tick (ticks at every multiple of
    /// 16 ms; a tick paints only a dirty grid, and `last_paint` is when the grid was last painted).
    fn painted_at(wake_at: u64, last_paint: u64) -> u64 {
        let frame = FRAME_POLL.as_millis() as u64;
        if paint_on_wake(Duration::from_millis(wake_at - last_paint), true) {
            wake_at
        } else {
            wake_at.div_ceil(frame) * frame
        }
    }

    #[test]
    fn software_output_is_painted_by_the_next_timer_tick() {
        // However the wake-up falls against the timer, output waits at most one frame: never the wake
        // and then a second 16 ms wait for the timer (the old path waited for the tick alone, and a
        // wake that landed just after a tick waited almost 16 ms for nothing else to happen).
        for last in [0u64, 7, 16, 100] {
            for wake in last..last + 200 {
                let wait = painted_at(wake, last) - wake;
                assert!(
                    wait < 16,
                    "wake at {wake}, last paint {last}: waited {wait} ms"
                );
            }
        }
        // A wake a frame after the last paint is painted in the same tick of the event loop.
        assert_eq!(painted_at(116, 100), 116);
        // One inside the frame waits for the tick, which is the soonest the pacing allows.
        assert_eq!(painted_at(105, 100), 112);
    }

    #[test]
    fn output_wakes_a_redraw_and_coalesces() {
        let gate = WakeGate::default();
        assert!(gate.try_queue(), "the first wake-up is queued");
        for _ in 0..1000 {
            assert!(!gate.try_queue(), "a wake-up is already on its way");
        }
        gate.delivered();
        assert!(
            gate.try_queue(),
            "after delivery the next output queues a new one"
        );
    }

    #[test]
    fn overlay_names_gpu() {
        let text = overlay_text(RendererChoice::Gpu, None, GridPainter::Gpu, "x", "y");
        assert!(text.starts_with("renderer: GPU (femtovg-wgpu)\ngrid: wgpu\n"));
    }

    #[test]
    fn the_initial_window_uses_the_saved_state() {
        let state = WindowState {
            width: 1400,
            height: 900,
            x: Some(100),
            y: Some(51),
            maximised: true,
            scale: 1.5,
        };
        let init = initial_window(&state, NO_AREAS);
        assert_eq!(init.pos, Some((100, 51)));
        assert_eq!(init.logical_size, (1400, 900));
        assert!(init.maximise);
    }

    #[test]
    fn the_initial_window_is_never_below_the_minimum() {
        let areas = [Area {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        }];
        let state = parse_window_state(
            r#"{"width":10,"height":10,"x":0,"y":0,"maximised":false}"#,
            &areas,
        );
        assert_eq!(initial_window(&state, &areas).logical_size, (560, 400));
        // A state that did not come through the parser is held to the floor as well.
        let raw = WindowState {
            width: 10,
            height: 10,
            x: None,
            y: None,
            maximised: false,
            scale: 1.0,
        };
        assert_eq!(initial_window(&raw, NO_AREAS).logical_size, (560, 400));
    }

    #[test]
    fn a_position_off_every_monitor_is_dropped() {
        let areas = [Area {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        }];
        let state = WindowState {
            width: 800,
            height: 600,
            x: Some(5000),
            y: Some(5000),
            maximised: false,
            scale: 1.0,
        };
        assert_eq!(initial_window(&state, &areas).pos, None);
    }

    #[cfg(windows)]
    #[test]
    fn e2e_style_is_no_activate_tool_window_and_not_app_window() {
        let style = e2e_ex_style(WS_EX_APPWINDOW);
        assert_ne!(style & WS_EX_NOACTIVATE, 0);
        assert_ne!(style & WS_EX_TOOLWINDOW, 0);
        assert_eq!(style & WS_EX_APPWINDOW, 0);
    }

    /// Rule 301: `--start-hidden` is born parked by the e2e's own park, and its first raise gives back a window that may
    /// take the focus and has a taskbar button.
    #[cfg(windows)]
    #[test]
    fn a_background_start_is_parked_like_the_e2e_and_its_raise_undoes_the_style() {
        assert!(parked_start(false, true) && parked_start(true, false));
        assert!(!parked_start(false, false));
        assert_eq!(
            e2e_first_position(parked_start(false, true)),
            Some((-32000, -32000))
        );
        let parked = e2e_ex_style(WS_EX_APPWINDOW);
        let raised = background_raised_style(parked);
        assert_eq!(raised & WS_EX_NOACTIVATE, 0);
        assert_eq!(raised & WS_EX_TOOLWINDOW, 0);
        assert_ne!(raised & WS_EX_APPWINDOW, 0);
        // The window's other style bits are kept.
        assert_eq!(background_raised_style(parked | 0x10) & 0x10, 0x10);
    }

    /// Rule 302: on a Mac a `--start-hidden` run is held clear and off-screen-able from its first window, like the
    /// e2e's, and its first raise lets go of the whole Mac park (the Mac code itself runs in macOS CI only).
    #[test]
    fn a_background_start_on_a_mac_is_born_clear_and_its_raise_undoes_the_mac_park() {
        let main = include_str!("main.rs").replace("\r\n", "\n");
        let from = main
            .find("if window::parked_start(args.e2e, args.start_hidden) {")
            .expect("main holds the Mac park for every parked start, not for --e2e alone");
        let to = main[from..].find("\n    }\n").expect("the block ends") + from;
        let block = &main[from..to];
        assert!(block.contains("flare_win::window_park::keep_windows_off_screen();"));
        assert!(block.contains("flare_win::window_park::hold_off_app_nap();"));
        assert!(main[..from].ends_with("#[cfg(target_os = \"macos\")]\n    "));

        let win = include_str!("window.rs").replace("\r\n", "\n");
        let from = win
            .find("fn unpark_background(")
            .expect("unpark_background exists");
        let to = win[from..].find("\n}\n").expect("it ends") + from;
        assert!(
            win[from..to].contains("flare_win::window_park::unpark("),
            "the first raise lets go of the Mac park"
        );

        let mac = include_str!("../../flare-win/src/macos/window_park.rs").replace("\r\n", "\n");
        let from = mac.find("pub fn unpark(").expect("the Mac park can let go");
        let to = mac[from..].find("\n}\n").expect("it ends") + from;
        let unpark = &mac[from..to];
        for undo in [
            "HELD.store(false",
            "NSApplicationActivationPolicy::Regular",
            "setAlphaValue(1.0)",
            "setIgnoresMouseEvents(false)",
            "setHasShadow(true)",
        ] {
            assert!(unpark.contains(undo), "unpark does `{undo}`");
        }
    }

    #[test]
    fn outcomes_map_to_filter_actions() {
        assert_eq!(
            key_outcome_to_filter(KeyOutcome::Consumed),
            (FilterAction::PreventDefault, false)
        );
        assert_eq!(
            key_outcome_to_filter(KeyOutcome::Pty),
            (FilterAction::PreventDefault, true)
        );
        assert_eq!(
            key_outcome_to_filter(KeyOutcome::Slint),
            (FilterAction::Propagate, false)
        );
    }
}
