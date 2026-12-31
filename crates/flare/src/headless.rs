//! `--screenshot` and `--bench-frames`: the window is drawn by Slint's software renderer into a
//! buffer, and no OS window is ever created or shown.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use flare_agent::kinds::{AgentKind, DetectedAgent};
use flare_render::cpu::RgbaImage;
use flare_render::gpu::headless_device;
use flare_render::grid::Grid;
use flare_render::raster::{DEFAULT_FAMILIES, Rasterizer};
use flare_settings::kv::PrefStore;
use flare_settings::look::{AgentIndicator, LookStore};
use flare_settings::new_tab::set_new_tab_folder;
use flare_settings::quick_view::set_quickview_on;
use flare_settings::recent_roots::{remember_root, toggle_pin};
use flare_settings::sidebar::{SidebarMode, set_sidebar_mode_stored};
use flare_tabs::restore::{SavedTab, SavedTabs, SessionLookup, tabs_json};
use flare_tabs::tabs_store::TabsStore;
use flare_term::emulator::TermEvent;
use flare_term::fake::{FakeShells, FakeSpawner};
use flare_term::handle::{StartOptions, TermHandle};
use flare_term::pty::PortableSpawner;
use flare_term::session::{RealShells, SessionManager, SessionOptions};
use flare_theme::edges::DEFAULT_WINDOW_EDGES;
use flare_theme::fonts::{base_font_px, font_families, font_id_or_default, font_pct_from};
use flare_theme::look::{AppliedLook, ColourOverrides, LookInput, apply_look};
use flare_win::taskbar::{badge_px, compose_disc, text_mask};
use flare_win::window_state::WindowStateStore;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, Image, LogicalPosition, Model, PhysicalSize, SharedString};

use crate::appctl::{AppCtl, Deps, Post, TermPorts, UiMsg};
use crate::chrome_apply::{apply_chrome, apply_to_host};
use crate::config::{Args, LookOverrides, RendererChoice, SettingsOpen};
use crate::drawer_paint::DrawerPaint;
use crate::e2e_probes::vertical;
use crate::host::{GridHost, GridPainter, GridSource, SampleSource};
use crate::live::{Live, LiveSource, shutdown};
use crate::memory::process_memory;
use crate::sessions_scene;
use crate::settings_ctl::SettingsCtl;
use crate::settings_scene;
use crate::shell_drawer::{DrawerParts, DrawerView, drawer_options};
use crate::tab_host::TabHost;
use crate::term_ui::{DecorInputs, PointerIn};
use crate::update_ctl::{PostEvents, UpdateCtl, UpdateDeps, UpdateMsg};
use crate::window::sync_caret_shape;
use crate::{AppWindow, MarkMotion, SetKind, SettingsBridge};
use flare_settings::pages::DEFAULT_PAGE;
use flare_settings::window_colours::{ACCENT, BACKGROUND, SECONDARY, SURFACE};
use flare_term::keys::KeyEvent;

/// The line the live tab types; its echo and its output both show it on screen.
const ECHO_MARK: &str = "flare-m2-ok";
/// How long the live tab may take to show its output before the run fails.
const ECHO_WAIT: Duration = Duration::from_secs(15);

/// Hands Slint the one software window, so nothing is created on the desktop.
struct HeadlessPlatform(Rc<MinimalSoftwareWindow>);

impl Platform for HeadlessPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

/// Runs the headless tools. Errors starting with "GPU unavailable" mean exit code 2.
pub fn run(args: Args, start: Instant) -> Result<(), String> {
    headless(args, start, false)
}

/// `--live-screenshot`: the same headless window, but the grid is a live shell that is sent
/// `echo flare-m2-ok` and drawn once the output shows. The shell is shut down on every path.
pub fn run_live(args: Args, start: Instant) -> Result<(), String> {
    headless(args, start, true)
}

fn headless(args: Args, start: Instant, live_mode: bool) -> Result<(), String> {
    let (win, host) = headless_before_window(&args)?;
    // The window is made in this small frame, with nothing big under it: see `window::run_window`.
    let app = AppWindow::new().map_err(|e| format!("cannot create the window: {e}"))?;
    headless_with(args, start, live_mode, win, host, app)
}

/// The software window handed to Slint and the grid host (boxed, so `headless`'s frame stays small).
#[inline(never)]
fn headless_before_window(
    args: &Args,
) -> Result<(Rc<MinimalSoftwareWindow>, Box<GridHost>), String> {
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(HeadlessPlatform(win.clone())))
        .map_err(|e| format!("cannot set the headless platform: {e}"))?;
    crate::ui_font::register();

    let glyphs = Box::new(Rasterizer::new(DEFAULT_FAMILIES, 1.0));
    let host = match args.renderer {
        RendererChoice::Software => GridHost::new(glyphs, GridPainter::Cpu),
        RendererChoice::Gpu => {
            let (device, queue, info) =
                headless_device().map_err(|e| format!("GPU unavailable: {e}"))?;
            log::info!("headless adapter: {} ({:?})", info.name, info.backend);
            let mut host = GridHost::new(glyphs, GridPainter::Gpu);
            host.attach_gpu(&device, &queue);
            host
        }
    };
    Ok((win, Box::new(host)))
}

/// The rest of the headless run around its new window: the first frame, the screenshot and the benchmark.
#[inline(never)]
fn headless_with(
    args: Args,
    start: Instant,
    live_mode: bool,
    win: Rc<MinimalSoftwareWindow>,
    host: Box<GridHost>,
    app: AppWindow,
) -> Result<(), String> {
    let mut host = *host;
    let scale = args.scale;
    let width = (args.size.0 as f32 * scale).round() as u32;
    let height = (args.size.1 as f32 * scale).round() as u32;
    win.dispatch_event(WindowEvent::ScaleFactorChanged {
        scale_factor: scale,
    });
    win.set_size(PhysicalSize::new(width, height));
    app.show()
        .map_err(|e| format!("cannot show the window: {e}"))?;
    host.resize(
        app.get_grid_phys_width().max(0) as u32,
        app.get_grid_phys_height().max(0) as u32,
        app.get_scale(),
    );

    let frame = |host: &mut GridHost| -> Result<Vec<u8>, String> {
        let grid = host
            .render_rgba()
            .ok_or_else(|| format!("the grid has no area at {width}x{height}"))?;
        let buffer = flare_soft_frame::rgba8_buffer(&grid.data, grid.width, grid.height);
        app.set_grid_image(Image::from_rgba8(buffer));
        win.request_redraw();
        let mut pixels = flare_soft_frame::blank((width * height) as usize);
        flare_soft_frame::draw(&win, &mut pixels, width as usize);
        Ok(straight_rgba(&pixels))
    };

    // The shell starts only now, after every fallible window step, so no error leaves one behind.
    let live: Option<Live> = live_mode.then(|| start_shell_tab(args.live_shell.as_deref()));
    let first = match &live {
        Some(live) => {
            host.set_source(Box::new(LiveSource::new(Arc::clone(&live.handle))));
            let shown = drive_live(live, &mut host, &frame);
            shutdown(live);
            shown?
        }
        None => frame(&mut host)?,
    };
    let startup_ms = start.elapsed().as_secs_f64() * 1000.0;

    let output = if live_mode {
        args.live_screenshot.as_ref()
    } else {
        args.screenshot.as_ref()
    };
    if let Some(path) = output {
        write_png(path, width, height, &first)?;
        println!("screenshot: {}", path.display());
    }

    if let Some(frames) = args.bench_frames {
        for _ in 0..frames {
            // Each frame is laid out, painted and (on the GPU) read back.
            host.render_rgba()
                .ok_or_else(|| "the grid has no area to benchmark".to_string())?;
        }
        println!("frames: {}", host.stats.summary());
        let memory = process_memory().map_or_else(|| "unavailable".to_string(), |m| m.summary());
        println!("memory: {memory}");
        println!("startup: {startup_ms:.0} ms to the first rendered grid");
    }
    Ok(())
}

/// Starts one tab in the temp folder with the given shell (the saved or default one when None).
/// No waker: nothing waits on an event loop here, the poll in `drive_live` reads the grid.
fn start_shell_tab(shell_id: Option<&str>) -> Live {
    let mgr = SessionManager::new(
        Arc::new(PortableSpawner),
        Arc::new(RealShells),
        SessionOptions::default(),
    );
    let handle = TermHandle::new("live-screenshot", Arc::clone(&mgr), 80, 24);
    handle.start(StartOptions {
        root: std::env::temp_dir().to_string_lossy().into_owned(),
        shell_id: shell_id.map(str::to_string),
        resume: None,
        fork: false,
        first: None,
        plugin: None,
        remote: None,
    });
    Live { mgr, handle }
}

/// Waits until the typed line shows twice (the echo and the output), re-rendering every 50 ms,
/// and returns that frame. Errors when the shell fails to start or the wait runs out.
fn drive_live(
    live: &Live,
    host: &mut GridHost,
    frame: &dyn Fn(&mut GridHost) -> Result<Vec<u8>, String>,
) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + ECHO_WAIT;
    let mut started = false;
    let mut typed = false;
    loop {
        for event in live.handle.drain_events() {
            match event {
                TermEvent::Started => started = true,
                TermEvent::StartFailed => return Err("the live shell did not start".to_string()),
                _ => {}
            }
        }
        if started && !typed {
            live.handle.send_text(&format!("echo {ECHO_MARK}\r"));
            typed = true;
        }
        let pixels = frame(host)?;
        if typed && marked_rows(&live.handle.snapshot()) >= 2 {
            return Ok(pixels);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "the live shell did not show {ECHO_MARK} within {} s",
                ECHO_WAIT.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(50)); // sync-ok: headless scene tooling, not the live window
    }
}

/// How many screen rows hold the echo mark.
fn marked_rows(grid: &Grid) -> usize {
    (0..grid.rows())
        .filter(|&row| {
            let text: String = (0..grid.cols()).map(|col| grid.cell(col, row).ch).collect();
            text.contains(ECHO_MARK)
        })
        .count()
}

/// A premultiplied software frame as straight RGBA bytes (flare-soft-frame, optimised in the test profile).
pub(crate) fn straight_rgba(pixels: &[PremultipliedRgbaColor]) -> Vec<u8> {
    flare_soft_frame::unpremultiply(pixels)
}

fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let file = std::fs::File::create(path) // sync-ok: headless scene tooling, not the live window
        .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    writer
        .write_image_data(rgba)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

// ---- --scene: the window in one fixed state ----------------------------------------------------

/// The scenes `--scene` takes, in the order the screenshot plan lists them.
pub const SCENES: [&str; 91] = [
    "sidebar-open",
    "sidebar-find",
    "sidebar-collapsed",
    "start",
    "start-fall",
    "start-yellow",
    "start-empty",
    "start-long",
    "menu-places",
    "menu-tab",
    // The sidebar's menus, a name typed in place and the groups by computer (2026-12-26).
    "menu-tab-copy",
    "menu-tab-session",
    "menu-cloud",
    "menu-cloud-offline",
    "menu-empty",
    "menu-space",
    "tab-rename",
    "sidebar-groups",
    "sidebar-groups-folded",
    "dialog-close",
    "tip",
    "term-selection",
    "term-selection-wide",
    "term-find",
    "term-find-none",
    "term-find-many",
    "term-find-empty",
    "term-links",
    "term-menu-plain",
    "term-menu-selection",
    "term-menu-link",
    "term-menu-path",
    "term-copied",
    "term-drawer",
    "marks-ring",
    "marks-bar-flow",
    "marks-sidebar",
    "marks-sidebar-bar",
    "marks-tip",
    "marks-skeleton",
    "marks-close",
    "badge",
    // Claude's plan in the side panel, one step taken away (issue #498).
    "plan",
    // The history search and the folder window (`sessions_scene.rs`).
    "history",
    "history-words",
    "history-none",
    "history-silent",
    "history-long",
    "history-find",
    "history-find-old",
    "history-find-none",
    "folder-window",
    "folder-window-far",
    "folder-window-long",
    "folder-window-many",
    "folder-window-none",
    "folder-window-fail",
    "folder-window-loading",
    "settings",
    "update-button",
    "update-button-downloading",
    "update-button-failed",
    "update-chip",
    "update-window",
    "update-window-downloading",
    "update-window-checking",
    "update-window-ready",
    "update-window-failed",
    "update-window-small",
    "update-window-empty",
    "update-toast",
    "update-news",
    // The dictation scenes (M8, Task 35): the pill in the window, the Dictation page, the tab mark and the widget.
    "dictation-pill-listening",
    "dictation-pill-starting",
    "dictation-pill-transcribing",
    "dictation-pill-message",
    "dictation-mark-sidebar",
    "dictation-page-top",
    "dictation-page-end",
    // Settings > Dictation > Voice models: nothing yet, the cards, and the setup drawer's steps.
    "dictation-voice-empty",
    "dictation-voice-models",
    "dictation-voice-langs",
    "dictation-voice-choose",
    "dictation-voice-download",
    "dictation-voice-ask",
    "dictation-widget-listening",
    "dictation-widget-starting",
    "dictation-widget-pick",
    "dictation-widget-sent",
    "dictation-widget-warning",
    "dictation-widget-failed",
];

/// The folder the scenes' tabs sit in. Inert: nothing is spawned in it and nothing is read from it.
const GITHUB: &str = r"C:\Users\Admin\Documents\Claude\Github";
const HOME: &str = r"C:\Users\Admin";
/// The debounce of the scene's state files (the window's own delay).
const SAVE_DELAY: Duration = Duration::from_millis(30);

thread_local! {
    /// The scene clock in milliseconds. Animations and the controller's timers both follow it.
    static SCENE_MS: Cell<u64> = const { Cell::new(0) };
}

fn scene_now() -> u64 {
    SCENE_MS.with(Cell::get)
}

/// Moves the scene clock on and runs the animations and timers that came due (the component scenes).
pub(crate) fn advance_scene_clock(ms: u64) {
    SCENE_MS.with(|c| c.set(c.get() + ms));
    slint::platform::update_timers_and_animations();
}

/// The scene window's platform: it hands Slint the window the next scene made and reads the scene
/// clock. Slint's platform is set once per thread, so a thread that builds many scenes (the pixel
/// tests) swaps the window through `NEXT_SCENE_WINDOW` instead of setting the platform again.
struct ScenePlatform;

thread_local! {
    static NEXT_SCENE_WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
    static SCENE_PLATFORM_SET: Cell<bool> = const { Cell::new(false) };
}

impl Platform for ScenePlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        NEXT_SCENE_WINDOW
            .with(|w| w.borrow_mut().take())
            .map(|w| w as Rc<dyn WindowAdapter>)
            .ok_or_else(|| slint::PlatformError::Other("no scene window is waiting".into()))
    }

    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(scene_now())
    }
}

/// Makes `win` the window the next component creation takes; the platform is set on first use.
pub(crate) fn offer_scene_window(win: &Rc<MinimalSoftwareWindow>) -> Result<(), String> {
    if !SCENE_PLATFORM_SET.with(Cell::get) {
        slint::platform::set_platform(Box::new(ScenePlatform))
            .map_err(|e| format!("cannot set the scene platform: {e}"))?;
        crate::ui_font::register();
        SCENE_PLATFORM_SET.with(|s| s.set(true));
    }
    NEXT_SCENE_WINDOW.with(|w| *w.borrow_mut() = Some(win.clone()));
    Ok(())
}

/// The headless GPU, opened once per process: a test that builds many scenes shares it. A static is
/// never dropped, so no device is torn down while a thread-local of the window is already gone.
static SCENE_GPU: OnceLock<(wgpu::Device, wgpu::Queue)> = OnceLock::new();

/// The headless GPU device and queue; an error starting with "GPU unavailable" means exit code 2.
pub(crate) fn scene_gpu() -> Result<(wgpu::Device, wgpu::Queue), String> {
    if let Some((device, queue)) = SCENE_GPU.get() {
        return Ok((device.clone(), queue.clone()));
    }
    let (device, queue, info) = headless_device().map_err(|e| format!("GPU unavailable: {e}"))?;
    log::info!("scene adapter: {} ({:?})", info.name, info.backend);
    let (device, queue) = SCENE_GPU.get_or_init(|| (device, queue));
    Ok((device.clone(), queue.clone()))
}

fn github(name: &str) -> String {
    format!(r"{GITHUB}\{name}")
}

fn saved(cwds: &[String], active: usize) -> SavedTabs {
    SavedTabs {
        tabs: cwds
            .iter()
            .map(|cwd| SavedTab {
                chat: false,
                name: None,
                accounts: Vec::new(),
                cwd: cwd.clone(),
                agent: None,
                remote: None,
                session: None,
            })
            .collect(),
        active,
        hidden: Vec::new(),
    }
}

/// The sidebar beside the terminal, as a fresh profile has it.
fn pinned(p: &PrefStore) {
    set_sidebar_mode_stored(p, SidebarMode::Open);
}

/// The sidebar with the tab cards alone. The quick view card is off: its readings are this PC's own, so two
/// pictures of one scene would differ, and seven cards need its room.
fn cards(p: &PrefStore) {
    pinned(p);
    set_quickview_on(p, false);
}

/// The sidebar takes no room: the terminal, or a page, has the whole width.
fn collapsed(p: &PrefStore) {
    set_sidebar_mode_stored(p, SidebarMode::Collapsed);
}

/// Two pinned places and two recent ones: the start screen.
fn start_places(p: &PrefStore) {
    toggle_pin(p, &github("Atlas"));
    toggle_pin(p, &github("Flare"));
    remember_root(p, &github("Sonara"));
    remember_root(p, &github("notes"));
}

/// The start screen with the yellow and black app icon.
fn start_yellow(p: &PrefStore) {
    start_places(p);
    flare_settings::app_icon::set_app_icon_word(p, "hazard-reverse");
}

/// The start screen with folder names longer than its list is wide.
fn start_long(p: &PrefStore) {
    toggle_pin(p, &github(&"a-very-long-folder-name-".repeat(4)));
    remember_root(p, &github(&"another-long-folder-name-".repeat(4)));
}

/// Two pinned places and three recent ones: the menu of the New tab button's arrow lists them.
fn menu_places(p: &PrefStore) {
    cards(p);
    toggle_pin(p, &github("Atlas"));
    toggle_pin(p, &github("Flare"));
    remember_root(p, &github("Sonara"));
    remember_root(p, &github("notes"));
    remember_root(p, &github("Docs"));
}

/// Tabs on three computers: three here, two on a Mac and one on a PC that does not answer.
fn grouped_tabs() -> SavedTabs {
    let mut s = saved(
        &[
            github("Flare"),
            github("web"),
            github("notes"),
            "/Users/me/site".into(),
            "/Users/me/api".into(),
            r"D:\work\reports".into(),
        ],
        0,
    );
    for (i, machine) in [(3, "mini"), (4, "mini"), (5, "office")] {
        s.tabs[i].remote = Some(flare_tabs::restore::SavedRemote {
            machine: machine.into(),
            host_tab: None,
            last_seq: 0,
            open_id: None,
        });
        s.tabs[i].agent = (i == 3).then_some(AgentKind::Claude);
    }
    s
}

/// The computers the scenes know; the second has a long name.
fn scene_machines() -> Vec<crate::machines::Machine> {
    use flare_tabs::tabs::Os;
    [
        ("mini", "Mac Mini", Os::Mac),
        ("office", "The office workstation upstairs", Os::Pc),
    ]
    .map(|(id, name, kind)| crate::machines::Machine {
        id: id.into(),
        name: name.into(),
        kind: Some(kind),
        ssh: id.into(),
        flare: "flare".into(),
        ..Default::default()
    })
    .into()
}

/// The tabs a scene restores and the preferences it sets before the window is made.
pub(crate) fn setup(name: &str) -> (SavedTabs, fn(&PrefStore)) {
    let three = [github("Atlas"), github("Flare"), github("Sonara")];
    // Two rows share the name "Flare" (two folders): the sidebar must show both.
    let side = [
        github("api"),
        github("web"),
        github("Atlas"),
        github("Flare"),
        r"C:\Users\Admin\Documents\Claude\zz-Misc\Flare".to_string(),
        github("notes"),
    ];
    match name {
        "sidebar-open" | "sidebar-find" => (saved(&side, 1), pinned),
        "sidebar-collapsed" => (saved(&side, 1), collapsed),
        "start" | "start-fall" => (saved(&[], 0), start_places),
        "start-yellow" => (saved(&[], 0), start_yellow),
        "start-empty" => (saved(&[], 0), |_| {}),
        "start-long" => (saved(&[], 0), start_long),
        "menu-places" | "menu-cloud" => (saved(&three, 0), menu_places),
        "sidebar-groups" | "sidebar-groups-folded" | "menu-cloud-offline" => {
            (grouped_tabs(), cards)
        }
        // Settings is the only tab and no folder is known: the arrow's menu has a note in their place.
        "menu-empty" => (saved(&[], 0), cards),
        "dialog-close" => (saved(&three, 0), collapsed),
        // The Settings tab alone, as a fresh Prism Terminal profile shows it, in a fixed store
        // (M7, Task 51).
        "settings" => (saved(&[], 0), crate::settings_scene::prep),
        // The Dictation page alone, with dictation on and the Base model in use (M8, Task 35).
        name if is_dictation_page_scene(name) => (saved(&[], 0), settings_scene::prep_dictation),
        // The pill over a Flare tab's terminal.
        name if is_dictation_pill_scene(name) => (saved(&[github("Flare")], 0), collapsed),
        // The terminal scenes: one live tab in the Flare folder, its shell fed with the text.
        name if is_term_scene(name) => (saved(&[github("Flare")], 0), collapsed),
        name if is_mark_scene(name) => marks_setup(name),
        // The update scenes: one tab; the update controller is made over it when the scene stages.
        "update-chip" => (saved(&[github("Flare")], 0), collapsed),
        name if is_update_scene(name) => (saved(&[github("Flare")], 0), pinned),
        name if sessions_scene::is_sessions_scene(name) => (saved(&three, 0), cards),
        // A tab's own menu and tooltip: over its card.
        _ => (saved(&three, 0), cards),
    }
}

// ---- the update scenes (M9, Task 40) -------------------------------------------------------------

/// The scenes that show the update's button, its toast and its window.
fn is_update_scene(name: &str) -> bool {
    name.starts_with("update-")
}

/// The arguments a scene is drawn with: the window size a scene needs is part of the scene, not of
/// the command line (the small update window is 420 high).
pub(crate) fn scene_args(name: &str, args: &Args) -> Args {
    let mut args = args.clone();
    if name == "update-window-small" {
        args.size = (1000, 420);
    }
    if is_dictation_page_scene(name) {
        args.settings_page = Some("dictation".to_string());
    }
    args
}

// ---- the dictation scenes (M8, Task 35) ----------------------------------------------------------

/// The scenes that draw the Dictation page through the real Settings frame.
pub(crate) fn is_dictation_page_scene(name: &str) -> bool {
    name.starts_with("dictation-page-") || is_dictation_voice_scene(name)
}

/// Those of them that show the Voice models page.
pub(crate) fn is_dictation_voice_scene(name: &str) -> bool {
    name.starts_with("dictation-voice-")
}

/// What a Dictation page scene has on this PC and in its preferences.
fn stage_dictation(scene: &str, prefs: &PrefStore) {
    use flare_dictation::catalog::GPU_PACK;
    let pack = GPU_PACK.id;
    match scene {
        "dictation-voice-empty"
        | "dictation-voice-langs"
        | "dictation-voice-choose"
        | "dictation-voice-ask" => {
            prefs.set("flare.dictation.model", "");
            crate::dictation_ctl::scene_page(&[pack], None);
        }
        "dictation-voice-download" => {
            // A download adds its language's chip at once.
            prefs.set("flare.dictation.model", "");
            prefs.set(
                flare_dictation::voice::VOICES_KEY,
                r#"{"added":["no"],"from":{"nb-whisper-large":"no"}}"#,
            );
            crate::dictation_ctl::scene_page(&[pack], Some(("nb-whisper-large", 42)));
        }
        "dictation-voice-models" => {
            // Made for Norwegian and in use, one that knows every language, and one on its way.
            prefs.set("flare.dictation.model", "nb-whisper-large");
            prefs.set("flare.dictation.language", "no");
            prefs.set(
                flare_dictation::voice::VOICES_KEY,
                r#"{"added":["auto","no"],"from":{}}"#,
            );
            crate::dictation_ctl::scene_page(
                &[pack, "nb-whisper-large", "nb-whisper-small", "parakeet-v3"],
                Some(("large-v3-turbo", 50)),
            );
        }
        // Base in use.
        _ => crate::dictation_ctl::scene_page(&["base"], None),
    }
}

/// The scenes that draw the pill over the front tab's terminal, in the real window.
pub(crate) fn is_dictation_pill_scene(name: &str) -> bool {
    name.starts_with("dictation-pill-")
}

/// More than the page is tall: the view clamps it to the foot.
pub(crate) const DICTATION_END_SCROLL: f32 = 5000.0;

/// The version the update scenes run as: the offer is the next minor, `0.56.0`.
const UPDATE_SCENE_CURRENT: &str = "0.55.6";

/// What is new in the update scenes: the picked mockup's own lines (issue #502), as `CHANGELOG.md` writes them.
const UPDATE_SCENE_NOTES: &str = "Search the sessions of all your computers\n\n- New: Search your past sessions on all your computers at once.\n- New: Tabs are grouped by the computer they run on.\n- New: A page for voice models, with models for Norwegian.\n- Faster: Flare uses less of the processor when nothing happens.\n- Fixed: The number on the taskbar goes away when no tab needs you.\n- Fixed: Flare stays open when the graphics driver is replaced.\n";

/// A release body of `n` entries, each long enough to wrap in the window.
fn update_scene_notes(n: usize) -> String {
    let mut lines = vec!["## What's Changed".to_string()];
    for i in 1..=n {
        lines.push(format!(
            "* Change number {i}: a title long enough that it wraps onto a second line in the window by @Maxaubert in https://github.com/Maxaubert/Flare/pull/{i}"
        ));
    }
    lines.join("\n")
}

/// The scenes never wait: no install runs in them.
struct SceneNoWait;

impl flare_update::preview::Waiter for SceneNoWait {
    fn wait(&self, _ms: u64) {}
}
// ---- the marks scenes (M6, Task 33) -----------------------------------------------------------

/// The scenes that show the agent marks: the sidebar's cards, the tooltip, the resume skeleton and
/// the close question.
fn is_mark_scene(name: &str) -> bool {
    name.starts_with("marks-")
}

/// The tabs of the mark scenes: a Claude tab, a Codex tab, shells, and `site`, a Claude tab that
/// comes back (its saved agent resumes a session, so it shows the loading ring).
fn mark_tab(folder: &str, agent: Option<AgentKind>) -> SavedTab {
    SavedTab {
        chat: false,
        name: None,
        accounts: Vec::new(),
        cwd: github(folder),
        agent,
        remote: None,
        session: None,
    }
}

/// The scenes that show every agent icon beside every state: a Codex tab and the Settings tab stand among the cards.
fn shows_every_icon(name: &str) -> bool {
    matches!(
        name,
        "marks-sidebar" | "marks-sidebar-bar" | "marks-bar-flow"
    )
}

/// The tab cards, with the Bar mark (the stored word `minimal`).
fn cards_bar(p: &PrefStore) {
    cards(p);
    LookStore::new(p.clone()).set_agent_indicator(AgentIndicator::Minimal);
}

/// The saved tabs and the preferences of each mark scene.
fn marks_setup(name: &str) -> (SavedTabs, fn(&PrefStore)) {
    let claude = Some(AgentKind::Claude);
    let codex = Some(AgentKind::Codex);
    match name {
        "marks-ring" => {
            // The front tab works too, and `site` comes back (the loading ring).
            let tabs = vec![
                mark_tab("Atlas", claude),
                mark_tab("Flare", None),
                mark_tab("Sonara", None),
                mark_tab("api", None),
                mark_tab("docs", None),
                mark_tab("site", claude),
                mark_tab("tools", None),
            ];
            (
                SavedTabs {
                    tabs,
                    active: 6,
                    hidden: Vec::new(),
                },
                cards,
            )
        }
        name if shows_every_icon(name) => {
            // Clawd, the OpenAI mark (Flare, a Codex tab), the prompt (the plain shells) and, staged, the
            // cog of Settings.
            let tabs = vec![
                mark_tab("Atlas", claude),
                mark_tab("Flare", codex),
                mark_tab("Sonara", None),
                mark_tab("api", None),
                mark_tab("docs", None),
            ];
            let prep: fn(&PrefStore) = if name == "marks-sidebar" {
                cards
            } else {
                cards_bar
            };
            (
                SavedTabs {
                    tabs,
                    active: 0,
                    hidden: Vec::new(),
                },
                prep,
            )
        }
        "marks-tip" => {
            let tabs = vec![
                mark_tab("Atlas", None),
                mark_tab("Flare", None),
                mark_tab("Sonara", None),
                mark_tab("api", None),
            ];
            (
                SavedTabs {
                    tabs,
                    active: 0,
                    hidden: Vec::new(),
                },
                cards,
            )
        }
        "marks-skeleton" => {
            // A Claude tab coming back, in front: the skeleton draws over its grid.
            let tabs = vec![mark_tab("Atlas", claude), mark_tab("Flare", claude)];
            (
                SavedTabs {
                    tabs,
                    active: 1,
                    hidden: Vec::new(),
                },
                collapsed,
            )
        }
        // marks-close: one working Claude tab. Saved as a plain shell, so it is not coming back to
        // a session: the question stands over the shell, not over a resume skeleton.
        _ => (
            SavedTabs {
                tabs: vec![mark_tab("Atlas", None)],
                active: 0,
                hidden: Vec::new(),
            },
            collapsed,
        ),
    }
}

/// Which tab wears which agent state, by the hook signal the agent would send. The folder is
/// under the Github folder; the signal is the one the shell's output carries.
fn mark_plan(name: &str) -> Vec<(String, &'static str)> {
    let working = OSC_WORKING;
    let question = OSC_QUESTION;
    let done = OSC_DONE;
    let failed = OSC_FAILED;
    let plan: Vec<(&str, &'static str)> = match name {
        "marks-ring" => vec![
            ("Atlas", working),
            ("Flare", question),
            ("Sonara", done),
            ("api", failed),
            ("tools", working),
        ],
        name if shows_every_icon(name) => vec![
            ("Atlas", working),
            ("Flare", question),
            ("Sonara", done),
            ("api", failed),
        ],
        "marks-tip" => vec![("Atlas", working), ("Flare", question), ("api", failed)],
        "marks-close" => vec![("Atlas", working)],
        _ => Vec::new(),
    };
    plan.into_iter()
        .map(|(folder, osc)| (github(folder), osc))
        .collect()
}

const OSC_WORKING: &str = "\x1b]777;flare-agent;state=working\x07";
const OSC_QUESTION: &str = "\x1b]777;flare-agent;state=question\x07";
const OSC_DONE: &str = "\x1b]777;flare-agent;state=done\x07";
const OSC_FAILED: &str = "\x1b]777;flare-agent;state=failed;kind=rate_limit\x07";

/// The one session every folder has: a Claude tab coming back resumes it (the loading ring).
const SCENE_SESSION: &str = "3f2a9c1e-7b4d-4e6f-8a1b-2c3d4e5f6a7b";

/// The scenes' session lookup: one session in every folder, never read from the disk.
struct SceneSessions;

impl SessionLookup for SceneSessions {
    fn sessions(&self, _cwd: &str) -> Vec<String> {
        vec![SCENE_SESSION.to_string()]
    }
}

// ---- the terminal scenes (M5, Task 26) ---------------------------------------------------------

/// The scenes that draw a live shell tab: selection, find, links, the menus and the Copied badge.
fn is_term_scene(name: &str) -> bool {
    name.starts_with("term-")
}

const PROMPT: &str = r"PS C:\Users\Admin\Documents\Claude\Github\Flare> ";
const RUN_URL: &str = "https://github.com/Maxaubert/Flare/actions/runs/1";
const README: &str = r"C:\Users\Admin\Documents\Claude\Github\Flare\README.md";

/// The PowerShell session most scenes show: ten rows, the url on row 5, the path on row 6 (between the file-link marks a
/// session writes, `file_marks`).
fn term_rows() -> Vec<String> {
    vec![
        format!("{PROMPT}cargo nextest run"),
        "    Starting 214 tests across 12 binaries".to_string(),
        "error[E0432]: unresolved import `flare_term::nope`".to_string(),
        "warning: unused variable `x`".to_string(),
        r"    --> crates\flare\src\main.rs:12:9".to_string(),
        format!("    log at {RUN_URL}"),
        format!("    source \u{27E6}{README}\u{27E7}"),
        "     Summary [   0.412s] 213 tests run: 212 passed, 1 failed".to_string(),
        "error: test run failed".to_string(),
        PROMPT.to_string(),
    ]
}

/// The rows a terminal scene feeds its shell. `cols` is the grid's width, so a wrapped line wraps
/// where the scene needs it to (a match over two rows, a url over two rows).
fn term_text(name: &str, cols: usize) -> Vec<String> {
    match name {
        "term-selection-wide" => vec![
            "日本語 emoji 😀 text".to_string(),
            "second row of the block".to_string(),
            "third row of the block".to_string(),
            "fourth row of the block".to_string(),
        ],
        "term-find" | "term-find-none" | "term-find-empty" => vec![
            format!("{PROMPT}cargo nextest run"),
            "error[E0432]: unresolved import".to_string(),
            "warning: err helper is unused".to_string(),
            // One match wraps: its "e" ends this row and its "rr" starts the next.
            format!("{}err tail", "-".repeat(cols.saturating_sub(2))),
            "error: test run failed".to_string(),
            "    Summary: 1 err".to_string(),
            PROMPT.to_string(),
        ],
        "term-find-many" => {
            let mut rows = term_rows();
            rows.extend((0..600).map(|_| "err err".to_string()));
            rows
        }
        "term-links" => vec![
            format!("{PROMPT}cargo nextest run"),
            format!("    log at {RUN_URL}"),
            format!("    source \u{27E6}{README}\u{27E7}"),
            // The url starts 20 cells from the right edge, so it wraps over two rows.
            format!("{}{RUN_URL}", " ".repeat(cols.saturating_sub(20))),
            PROMPT.to_string(),
        ],
        _ => term_rows(),
    }
}

/// A scene's window: the controller over fake shells, the messages its workers post and the
/// scratch folder its state files live in (removed on drop).
pub(crate) struct Scene {
    win: Rc<MinimalSoftwareWindow>,
    pub(crate) app: AppWindow,
    ctl: Rc<RefCell<AppCtl>>,
    pub(crate) host: Rc<RefCell<GridHost>>,
    queue: Arc<Mutex<VecDeque<UiMsg>>>,
    pub(crate) scale: f32,
    pub(crate) phys: (u32, u32),
    dir: PathBuf,
    /// The scene's own in-memory store (the Settings scene hands it to its controller).
    prefs: PrefStore,
    /// The update controller of an update scene (kept: it owns the window's notes model).
    update: RefCell<Option<Rc<RefCell<UpdateCtl>>>>,
    /// The shell the grid shows (the terminal scenes feed it and read its cells).
    front: Rc<RefCell<Option<Arc<TermHandle>>>>,
    /// Every fake shell the tabs spawned (the mark scenes feed them the agents' signals).
    spawner: Arc<FakeSpawner>,
    /// The second shell's grid (the `term-drawer` scene).
    drawer: RefCell<Option<DrawerPaint>>,
}

/// What `Scene::before_window` hands on to `Scene::around_window`, boxed so `build_with`'s frame stays small.
struct ScenePre {
    win: Rc<MinimalSoftwareWindow>,
    host: Rc<RefCell<GridHost>>,
    look: AppliedLook,
    dir: PathBuf,
    tabs_file: PathBuf,
    prefs: PrefStore,
    scale: f32,
    phys: (u32, u32),
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir); // sync-ok: scene tooling, after the picture
    }
}

/// What a scene wears: Flare's look with the one-run window colour overrides over it.
pub fn scene_look(o: &LookOverrides) -> AppliedLook {
    apply_look(&LookInput {
        overrides: ColourOverrides {
            background: o.background.clone(),
            accent: o.accent.clone(),
            secondary: o.secondary.clone(),
            surface: o.surface.clone(),
            ..ColourOverrides::default()
        },
        edges: o.edges.unwrap_or(DEFAULT_WINDOW_EDGES),
    })
}

/// The face stack and base size a scene wears: the overrides over the defaults.
fn scene_font(o: &LookOverrides) -> (Vec<String>, i32) {
    let id = font_id_or_default(o.font.as_deref());
    let pct = o.font_pct.unwrap_or_else(|| font_pct_from(None));
    (font_families(id), base_font_px(pct))
}

/// A drawn grid as the window shows it: premultiplied, as the live window declares it.
fn grid_picture(grid: &RgbaImage) -> Image {
    Image::from_rgba8_premultiplied(flare_soft_frame::rgba8_buffer(
        &grid.data,
        grid.width,
        grid.height,
    ))
}

impl Scene {
    /// The window, the grid, the prefs and the saved tabs, restored before this returns. `term`: the grid shows the
    /// front shell (the terminal scenes) instead of the sample grid.
    pub(crate) fn build_with(
        args: &Args,
        saved: SavedTabs,
        prep: fn(&PrefStore),
        term: bool,
    ) -> Result<Self, String> {
        let pre = Self::before_window(args, saved, prep)?;
        // The window is made in this small frame, with nothing big under it: see `window::run_window`.
        let app = AppWindow::new().map_err(|e| format!("cannot create the window: {e}"))?;
        Self::around_window(pre, app, term)
    }

    /// What a scene makes before its window: the software window offered to Slint, the grid host, the look, the
    /// scratch folder with its tabs file, and the prefs.
    #[inline(never)]
    fn before_window(
        args: &Args,
        saved: SavedTabs,
        prep: fn(&PrefStore),
    ) -> Result<Box<ScenePre>, String> {
        let scale = args.scale;
        let phys = (
            (args.size.0 as f32 * scale).round() as u32,
            (args.size.1 as f32 * scale).round() as u32,
        );
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        offer_scene_window(&win)?;
        let glyphs = Box::new(Rasterizer::new(DEFAULT_FAMILIES, 1.0));
        let host = match args.renderer {
            RendererChoice::Software => GridHost::new(glyphs, GridPainter::Cpu),
            RendererChoice::Gpu => {
                let (device, queue) = scene_gpu()?;
                let mut host = GridHost::new(glyphs, GridPainter::Gpu);
                host.attach_gpu(&device, &queue);
                host
            }
        };
        // The look the scene wears: Flare's, with the one-run colour overrides over it.
        let look = scene_look(&args.look);
        let (families, base_px) = scene_font(&args.look);
        let families: Vec<&str> = families.iter().map(String::as_str).collect();
        let mut host = host;
        host.set_font(&families, base_px as f32);
        apply_to_host(&mut host, &look);
        let host = Rc::new(RefCell::new(host));

        static SCENE_SEQ: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "flare-scene-{}-{}",
            std::process::id(),
            SCENE_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir) // sync-ok: scene tooling, before the window
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let tabs_file = dir.join("tabs.json");
        if !saved.tabs.is_empty() {
            std::fs::write(&tabs_file, tabs_json(&saved)) // sync-ok: scene tooling
                .map_err(|e| format!("cannot write {}: {e}", tabs_file.display()))?;
        }
        let prefs = PrefStore::memory();
        prep(&prefs);
        Ok(Box::new(ScenePre {
            win,
            host,
            look,
            dir,
            tabs_file,
            prefs,
            scale,
            phys,
        }))
    }

    /// The rest of the scene around its new window: shown at the scene's size, the controller made, the tabs restored.
    #[inline(never)]
    fn around_window(pre: Box<ScenePre>, app: AppWindow, term: bool) -> Result<Self, String> {
        let ScenePre {
            win,
            host,
            look,
            dir,
            tabs_file,
            prefs,
            scale,
            phys,
        } = *pre;
        win.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        win.set_size(PhysicalSize::new(phys.0, phys.1));
        app.show()
            .map_err(|e| format!("cannot show the window: {e}"))?;

        let spawner = FakeSpawner::new();
        let queue: Arc<Mutex<VecDeque<UiMsg>>> = Arc::default();
        let post: Post = {
            let queue = queue.clone();
            Arc::new(move |m| {
                queue
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push_back(m)
            })
        };
        let waker: Arc<dyn Fn() + Send + Sync> = {
            let post = post.clone();
            Arc::new(move || post(UiMsg::HostWake))
        };
        let grid = host.clone();
        // The front shell, as the grid last drew it; the terminal's controller, once it exists.
        let front: Rc<RefCell<Option<Arc<TermHandle>>>> = Rc::default();
        let inputs_cell: Rc<RefCell<Option<Rc<RefCell<DecorInputs>>>>> = Rc::default();
        let grid_front = front.clone();
        let grid_inputs = inputs_cell.clone();
        let deps = Deps {
            prefs: prefs.clone(),
            tabs_store: Arc::new(TabsStore::new(tabs_file, SAVE_DELAY)),
            window_store: Arc::new(WindowStateStore::new(dir.join("window.json"), SAVE_DELAY)),
            host: TabHost::new(
                spawner.clone(),
                FakeShells::new(),
                prefs.clone(),
                waker,
                None,
            ),
            lookup: Arc::new(SceneSessions),
            is_dir: Arc::new(|_: &str| true),
            home: HOME.to_string(),
            clock: Rc::new(scene_now),
            post,
            clipboard: Rc::new(|_: &str| {}),
            open_url: Rc::new(|_: &str| {}),
            // A terminal scene draws its front shell with the controller's decoration; every other
            // scene draws the sample grid under every tab, whatever the tab's shell is.
            set_grid_source: Rc::new(move |handle: Option<Arc<TermHandle>>| {
                *grid_front.borrow_mut() = handle.clone();
                let source: Box<dyn GridSource> = match handle {
                    Some(h) if term => match grid_inputs.borrow().clone() {
                        Some(inputs) => Box::new(LiveSource::with_inputs(h, inputs)),
                        None => Box::new(LiveSource::new(h)),
                    },
                    _ => Box::new(SampleSource::new()),
                };
                grid.borrow_mut().set_source(source);
            }),
            raise: Rc::new(|| {}),
            quit: Rc::new(|| {}),
            hide: Rc::new(|| {}),
            starter_folders: Rc::new(|_| {}),
            launch_folders: Vec::new(),
            e2e: true,
            term: TermPorts {
                // The grid's own cell metrics, so a scene at 150% or 225% hits the cells it draws.
                metrics: {
                    let host = host.clone();
                    Rc::new(move || host.borrow().metrics())
                },
                ..TermPorts::inert()
            },
        };
        let ctl = AppCtl::new(&app, deps);
        *inputs_cell.borrow_mut() = Some(ctl.borrow().decor_inputs());
        let scene = Self {
            win,
            app,
            ctl,
            host,
            queue,
            scale,
            phys,
            dir,
            prefs,
            update: RefCell::new(None),
            front,
            spawner,
            drawer: RefCell::default(),
        };
        apply_chrome(&scene.app, &look);
        AppCtl::start_restore(&scene.ctl);
        scene.wait_restore()?;
        Ok(scene)
    }

    /// Hands every posted message to the controller, in order.
    fn pump(&self) {
        loop {
            let next = self
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front();
            let Some(message) = next else { break };
            self.ctl.borrow_mut().on_msg(message);
        }
    }

    /// Waits until the restore has answered (its worker posts the answer).
    fn wait_restore(&self) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            self.pump();
            if self.ctl.borrow().model().restore_done() {
                return Ok(());
            }
            if Instant::now() >= until {
                return Err("the scene's restore did not answer within 5 s".to_string());
            }
            std::thread::sleep(Duration::from_millis(5)); // sync-ok: scene tooling, waits for the restore worker
        }
    }

    fn advance(&self, ms: u64) {
        // A frame as the clock leaves and one where it lands: a sidebar slide starts at its first frame.
        self.frame();
        SCENE_MS.with(|c| c.set(c.get() + ms));
        slint::platform::update_timers_and_animations();
        self.frame();
    }

    /// A frame begins (the live window's RedrawRequested): the sidebar's slide takes its place.
    fn frame(&self) {
        if let Ok(mut c) = self.ctl.try_borrow_mut() {
            c.on_frame();
        }
    }

    fn hover(&self, x: f32, y: f32) {
        self.win.dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
    }

    fn click(&self, (x, y): (f32, f32), button: PointerEventButton) {
        let position = LogicalPosition::new(x, y);
        self.win
            .dispatch_event(WindowEvent::PointerMoved { position });
        self.win
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        self.win
            .dispatch_event(WindowEvent::PointerReleased { position, button });
    }

    /// Types each char of `text` into whatever holds the keys.
    fn type_text(&self, text: &str) {
        for ch in text.chars() {
            let s = SharedString::from(ch.to_string());
            self.win
                .dispatch_event(WindowEvent::KeyPressed { text: s.clone() });
            self.win
                .dispatch_event(WindowEvent::KeyReleased { text: s });
        }
    }

    /// The card of tab `index` in the sidebar, in css px (x, y, w, h): the arithmetic the e2e probes use.
    fn card(&self, index: usize) -> Result<(f32, f32, f32, f32), String> {
        let rows: Vec<crate::TabRow> = self.app.get_tab_rows().iter().collect();
        let row = rows
            .get(index)
            .ok_or_else(|| format!("the scene has no tab {index}"))?;
        let top = vertical::card_tops(&rows, self.scale)[index];
        let (x, y, w, h) = vertical::card_rect(top, self.app.get_sidebar_width());
        Ok((x, y + row.offset, w, h))
    }

    fn tab_centre(&self, index: usize) -> Result<(f32, f32), String> {
        let (x, y, w, h) = self.card(index)?;
        Ok((x + w / 2.0, y + h / 2.0))
    }

    fn tab_id(&self, index: usize) -> Result<String, String> {
        let row = self
            .app
            .get_tab_rows()
            .row_data(index)
            .ok_or_else(|| format!("the scene has no tab {index}"))?;
        Ok(row.id.to_string())
    }

    /// The middle of the 40 px arrow at the right end of the New tab button.
    fn folder_arrow(&self) -> (f32, f32) {
        let (x, y, w, h) = vertical::new_tab_rect(
            self.app.get_sidebar_width(),
            self.phys.1 as f32 / self.scale,
        );
        (x + w - 20.0, y + h / 2.0)
    }

    /// Lays the window out and paints it: the grid is drawn into the box the layout gave it.
    pub(crate) fn render(&self) -> Vec<u8> {
        let (w, h) = self.phys;
        let mut pixels = flare_soft_frame::blank((w * h) as usize);
        self.frame();
        self.win.request_redraw();
        flare_soft_frame::draw(&self.win, &mut pixels, w as usize);
        let drawer = self.drawer.borrow();
        if drawer.is_some() {
            // One of the two carets is solid, as in the live window.
            sync_caret_shape(&self.app, &self.host);
        }
        {
            let mut host = self.host.borrow_mut();
            host.resize(
                self.app.get_grid_phys_width().max(0) as u32,
                self.app.get_grid_phys_height().max(0) as u32,
                self.app.get_scale(),
            );
            if let Some(grid) = host.render_rgba() {
                self.app.set_grid_image(grid_picture(grid));
            }
        }
        if let Some(drawer) = &*drawer {
            drawer.draw_with(&self.app, |host| host.render_rgba().map(grid_picture));
        }
        self.win.request_redraw();
        flare_soft_frame::draw(&self.win, &mut pixels, w as usize);
        straight_rgba(&pixels)
    }

    /// Puts the window into the scene's state: pointer, keys, the clock and the controller's timers.
    /// The front shell the grid shows; a terminal scene cannot stage without one.
    fn term_handle(&self) -> Result<Arc<TermHandle>, String> {
        self.front
            .borrow()
            .clone()
            .ok_or_else(|| "the scene has no live tab".to_string())
    }

    /// The Settings scene (M7, Task 51): the Settings tab opened over the restored tab, on the
    /// page and with the overlay the flags name. The controller is made here, over the scene's own
    /// in-memory store and fixed ports, and everything is driven through its own callbacks.
    pub(crate) fn stage_settings(&self, args: &Args) -> Result<(), String> {
        let scene = args.scene.as_deref().unwrap_or_default();
        // `--surface` is shown on the Appearance page too: the scene's store is in memory, so this writes nothing.
        if let Some(surface) = &args.look.surface {
            SURFACE.set(&self.prefs, Some(surface));
        }
        // The other window colours too, so the Appearance page's menus show what the window wears.
        for (pref, value) in [
            (&BACKGROUND, &args.look.background),
            (&SECONDARY, &args.look.secondary),
            (&ACCENT, &args.look.accent),
        ] {
            if let Some(v) = value {
                pref.set(&self.prefs, Some(v));
            }
        }
        if is_dictation_page_scene(scene) {
            stage_dictation(scene, &self.prefs);
        }
        let post: Post = {
            let queue = self.queue.clone();
            Arc::new(move |m| {
                queue
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push_back(m);
            })
        };
        let ports = settings_scene::deps(&self.prefs, Arc::clone(&post), Rc::new(scene_now));
        let settings = SettingsCtl::new(&self.app, ports);
        // Settings > Machines shows the scene's machines (remote sessions PR 7): no file, no link.
        settings
            .borrow_mut()
            .set_machines(crate::machines_page::MachinesPage::new(
                Arc::new(crate::machines_page::SceneMachinesIo),
                Arc::clone(&post),
            ));
        // Settings > Accounts shows the scene's accounts (rules 1533 to 1541): placeholder addresses, no file, no
        // program.
        let accounts = Rc::new(std::cell::RefCell::new(
            crate::accounts_page::AccountsHub::new(
                Arc::new(crate::accounts::FakeIo::sample(std::path::PathBuf::from(
                    "scene-profile",
                ))),
                post,
            ),
        ));
        accounts.borrow().start();
        settings.borrow_mut().set_accounts(Rc::clone(&accounts));
        {
            let mut ctl = self.ctl.borrow_mut();
            ctl.set_accounts(accounts);
            ctl.set_settings(settings);
            ctl.model_mut().open_settings();
            ctl.refresh();
        }
        // The shell list and the Explorer verb answer on workers: wait for both.
        let until = Instant::now() + Duration::from_secs(5);
        let mut answers = 0;
        while answers < 2 {
            let next = self
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front();
            match next {
                Some(m) => {
                    answers += usize::from(matches!(m, UiMsg::Settings(_)));
                    self.ctl.borrow_mut().on_msg(m);
                }
                None if Instant::now() >= until => {
                    return Err("the settings workers did not answer within 5 s".to_string());
                }
                None => std::thread::sleep(Duration::from_millis(5)), // sync-ok: scene tooling, waits for the settings workers
            }
        }
        // One paint lays the view out and tells the controller its frame.
        self.settle(4);
        let page = args
            .settings_page
            .clone()
            .unwrap_or_else(|| DEFAULT_PAGE.to_string());
        let bridge = self.app.global::<SettingsBridge>();
        bridge.invoke_page_chosen(page.as_str().into());
        self.settle(4);
        if page == "machines" || page == "accounts" {
            // The page's read and its checks answer on workers: take them in before the picture.
            let until = Instant::now() + Duration::from_secs(2);
            while Instant::now() < until {
                let next = self
                    .queue
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front();
                match next {
                    Some(m) => self.ctl.borrow_mut().on_msg(m),
                    None => std::thread::sleep(Duration::from_millis(10)), // sync-ok: scene tooling, waits for the page's workers
                }
            }
            self.settle(4);
        }
        if let Some(query) = &args.settings_find {
            bridge.set_find_text(query.as_str().into());
            bridge.invoke_find_edited(query.as_str().into());
            self.settle(4);
        }
        let css = (
            f64::from(self.phys.0) / f64::from(self.scale),
            f64::from(self.phys.1) / f64::from(self.scale),
        );
        let anchor = |kind: SetKind, what: &str| -> Result<(String, [f32; 4]), String> {
            let id = settings_scene::first_row_of(&self.app, kind)
                .ok_or_else(|| format!("the {page} page has no {what} to open"))?;
            let place = || {
                settings_scene::control_anchor(&self.app, css, f64::from(self.scale), &id, kind)
                    .ok_or_else(|| "the settings view has not been laid out".to_string())
            };
            let mut at = place()?;
            // A control below the fold is scrolled to the middle first, as a click would.
            if let Some(y) = settings_scene::reveal_scroll(&self.app, css, at) {
                bridge.set_scroll_y(y);
                self.settle(2);
                at = place()?;
            }
            Ok((id, at.map(|v| v as f32)))
        };
        match args.settings_open {
            SettingsOpen::None => {}
            SettingsOpen::Select => {
                let (id, a) = anchor(SetKind::Select, "select")?;
                bridge.invoke_select_open_request(id.as_str().into(), a[0], a[1], a[2], a[3]);
            }
            SettingsOpen::Picker => {
                self.app
                    .global::<crate::PickerOpening>()
                    .set_by_pointer(true);
                if settings_scene::first_row_of(&self.app, SetKind::Colour).is_some() {
                    let (id, a) = anchor(SetKind::Colour, "colour")?;
                    // The scene stands for a click on the swatch (the Prism Terminal capture clicks).
                    bridge.invoke_colour_swatch(id.as_str().into(), a[0], a[1], a[2], a[3]);
                } else {
                    // The Appearance page's colours are menus (rule 1756): Custom in the first opens the picker.
                    let (id, a) = anchor(SetKind::ColourMenu, "colour menu")?;
                    bridge.invoke_select_open_request(id.as_str().into(), a[0], a[1], a[2], a[3]);
                    bridge.invoke_select_chosen("custom".into());
                }
            }
            SettingsOpen::ColourMenu => {
                let id = "window-accent";
                let mut at = settings_scene::control_anchor(
                    &self.app,
                    css,
                    f64::from(self.scale),
                    id,
                    SetKind::ColourMenu,
                )
                .ok_or_else(|| format!("the {page} page has no Accent colour menu"))?;
                if let Some(y) = settings_scene::reveal_scroll(&self.app, css, at) {
                    bridge.set_scroll_y(y);
                    self.settle(2);
                    at = settings_scene::control_anchor(
                        &self.app,
                        css,
                        f64::from(self.scale),
                        id,
                        SetKind::ColourMenu,
                    )
                    .ok_or_else(|| "the settings view has not been laid out".to_string())?;
                }
                let a = at.map(|v| v as f32);
                bridge.invoke_select_open_request(id.into(), a[0], a[1], a[2], a[3]);
            }
            SettingsOpen::Help => self.term_key("F1", "F1", false),
        }
        // Past the end: the view stops at its foot, with the GPU card and From any app.
        if scene == "dictation-page-end" {
            bridge.set_scroll_y(DICTATION_END_SCROLL);
        }
        if is_dictation_voice_scene(scene) {
            let voice = self.app.global::<crate::VoiceBridge>();
            let row = flare_settings::page::dictation::VOICE_ROW;
            bridge.invoke_row_button(row.into(), "open".into());
            match scene {
                "dictation-voice-langs" => voice.invoke_open_drawer("setup".into()),
                "dictation-voice-choose" | "dictation-voice-download" => {
                    voice.invoke_open_drawer("setup".into());
                    voice.invoke_drawer_pressed("no".into());
                }
                "dictation-voice-ask" => {
                    voice.invoke_open_drawer("setup".into());
                    voice.invoke_drawer_pressed("auto".into());
                    voice.invoke_drawer_pressed("parakeet-v3".into());
                }
                _ => {}
            }
            // Rust hears the page's own size a turn later.
            self.settle(2);
        }
        // Long enough for the help panel's slide (460 ms) and the flashes to be over.
        self.settle(30);
        Ok(())
    }

    /// A pointer position in css px from the grid's corner, at a cell (`right`: its right half),
    /// the way the grid's own hit testing reads it.
    fn cell_css(&self, col: usize, row: usize, right: bool) -> (f64, f64) {
        let m = self.host.borrow().metrics();
        let x = f64::from(m.padding)
            + col as f64 * f64::from(m.cell_w)
            + if right { 0.75 } else { 0.25 } * f64::from(m.cell_w);
        let y = f64::from(m.padding) + row as f64 * f64::from(m.cell_h) + f64::from(m.cell_h) / 2.0;
        let s = f64::from(self.scale);
        (x / s, y / s)
    }

    /// One pointer event over the front tab's grid (`kind`: 0 down, 1 up, 2 move).
    fn term_pointer(&self, kind: u8, button: u8, at: (f64, f64), shift: bool, alt: bool) {
        self.ctl.borrow_mut().grid_pointer(PointerIn {
            kind,
            button,
            x_css: at.0,
            y_css: at.1,
            ctrl: false,
            shift,
            alt,
        });
    }

    /// A press and a release at one place; `button` 2 is the right button (the menu).
    fn term_click(&self, at: (f64, f64), button: u8) {
        self.term_pointer(0, button, at, false, false);
        self.term_pointer(1, button, at, false, false);
    }

    /// A left drag from one place to another; `alt` makes it a block selection.
    fn term_drag(&self, from: (f64, f64), to: (f64, f64), alt: bool) {
        self.term_pointer(0, 0, from, false, alt);
        self.term_pointer(2, 0, to, false, alt);
        self.term_pointer(1, 0, to, false, alt);
    }

    /// A key press into the controller (chords first, then the terminal).
    fn term_key(&self, key: &str, code: &str, ctrl: bool) {
        let ev = KeyEvent {
            pressed: true,
            key: key.to_string(),
            code: code.to_string(),
            text: None,
            ctrl,
            shift: false,
            alt: false,
            meta: false,
            repeat: false,
        };
        self.ctl.borrow_mut().on_key(&ev);
    }

    /// Lets the terminal's workers answer (path questions, the copy) and its timers run, drawing
    /// each round so a question asked by a frame gets its answer.
    fn settle(&self, rounds: u32) {
        // A paint is costly at 300%, so the rounds only draw twice: before, and half way.
        self.render();
        for i in 0..rounds {
            self.pump();
            self.ctl.borrow_mut().tick();
            self.advance(50);
            std::thread::sleep(Duration::from_millis(5)); // sync-ok: scene tooling, waits for the terminal's workers
            if i == rounds / 2 {
                self.render();
            }
        }
        self.pump();
    }

    /// The terminal scenes: the shell is fed its text, then the controller is driven into the
    /// scene's state with the same pointer and key events a person would send.
    fn stage_term(&self, name: &str) -> Result<(), String> {
        let handle = self.term_handle()?;
        let cols = handle.with_emu_quiet(|e| e.cols());
        let text = term_text(name, cols).join("\r\n");
        handle.with_emu(|e| {
            e.feed(text.as_bytes());
        });
        let find = |query: &str| {
            self.term_key("f", "KeyF", true);
            self.type_text(query);
        };
        match name {
            "term-selection" => {
                // From inside the url on row 5, across to the end of "source" on row 6.
                let from = self.cell_css(23, 5, false);
                let to = self.cell_css(9, 6, true);
                self.settle(20);
                self.term_drag(from, to, false);
            }
            "term-selection-wide" => {
                // A block from the wide emoji on row 0 down three rows, to the right.
                let from = self.cell_css(13, 0, false);
                let to = self.cell_css(19, 2, true);
                self.settle(20);
                self.term_drag(from, to, true);
            }
            "term-find" => {
                find("err");
                self.settle(20);
                // The second match is the active one.
                self.app.invoke_find_next();
            }
            "term-find-none" => find("zzz"),
            "term-find-many" => {
                find("err");
                self.settle(60);
                // Back from the first match wraps to the last, past the thousand that are
                // counted: the readout is `1000+` (xterm's -1 index).
                self.app.invoke_find_prev();
                self.settle(4);
            }
            "term-find-empty" => self.term_key("f", "KeyF", true),
            "term-links" => {
                self.settle(20);
                // The pointer rests on the url: its underline is drawn in full.
                self.term_pointer(2, 0, self.cell_css(20, 1, false), false, false);
            }
            "term-menu-plain" => {
                self.settle(20);
                self.term_click(self.cell_css(3, 2, false), 2);
            }
            "term-menu-selection" => {
                let from = self.cell_css(0, 2, false);
                let to = self.cell_css(4, 2, true);
                self.settle(20);
                self.term_drag(from, to, false);
                // Right inside the selection: the menu offers Copy.
                self.term_click(self.cell_css(2, 2, false), 2);
            }
            "term-menu-link" => {
                self.settle(20);
                self.term_click(self.cell_css(20, 5, false), 2);
            }
            "term-menu-path" => {
                self.settle(20);
                self.term_click(self.cell_css(20, 6, false), 2);
            }
            "term-copied" => {
                let from = self.cell_css(0, 2, false);
                let to = self.cell_css(4, 2, true);
                self.settle(20);
                self.term_drag(from, to, false);
                self.term_key("c", "KeyC", true);
                // The copy runs on a worker; the badge shows once its answer is in.
                let until = Instant::now() + Duration::from_secs(5);
                while self.app.get_copied_phase() != 1 && Instant::now() < until {
                    self.pump();
                    self.ctl.borrow_mut().tick();
                    std::thread::sleep(Duration::from_millis(5)); // sync-ok: scene tooling, waits for the copy worker
                }
            }
            "term-drawer" => {
                self.settle(4);
                self.open_drawer(&handle)?;
                self.settle(4);
            }
            _ => return Err(format!("no terminal scene '{name}'")),
        }
        self.settle(2);
        Ok(())
    }

    /// Opens the second shell under the tab's terminal, `front`, over a fake shell of its own; it has the keyboard.
    fn open_drawer(&self, front: &TermHandle) -> Result<(), String> {
        let view: Rc<DrawerView> = Rc::default();
        let queue = self.queue.clone();
        self.ctl.borrow_mut().set_drawer(DrawerParts {
            make_mgr: Box::new(|| {
                SessionManager::new(
                    FakeSpawner::new(),
                    FakeShells::new(),
                    drawer_options(Vec::new()),
                )
            }),
            view: Rc::clone(&view),
            waker: Arc::new(move || {
                queue
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push_back(UiMsg::HostWake);
            }),
        });
        // The drawer opens only beside a shell that runs.
        let until = Instant::now() + Duration::from_secs(30);
        while front.shell_id().is_none() {
            if Instant::now() >= until {
                return Err("the scene's tab has no shell".to_string());
            }
            self.pump();
            self.ctl.borrow_mut().tick();
            std::thread::sleep(Duration::from_millis(5)); // sync-ok: scene tooling, waits for the tab's shell
        }
        self.ctl.borrow_mut().toggle_drawer();
        let shell = self.ctl.borrow().drawer_on_screen();
        let shell = shell.ok_or_else(|| "the drawer did not open".to_string())?;
        let text = format!("{PROMPT}git status --short\r\n M crates/flare/src/main.rs\r\n{PROMPT}");
        shell.with_emu(|e| {
            e.feed(text.as_bytes());
        });
        *self.drawer.borrow_mut() = Some(DrawerPaint::new(
            view,
            Rc::clone(&self.host),
            Box::new(|| Box::new(Rasterizer::new(DEFAULT_FAMILIES, 1.0))),
        ));
        Ok(())
    }

    /// Writes `text` to the fake shell that was spawned in `cwd` (its output is the agent's word).
    /// The tabs' shells are spawned as the window settles, so on a slow machine (the release
    /// runner, 2026-10-21) a later tab's shell may not exist yet: wait for it, never fail at once.
    fn feed(&self, cwd: &str, text: &str) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(30);
        let shell = loop {
            if let Some(m) = self
                .spawner
                .made()
                .into_iter()
                .find(|m| m.spec().cwd == cwd)
            {
                break m;
            }
            if Instant::now() >= until {
                return Err(format!("the scene has no shell in {cwd}"));
            }
            self.pump();
            self.ctl.borrow_mut().tick();
            std::thread::sleep(Duration::from_millis(5)); // sync-ok: scene tooling, waits for the tab's shell
        };
        shell.feed(text.as_bytes());
        Ok(())
    }

    /// Whether every fed tab's row shows a mark: as many rows wear a state as the plan gives one.
    /// (The loading ring of a Claude tab coming back is not a state.)
    fn marks_shown(&self, plan: &[(String, &'static str)]) -> bool {
        let rows = self.app.get_tab_rows();
        let marked = (0..rows.row_count())
            .filter(|&i| rows.row_data(i).is_some_and(|r| r.mark_state != 0))
            .count();
        marked >= plan.len()
    }

    /// The mark scenes: the agents' signals, the menu or tooltip the scene shows, then the marks'
    /// motion pinned to the named phase (spinner at 0 degrees, the run bar at half, the rainbow at
    /// flow 0 or 57 px). Nothing advances the clock after that, so the phase holds.
    fn stage_marks(&self, name: &str) -> Result<(), String> {
        // The Codex tab is told by the process poll before its signal arrives, as a real one is.
        if shows_every_icon(name) {
            let codex = github("Flare");
            let rows = self.app.get_tab_rows();
            let id = (0..rows.row_count())
                .filter_map(|i| rows.row_data(i))
                .find(|r| r.tip.as_str() == codex)
                .map(|r| r.id.to_string())
                .ok_or("the scene has no Codex tab")?;
            let mut ctl = self.ctl.borrow_mut();
            ctl.hub_mut()
                .queue_poll_answer(&id, true, Some(DetectedAgent::Codex));
            ctl.hub_mut().drain_poll();
            ctl.refresh();
        }
        for (cwd, osc) in mark_plan(name) {
            self.feed(&cwd, osc)?;
        }
        // The shell's output reaches the window on its own thread: wait until every fed tab shows
        // a state (the Claude tabs coming back show the loading ring, not one of these).
        let plan = mark_plan(name);
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            self.pump();
            if self.marks_shown(&plan) {
                break;
            }
            if Instant::now() >= until {
                return Err(format!(
                    "the agent states did not reach the window for {name}"
                ));
            }
            std::thread::sleep(Duration::from_millis(5)); // sync-ok: scene tooling, waits for the shells' output
        }
        match name {
            name if shows_every_icon(name) => {
                // The cog: the Settings tab stands under the agent tabs.
                self.ctl.borrow_mut().model_mut().open_settings();
                self.ctl.borrow_mut().refresh();
            }
            "marks-tip" => {
                // The failed tab's tooltip: the delay passes and the tip fades in.
                let (x, y) = self.tab_centre(3)?;
                self.hover(x, y);
                self.advance(1100);
                self.ctl.borrow_mut().tick();
                self.advance(300);
            }
            "marks-close" => {
                // A working Claude tab, two minutes into its answer: closing it asks first.
                let id = self.tab_id(0)?;
                SCENE_MS.with(|c| c.set(120_000));
                self.ctl.borrow_mut().request_close(&id);
            }
            _ => {}
        }
        // The close X slides out of a tab that just got a ring (150 ms): let it finish, as it would
        // on screen, before the motion is pinned.
        self.advance(200);
        self.pump();
        let g = self.app.global::<MarkMotion>();
        g.set_still(false);
        g.set_spin(0.0);
        g.set_breathe(1.0);
        g.set_pulse(1.0);
        g.set_run(0.5);
        g.set_flow(if name == "marks-bar-flow" { 57.0 } else { 0.0 });
        Ok(())
    }

    /// The pill scenes: the window's own pill properties, as `dictation_ctl` feeds them, over the front tab. The
    /// spinner is pinned to its start and the clock runs on so the chip's enter has settled. The blob is the one the
    /// frame clock would draw for the face (`tape::blob_look`), its level held steady.
    fn stage_pill(&self, name: &str) -> Result<(), String> {
        use flare_dictation::tape::{BlobLevel, ChipFace, blob_look};
        let app = &self.app;
        use crate::dictation_widget::{TAB_LIFT, blob_cap, chip_blob};
        let light = app.global::<crate::Theme>().get_light();
        let scale = app.window().scale_factor();
        let blob = |face: ChipFace, starting: bool, level: f32, face_ms: f64| {
            chip_blob(
                &blob_look(
                    face,
                    starting,
                    &BlobLevel::steady(level),
                    1200.0,
                    face_ms,
                    false,
                ),
                light,
                scale,
                blob_cap(TAB_LIFT),
            )
        };
        match name {
            "dictation-pill-listening" => {
                app.set_dict_face(1);
                app.set_dict_live_text("the newest words of a long sentence".into());
                app.set_dict_blob(blob(ChipFace::Listening, false, 0.6, 0.0));
            }
            "dictation-pill-starting" => {
                app.set_dict_face(1);
                app.set_dict_starting(true);
                app.set_dict_blob(blob(ChipFace::Listening, true, 0.0, 0.0));
            }
            "dictation-pill-transcribing" => {
                app.set_dict_face(2);
                app.set_dict_blob(blob(ChipFace::Working, false, 0.0, 0.0));
            }
            "dictation-pill-message" => {
                app.set_dict_face(4);
                app.set_dict_blob(blob(ChipFace::Kept, false, 0.0, 900.0));
                app.set_dict_note("That tab has closed, copied".into());
            }
            _ => return Err(format!("no dictation pill scene '{name}'")),
        }
        self.advance(500);
        self.pump();
        let g = self.app.global::<MarkMotion>();
        g.set_still(false);
        g.set_spin(0.0);
        Ok(())
    }

    /// The update scenes: the update controller over a fake engine, told an offer and then driven
    /// through the window's own callbacks (the chip click, Install), exactly as a person would.
    fn stage_update(&self, name: &str) -> Result<(), String> {
        use flare_update::engine::{CondvarSleeper, Engine, Mode};
        use flare_update::feed::FakeFeed;
        use flare_update::types::{Fail, Offer, Outcome};

        let post: Post = {
            let queue = self.queue.clone();
            Arc::new(move |m| {
                queue
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push_back(m);
            })
        };
        let engine = Engine::new(
            Mode::Off,
            Arc::new(FakeFeed::new()),
            UPDATE_SCENE_CURRENT,
            None,
            Arc::new(PostEvents { post: post.clone() }),
            Arc::new(CondvarSleeper::new()),
            Arc::new(SceneNoWait),
        );
        let ctl = UpdateCtl::new(
            &self.app,
            UpdateDeps {
                engine,
                post,
                current_version: UPDATE_SCENE_CURRENT.to_string(),
                ask_install: Rc::new(|answer| answer(true)),
                agree: Arc::new(|| {}),
                // The install worker never runs: the scene tells the controller what it saw.
                spawn: Rc::new(|_job| {}),
                e2e_dir: None,
                profile: None,
                quit: Rc::new(|| {}),
            },
        );
        let version = flare_update::preview::preview_version(UPDATE_SCENE_CURRENT);
        let notes = match name {
            "update-window-small" => update_scene_notes(25),
            "update-window-empty" => String::new(),
            _ => UPDATE_SCENE_NOTES.to_string(),
        };
        let mut c = ctl.borrow_mut();
        let css = (
            self.phys.0 as f32 / self.scale,
            self.phys.1 as f32 / self.scale,
        );
        c.on_scale_or_size(css.0, css.1, self.scale);
        if name == "update-toast" || name == "update-news" {
            c.on_msg(UpdateMsg::Pending(crate::update_ctl::Pending {
                version: UPDATE_SCENE_CURRENT.to_string(),
                notes,
            }));
            if name == "update-news" {
                drop(c);
                self.app.invoke_update_notice_clicked();
                c = ctl.borrow_mut();
            }
        } else {
            c.on_msg(UpdateMsg::Offer(Offer {
                version,
                notes,
                size: 38_000_000,
                mock: false,
                token: 1,
            }));
            c.chip_clicked();
            let failed = Outcome::Failed(Fail::Offline);
            match name {
                "update-button"
                | "update-chip"
                | "update-window"
                | "update-window-small"
                | "update-window-empty" => {}
                "update-window-downloading" | "update-button-downloading" => {
                    c.main_pressed();
                    c.on_msg(UpdateMsg::Progress(42));
                }
                "update-window-checking" => {
                    c.main_pressed();
                    c.on_msg(UpdateMsg::Progress(100));
                }
                "update-window-ready" => {
                    c.main_pressed();
                    c.on_msg(UpdateMsg::Downloaded(Outcome::Ready));
                }
                "update-window-failed" | "update-button-failed" => {
                    c.main_pressed();
                    c.on_msg(UpdateMsg::Downloaded(failed));
                }
                _ => return Err(format!("no update scene '{name}'")),
            }
            if !name.starts_with("update-window") {
                c.close();
            }
        }
        drop(c);
        *self.update.borrow_mut() = Some(ctl);
        // The window fades in (200 ms) and the bar fills (300 ms): let both finish before the picture.
        self.advance(600);
        self.pump();
        Ok(())
    }

    /// Tabs on three computers with their marks; the folded scene has two groups folded, the front one's among them.
    fn stage_groups(&self, name: &str) -> Result<(), String> {
        self.feed(&github("web"), OSC_WORKING)?;
        self.feed(&github("notes"), OSC_QUESTION)?;
        let state = |i: usize| self.app.get_tab_rows().row_data(i).map(|r| r.mark_state);
        let until = Instant::now() + Duration::from_secs(5);
        while state(1) != Some(1) || state(2) != Some(2) {
            if Instant::now() >= until {
                return Err("the agent states did not reach the window".to_string());
            }
            std::thread::sleep(Duration::from_millis(5)); // sync-ok: scene tooling, waits for the shells' output
            self.pump();
        }
        let office = self.tab_id(5)?;
        let mut ctl = self.ctl.borrow_mut();
        ctl.on_msg(UiMsg::Machines(scene_machines()));
        let live = flare_term::remote_pty::RemoteLive::default();
        live.set_silent(true);
        ctl.model_mut().set_remote_live(&office, live);
        if name == "sidebar-groups-folded" {
            ctl.fold_group("");
            ctl.fold_group("mini");
        }
        ctl.refresh();
        drop(ctl);
        self.advance(300);
        Ok(())
    }

    /// The history search and the folder window, opened as a person does, over made-up sessions and folders.
    fn stage_sessions(&self, name: &str) -> Result<(), String> {
        let claude = self.dir.join("claude");
        sessions_scene::write_sessions(&claude)?;
        set_new_tab_folder(&self.prefs, sessions_scene::start_folder(name));
        for (i, session) in sessions_scene::OPEN.iter().enumerate() {
            let id = self.tab_id(i)?;
            let mut c = self.ctl.borrow_mut();
            c.model_mut().set_agent(&id, Some(AgentKind::Claude));
            c.scene_session(&id, session);
        }
        {
            let mut c = self.ctl.borrow_mut();
            c.set_convo_claude_dir(Some(claude));
            c.set_here_ports(sessions_scene::here_ports());
            c.set_far_links(Arc::new(sessions_scene::computers(name)));
            c.set_machines(sessions_scene::machines());
            if matches!(name, "folder-window-far" | sessions_scene::LOADING) {
                c.open_remote_folder(sessions_scene::MAC);
            } else if name.starts_with("folder-window") {
                c.choose_folder();
            } else if !name.starts_with("history-find") {
                c.open_session_search();
            }
        }
        self.win
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        if name == sessions_scene::LOADING {
            return self.wait_places(name);
        }
        if name.starts_with("history-find") {
            // Under Find a tab in the sidebar.
            self.app.invoke_focus_sidebar_find();
            self.advance(16);
        }
        self.wait_past(name)?;
        let words = match name {
            "history-find" => "flare",
            "history-find-old" => "test",
            "history-find-none" => "invoice",
            "history-words" => "test",
            "history-none" => "invoice",
            "history-long" => "visits",
            _ => "",
        };
        if !words.is_empty() {
            self.type_text(words);
            if matches!(name, "history-find-old" | "history-find-none") {
                self.advance(16);
                self.ctl.borrow_mut().side_search_start();
            }
            self.wait_past(name)?;
        }
        self.advance(400);
        self.pump();
        Ok(())
    }

    /// The folder window has its places and the computer is still asked for the rest.
    fn wait_places(&self, name: &str) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(5);
        while self.app.get_rfolder_places().row_count() < 5 {
            if Instant::now() >= until {
                return Err(format!("the scene {name} did not get its places"));
            }
            std::thread::sleep(Duration::from_millis(5)); // sync-ok: scene tooling, waits for the workers
            self.pump();
        }
        self.advance(200);
        self.advance(400);
        self.pump();
        Ok(())
    }

    /// Waits until the open window of the past sessions has all its answers.
    fn wait_past(&self, name: &str) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            self.pump();
            if self.ctl.borrow().past_settled() {
                return Ok(());
            }
            if Instant::now() >= until {
                return Err(format!("the scene {name} did not get its sessions"));
            }
            std::thread::sleep(Duration::from_millis(5)); // sync-ok: scene tooling, waits for the workers
        }
    }

    /// Claude Code's own question about a plan in the front tab, and the plan beside it.
    fn stage_plan(&self) -> Result<(), String> {
        let tab = self.tab_id(0)?;
        let plan = flare_agent::plan::read_plan(
            "# Export the list as PDF\n\n## Steps\n\
             1. Add an Export button to the list's menu\n\
             2. Write the rows to a page of fixed width, with the heading repeated on each page\n\
             3. Ask where to save the file\n\
             4. Test with an empty list and with 5000 rows\n",
        );
        self.feed(
            &github("Atlas"),
            "\x1b[2J\x1b[H Would you like to proceed?\r\n\r\n \u{276f} 1. Yes, and use auto mode\r\n   \
             2. Yes, manually approve edits\r\n   3. Tell Claude what to change\r\n      \
             shift+tab to approve with this feedback\r\n\r\n ctrl+g to edit in Notepad · plan.md · esc to cancel",
        )?;
        // The shell is there now: a plan without one is dropped.
        self.ctl.borrow_mut().plan_came(&tab, plan);
        self.settle(40);
        if self.app.get_panel_kind() != 8 {
            return Err("the plan did not open".into());
        }
        self.app.invoke_panel_plan_toggled(2);
        self.settle(4);
        Ok(())
    }

    pub(crate) fn stage(&self, name: &str) -> Result<(), String> {
        // The first paint lays the window out, so the pointer and the focus find their targets.
        self.render();
        if is_term_scene(name) {
            return self.stage_term(name);
        }
        if is_mark_scene(name) {
            return self.stage_marks(name);
        }
        if is_update_scene(name) {
            return self.stage_update(name);
        }
        if is_dictation_pill_scene(name) {
            return self.stage_pill(name);
        }
        if sessions_scene::is_sessions_scene(name) {
            return self.stage_sessions(name);
        }
        if name == "plan" {
            return self.stage_plan();
        }
        match name {
            // The word's blocks fall in, a step each 33 ms: halfway, or to the finished word.
            name if name.starts_with("start") => {
                let steps = match name {
                    "start-fall" => 30,
                    _ => crate::start_word::LAST_STEP,
                };
                for _ in 0..steps {
                    self.advance(33);
                }
            }
            "sidebar-find" => {
                self.app.invoke_focus_sidebar_find();
                self.type_text("pri");
            }
            "sidebar-collapsed" => {
                // The pointer at the left edge (the 6 DIP zone) opens the slid-out sidebar after its
                // delay, and the slide (240 ms) runs to its end.
                self.ctl.borrow_mut().on_cursor(3.0, 120.0);
                self.advance(100);
                self.ctl.borrow_mut().tick();
                // Back on the first row where the scene has always held the pointer: a shown
                // sidebar stays while the pointer is on it.
                self.ctl.borrow_mut().on_cursor(8.0, 120.0);
                self.advance(240);
            }
            "menu-places" | "menu-empty" => {
                if name == "menu-empty" {
                    let mut ctl = self.ctl.borrow_mut();
                    ctl.model_mut().open_settings();
                    ctl.refresh();
                    drop(ctl);
                    self.advance(300);
                }
                // The places menu opens from the arrow of the New tab button.
                let at = self.folder_arrow();
                self.click(at, PointerEventButton::Left);
            }
            "menu-tab" => {
                let at = self.tab_centre(1)?;
                self.click(at, PointerEventButton::Right);
            }
            "menu-tab-copy" | "menu-tab-session" => {
                // The front tab works, but its shell is made up: the session rows are greyed.
                self.feed(&github("Atlas"), OSC_WORKING)?;
                self.advance(300);
                let at = self.tab_centre(0)?;
                self.click(at, PointerEventButton::Right);
                self.advance(200);
                // New tab here, New worktree tab | Rename tab | Copy, Show in Explorer, Pin folder | Manage session.
                let (rows, lines) = if name == "menu-tab-copy" {
                    (3.0, 2.0)
                } else {
                    (6.0, 3.0)
                };
                self.hover(
                    self.app.get_menu_panel_x() + 60.0,
                    self.app.get_menu_panel_y() + 4.0 + 28.0 * rows + 9.0 * lines + 14.0,
                );
                self.advance(400);
            }
            "menu-cloud" | "menu-cloud-offline" => {
                if name == "menu-cloud-offline" {
                    self.stage_groups(name)?;
                } else {
                    self.ctl
                        .borrow_mut()
                        .on_msg(UiMsg::Machines(scene_machines()));
                }
                let at = self.folder_arrow();
                self.click(at, PointerEventButton::Left);
                self.advance(200);
                // On its first row, whose flyout opens.
                self.hover(
                    self.app.get_menu_panel_x() + 60.0,
                    self.app.get_menu_panel_y() + 18.0,
                );
                self.advance(400);
            }
            "menu-space" => {
                let (x, y) = self.tab_centre(2)?;
                self.click((x, y + 120.0), PointerEventButton::Right);
                self.advance(200);
                self.hover(
                    self.app.get_menu_panel_x() + 60.0,
                    self.app.get_menu_panel_y() + 4.0 + 28.0 * 3.0 + 9.0 + 14.0,
                );
                self.advance(400);
            }
            "tab-rename" => {
                let id = self.tab_id(1)?;
                self.ctl.borrow_mut().begin_rename(&id);
                self.advance(100);
                self.type_text("Server logs");
            }
            "sidebar-groups" | "sidebar-groups-folded" => self.stage_groups(name)?,
            "dialog-close" => {
                // A Claude tab mid-answer: closing it asks first.
                let id = self.tab_id(0)?;
                let mut ctl = self.ctl.borrow_mut();
                ctl.model_mut().set_agent(&id, Some(AgentKind::Claude));
                ctl.set_working(&id, Some(scene_now()));
                ctl.request_close(&id);
            }
            "tip" => {
                let (x, y) = self.tab_centre(1)?;
                // The delay (1 s) passes, then the tip fades in: the fade runs on the clock too.
                self.hover(x, y);
                self.advance(1100);
                self.ctl.borrow_mut().tick();
                self.advance(300);
            }
            _ => {}
        }
        self.pump();
        Ok(())
    }
}

/// `--scene <name>`: the window in one fixed state, drawn to `--screenshot`. An unknown name is an
/// argument error (exit 1) and nothing is created.
pub fn run_scene(args: &Args) -> Result<(), String> {
    let name = args.scene.as_deref().unwrap_or_default();
    // `--scene list` prints every scene name, one per line (the DPI matrix reads them from here).
    if name == "list" {
        for scene in SCENES {
            println!("{scene}");
        }
        return Ok(());
    }
    if !SCENES.contains(&name) {
        return Err(format!(
            "unknown scene '{name}': use one of {}",
            SCENES.join(", ")
        ));
    }
    let path = args
        .screenshot
        .as_ref()
        .ok_or_else(|| "--scene needs --screenshot <path>".to_string())?;
    if name == "badge" {
        return write_badge_sheet(path);
    }
    if crate::dictation_scenes::is_component_scene(name) {
        // A widget scene with window colours given: the inks the main window would hand over in that look (N32).
        let inks = if args.look.colours_given() && name.starts_with("dictation-widget-") {
            let (saved, prep) = setup("dictation-pill-listening");
            let scene = Scene::build_with(args, saved, prep, false)?;
            Some(crate::dictation_widget::inks_of(&scene.app))
        } else {
            None
        };
        let (w, h, rgba) = crate::dictation_scenes::render_with(name, args.scale, true, inks)?;
        write_png(path, w, h, &rgba)?;
        println!("screenshot: {}", path.display());
        return Ok(());
    }
    if is_dictation_page_scene(name) {
        // The GPU card is offered only on an NVIDIA machine: the scene says it is one, as the e2e does, so the
        // page shows the same cards on every PC.
        // SAFETY: the scene runs before any other thread of this process reads the environment.
        unsafe { std::env::set_var(flare_win::names::SEAM_NVIDIA, "1") };
        // The seam reads only through the gate; a scene run says so for its own fixed answer.
        flare_win::seam::set_open(true);
    }
    let args = scene_args(name, args);
    let (saved, prep) = setup(name);
    let scene = Scene::build_with(&args, saved, prep, is_term_scene(name))?;
    if name == "settings" || is_dictation_page_scene(name) {
        scene.stage_settings(&args)?;
    } else {
        scene.stage(name)?;
    }
    let rgba = scene.render();
    write_png(path, scene.phys.0, scene.phys.1, &rgba)?;
    println!("screenshot: {}", path.display());
    Ok(())
}

// ---- --scene badge: the taskbar disc sheet (M6, Task 33) ----------------------------------------

/// The eight display scalings the disc is drawn at; its size is 16 logical px times the scale.
const BADGE_SCALES: [f64; 8] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0];
/// The counts the sheet shows, one per column: 1 to 9, then the "9+" of ten or more.
const BADGE_COUNTS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "9+"];
/// Each cell is 200 px; the disc (at most 48 px) is magnified 4x, nearest neighbour.
const BADGE_CELL: u32 = 200;
const BADGE_ZOOM: u32 = 4;
/// The sheet's ground, `#1f1f1f`.
const BADGE_GROUND: [u8; 3] = [0x1f, 0x1f, 0x1f];

/// `--scene badge`: the taskbar disc for each count at each scaling, drawn to `path`. Not a window:
/// the same pixels `flare-win` composes (`compose_disc`), premultiplied over the ground.
fn write_badge_sheet(path: &Path) -> Result<(), String> {
    let columns = BADGE_COUNTS.len() as u32;
    let rows = BADGE_SCALES.len() as u32;
    let (width, height) = (columns * BADGE_CELL, rows * BADGE_CELL);
    let ground = [BADGE_GROUND[0], BADGE_GROUND[1], BADGE_GROUND[2], 0xff];
    let mut rgba = ground.repeat((width * height) as usize);
    for (row, scale) in BADGE_SCALES.iter().enumerate() {
        let size = badge_px(*scale);
        for (col, text) in BADGE_COUNTS.iter().enumerate() {
            let disc = compose_disc(size, &text_mask(size, text));
            let shown = size * BADGE_ZOOM;
            let x0 = col as u32 * BADGE_CELL + (BADGE_CELL - shown) / 2;
            let y0 = row as u32 * BADGE_CELL + (BADGE_CELL - shown) / 2;
            for y in 0..shown {
                for x in 0..shown {
                    let src = ((y / BADGE_ZOOM) * size + x / BADGE_ZOOM) as usize * 4;
                    // The disc is premultiplied BGRA: its colour plus the ground under its gap.
                    let alpha = u32::from(disc.bgra[src + 3]);
                    let dst = (((y0 + y) * width + x0 + x) * 4) as usize;
                    for (k, channel) in [2usize, 1, 0].into_iter().enumerate() {
                        let under = u32::from(BADGE_GROUND[k]) * (255 - alpha) / 255;
                        rgba[dst + k] =
                            (u32::from(disc.bgra[src + channel]) + under).min(255) as u8;
                    }
                    rgba[dst + 3] = 0xff;
                }
            }
        }
    }
    write_png(path, width, height, &rgba)?;
    println!("screenshot: {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse_args;

    /// The eight display scalings, as the screenshots take them.
    const MARK_BAR_SCALES: [f32; 8] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0];

    /// The mark scene at `scale`, staged and drawn; its straight RGBA pixels are returned too.
    fn staged_marks(name: &str, scale: f32) -> (Scene, Vec<u8>) {
        let argv: Vec<String> = [
            "--scene",
            name,
            "--scale",
            &scale.to_string(),
            "--size",
            "1000x640",
            "--renderer",
            "software",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let args = parse_args(&argv, None).expect("the arguments parse");
        let (saved, prep) = setup(name);
        let scene = Scene::build_with(&args, saved, prep, false).expect("the scene builds");
        scene.stage(name).expect("the scene stages");
        let pixels = scene.render();
        (scene, pixels)
    }

    /// Task 33: on Bar, every marked tab's band (its line, not the rainbow) is round(3 * scale)
    /// device pixels thick, at every scaling. The band is the longest run of the line's colour
    /// down the middle of the tab's card, read from the drawn frame.
    #[test]
    fn the_bar_band_is_the_same_weight_on_every_marked_tab_at_every_scale() {
        for scale in MARK_BAR_SCALES {
            let (scene, pixels) = staged_marks("marks-sidebar-bar", scale);
            let w = scene.phys.0 as usize;
            let rows = scene.app.get_tab_rows();
            let want = (3.0 * scale).round() as usize;
            let mut checked = 0;
            for i in 0..rows.row_count() {
                let row = rows.row_data(i).expect("a row");
                // A line and a run bar are both three device pixels thick; the rainbow is skipped.
                if row.mark_state == 0 || row.mark_kind == 0 || row.mark_rainbow {
                    continue;
                }
                let (cx, cy, cw, ch) = scene.card(i).expect("a card");
                let x = ((cx + cw / 2.0) * scale).round() as usize;
                let colour = [
                    row.mark_color.red(),
                    row.mark_color.green(),
                    row.mark_color.blue(),
                ];
                let mut longest = 0;
                let mut run = 0;
                for y in (cy * scale) as usize..((cy + ch) * scale).ceil() as usize {
                    let p = (y * w + x) * 4;
                    if pixels[p..p + 3] == colour {
                        run += 1;
                        longest = longest.max(run);
                    } else {
                        run = 0;
                    }
                }
                assert_eq!(
                    longest, want,
                    "tab {i} at scale {scale}: the band thickness"
                );
                checked += 1;
            }
            assert!(checked >= 3, "at scale {scale} only {checked} marked tabs");
        }
    }

    /// An idle window settles (regression rule 1181): once a scene with nothing moving has drawn, a
    /// second of frames asks for no redraw at all, so the live window would present nothing new.
    #[test]
    fn an_idle_window_asks_for_no_frame() {
        for name in ["start", "sidebar-open"] {
            let argv: Vec<String> = [
                "--scene",
                name,
                "--size",
                "1000x640",
                "--renderer",
                "software",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            let args = parse_args(&argv, None).expect("the arguments parse");
            let (saved, prep) = setup(name);
            let scene = Scene::build_with(&args, saved, prep, false).expect("the scene builds");
            scene.stage(name).expect("the scene stages");
            // Settle: whatever the restore started (a slide, a fade) has a second to end.
            for _ in 0..60 {
                scene.advance(16);
                scene.pump();
                scene.win.draw_if_needed(|_| {});
            }
            let mut asked = 0;
            for _ in 0..60 {
                scene.advance(16);
                scene.pump();
                if scene.win.draw_if_needed(|_| {}) {
                    asked += 1;
                }
            }
            assert_eq!(
                asked, 0,
                "{name}: an idle window asked for {asked} of 60 frames"
            );
        }
    }

    /// The straight RGB of device pixel (x, y).
    fn rgb(scene: &Scene, pixels: &[u8], x: usize, y: usize) -> [u8; 3] {
        let p = (y * scene.phys.0 as usize + x) * 4;
        [pixels[p], pixels[p + 1], pixels[p + 2]]
    }

    fn saturation(c: [u8; 3]) -> u8 {
        c.iter().max().unwrap() - c.iter().min().unwrap()
    }

    /// Where the ink at the end of tab `i`'s card starts and stops, in device px counted back from the card's right
    /// edge: its last 34 css px. That is short of the name and folder, which end 36 px from the edge beside a ring
    /// alone, and holds the start of a ring that an X has pushed left (28 px from the edge).
    fn end_ink(scene: &Scene, pixels: &[u8], i: usize) -> (usize, usize) {
        let s = scene.scale;
        let (cx, cy, cw, ch) = scene.card(i).expect("a card");
        let right = ((cx + cw) * s).round() as usize - 1;
        // The 8 px padding after the end box is the card's bare ground.
        let ground = rgb(
            scene,
            pixels,
            right - (4.0 * s) as usize,
            ((cy + ch / 2.0) * s) as usize,
        );
        let inked: Vec<usize> = (0..(34.0 * s) as usize)
            .filter(|back| {
                (((cy + 10.0) * s) as usize..((cy + ch - 10.0) * s) as usize).any(|y| {
                    let c = rgb(scene, pixels, right - back, y);
                    c.iter().zip(ground).any(|(a, b)| a.abs_diff(b) > 24)
                })
            })
            .collect();
        assert!(!inked.is_empty(), "tab {i} at {s} has no ink at its end");
        (inked[0], inked[inked.len() - 1])
    }

    /// Task 34 (the screenshots showed the front `tools` tab with both its spinner and the close X):
    /// a ringed tab hides its X until hovered, so the front working tab's end holds its 12 px ring
    /// alone, where a working tab behind it has its own, at every scaling.
    #[test]
    fn a_ringed_front_tab_shows_its_ring_and_no_close_at_every_scale() {
        for scale in MARK_BAR_SCALES {
            let (scene, pixels) = staged_marks("marks-ring", scale);
            let rows = scene.app.get_tab_rows();
            let front = (0..rows.row_count())
                .find(|&i| rows.row_data(i).is_some_and(|r| r.active))
                .expect("a front tab");
            assert_eq!(
                rows.row_data(front).unwrap().mark_state,
                1,
                "the front tab works"
            );
            let (first, last) = end_ink(&scene, &pixels, front);
            let (back_first, back_last) = end_ink(&scene, &pixels, 0);
            // Two cards may stand on different fractions of a device pixel: one pixel of play. The X beside a ring
            // would more than double the width.
            assert!(
                first.abs_diff(back_first) <= 1 && last.abs_diff(back_last) <= 1,
                "at scale {scale} the front tab's end is not the spinner alone: {first}..{last} vs {back_first}..{back_last}"
            );
            assert!(
                (last - first) as f32 <= 14.0 * scale,
                "at scale {scale} the end holds more than a 12 px ring: {first}..{last}"
            );
        }
    }

    /// Task 34 (the Codex tab wore Clawd and no shell tab was shown): `marks-sidebar` shows the
    /// OpenAI mark in the ink on the Codex tab and the prompt on a shell tab, neither in Clawd's orange.
    #[test]
    fn the_sidebar_scene_shows_clawd_openai_and_the_prompt() {
        for scale in [1.0, 1.5, 2.25] {
            let (scene, pixels) = staged_marks("marks-sidebar", scale);
            let s = scene.scale;
            let rows = scene.app.get_tab_rows();
            let mut kinds = Vec::new();
            for i in 0..rows.row_count() {
                let row = rows.row_data(i).unwrap();
                if row.settings {
                    continue;
                }
                // The icon: 18 css px in the middle of the 46 px band at the card's left.
                let (cx, cy, _, _) = scene.card(i).expect("a card");
                let x0 = ((cx + 13.0) * s) as usize;
                let (mut orange, mut ink) = (0, 0);
                for y in ((cy + 13.0) * s) as usize..((cy + 33.0) * s) as usize {
                    for x in x0..x0 + (20.0 * s) as usize {
                        let c = rgb(&scene, &pixels, x, y);
                        if c[0].abs_diff(0xd7) < 12
                            && c[1].abs_diff(0x77) < 12
                            && c[2].abs_diff(0x57) < 12
                        {
                            orange += 1;
                        } else if saturation(c) < 16 && c[0] > 0x80 {
                            ink += 1;
                        }
                    }
                }
                kinds.push((row.label.to_string(), orange > 10, ink > 10));
            }
            let claude = kinds.iter().filter(|k| k.1).count();
            let inked = kinds.iter().filter(|k| !k.1 && k.2).count();
            assert!(claude >= 1, "at {scale} no Clawd: {kinds:?}");
            assert!(
                inked >= 2,
                "at {scale} no OpenAI mark and prompt in the ink: {kinds:?}"
            );
        }
    }

    /// Task 34 (the close question stood over a resume skeleton while its tab already worked): the
    /// grid behind the dialog is the shell's, so the skeleton's first line is not drawn.
    #[test]
    fn the_close_scene_has_no_skeleton_behind_the_question() {
        let (scene, pixels) = staged_marks("marks-close", 1.5);
        let s = scene.scale;
        // The skeleton's first line: x 16..80 css, 11 px tall from y 52; its gap below at y 66.
        let line = rgb(&scene, &pixels, (60.0 * s) as usize, (57.0 * s) as usize);
        let gap = rgb(&scene, &pixels, (60.0 * s) as usize, (66.0 * s) as usize);
        let ground = rgb(&scene, &pixels, (900.0 * s) as usize, (600.0 * s) as usize);
        assert!(
            !(line != gap && gap == ground),
            "a skeleton line at the top of the grid: {line:?} over {gap:?}"
        );
    }

    /// Task 34 (the sidebar's rainbow had a ground-coloured column at 175%): no device pixel
    /// inside a Bar line is the ground, at every scaling and wherever the rainbow has slid to.
    #[test]
    fn the_rainbow_line_has_no_gap_at_any_scale() {
        for name in ["marks-sidebar-bar", "marks-bar-flow"] {
            for scale in MARK_BAR_SCALES {
                let (scene, pixels) = staged_marks(name, scale);
                let h = scene.phys.1 as usize;
                let s = scene.scale as f64;
                // The sidebar's column (the page's own colours are not a mark).
                let (xs, ys) = ((220.0 * s) as usize, (420.0 * s) as usize);
                for y in 0..h.min(ys) {
                    let sat: Vec<u8> = (0..xs)
                        .map(|x| saturation(rgb(&scene, &pixels, x, y)))
                        .collect();
                    // Only a row a line runs along (an icon's few coloured pixels are not one).
                    if sat.iter().filter(|&&v| v > 90).count() < (100.0 * s) as usize {
                        continue;
                    }
                    // A seam: one or two ground columns with the line's colour on both sides.
                    let seams: Vec<usize> = (1..xs - 2)
                        .filter(|&x| {
                            sat[x] < 40 && sat[x - 1] > 90 && (sat[x + 1] > 90 || sat[x + 2] > 90)
                        })
                        .collect();
                    assert!(
                        seams.is_empty(),
                        "{name} at {scale}, row {y}: ground at {seams:?}"
                    );
                }
            }
        }
    }

    fn staged(name: &str) -> Scene {
        let argv: Vec<String> = [
            "--scene",
            name,
            "--scale",
            "1",
            "--size",
            "1000x640",
            "--renderer",
            "software",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let args = parse_args(&argv, None).expect("the arguments parse");
        let (saved, prep) = setup(name);
        let scene = Scene::build_with(&args, saved, prep, true).expect("the scene builds");
        scene.stage(name).expect("the scene stages");
        scene
    }

    /// Task 27: the screenshot of `term-find-many` read "1 of 1000"; the plan's scene shows the
    /// readout `1000+` (the active match past the thousand that are counted).
    #[test]
    fn the_many_scene_reads_a_thousand_plus() {
        let scene = staged("term-find-many");
        assert_eq!(scene.app.get_find_readout().as_str(), "1000+");
    }

    #[test]
    fn the_drawer_scene_shows_the_second_shell_with_the_keyboard() {
        let scene = staged("term-drawer");
        scene.render();
        let app = &scene.app;
        assert!(app.get_drawer_shown() && app.get_drawer_keys());
        let picture = app.get_drawer_image();
        assert_eq!(
            (picture.size().width, picture.size().height),
            (
                app.get_drawer_phys_width() as u32,
                app.get_drawer_phys_height() as u32
            )
        );
        let pixels = picture.to_rgba8_premultiplied().expect("plain pixels");
        let pixels = pixels.as_slice();
        let ground = *pixels.last().expect("a picture");
        let ink = pixels.iter().filter(|p| **p != ground).count();
        assert!(ink > 500, "its text is drawn: {ink} pixels");
    }

    // ---- the update scenes (M9, Task 40) ----------------------------------------------------

    const UPDATE_SCENES: [&str; 13] = [
        "update-button",
        "update-button-downloading",
        "update-button-failed",
        "update-chip",
        "update-window",
        "update-window-downloading",
        "update-window-checking",
        "update-window-ready",
        "update-window-failed",
        "update-window-small",
        "update-window-empty",
        "update-toast",
        "update-news",
    ];

    /// The update scene at `scale`, sized as `run_scene` sizes it, staged and drawn.
    fn staged_update(name: &str, scale: f32) -> (Scene, Vec<u8>) {
        let argv: Vec<String> = [
            "--scene",
            name,
            "--scale",
            &scale.to_string(),
            "--renderer",
            "software",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let args = scene_args(name, &parse_args(&argv, None).expect("the arguments parse"));
        let (saved, prep) = setup(name);
        let scene = Scene::build_with(&args, saved, prep, false).expect("the scene builds");
        scene.stage(name).expect("the scene stages");
        let pixels = scene.render();
        (scene, pixels)
    }

    #[test]
    fn the_scene_list_names_the_update_scenes_once_each() {
        for name in UPDATE_SCENES {
            assert_eq!(
                SCENES.iter().filter(|s| **s == name).count(),
                1,
                "{name} is listed once"
            );
            assert!(is_update_scene(name));
        }
        assert!(!is_update_scene("settings"));
        let mut all: Vec<&str> = SCENES.to_vec();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), SCENES.len(), "no scene name repeats");
    }

    #[test]
    fn the_small_update_scene_is_1000_by_420_and_the_others_keep_the_default() {
        let args = parse_args(
            &["--scene".to_string(), "update-window-small".to_string()],
            None,
        )
        .unwrap();
        assert_eq!(scene_args("update-window-small", &args).size, (1000, 420));
        assert_eq!(scene_args("update-window", &args).size, (1000, 640));
    }

    #[test]
    fn every_update_scene_shows_its_state_at_every_scaling() {
        for scale in MARK_BAR_SCALES {
            for name in UPDATE_SCENES {
                let (scene, pixels) = staged_update(name, scale);
                let app = &scene.app;
                assert_eq!(
                    pixels.len(),
                    (scene.phys.0 * scene.phys.1 * 4) as usize,
                    "{name} at {scale}"
                );
                assert!(
                    pixels.chunks(4).any(|p| p[..3] != pixels[..3]),
                    "{name} at {scale} is not one flat colour"
                );
                let open = app.get_update_open();
                let toast = app.get_update_notice().to_string();
                let after = matches!(name, "update-toast" | "update-news");
                assert_eq!(app.get_update_chip_shown(), !after, "{name}: the button");
                assert_eq!(
                    open,
                    name.starts_with("update-window") || name == "update-news",
                    "{name}"
                );
                let stage = app.get_update_stage();
                let side = app.get_update_chip_h() > 30.0;
                match name {
                    "update-button" => {
                        assert!(side, "over New tab");
                        assert_eq!(app.get_update_chip_label(), "Update to 0.56.0");
                    }
                    "update-button-downloading" => {
                        assert_eq!(app.get_update_chip_label(), "Downloading 42%");
                        assert_eq!(app.get_update_chip_pct(), 42);
                    }
                    "update-button-failed" => assert!(app.get_update_chip_bad()),
                    "update-chip" => assert!(!side, "in the title bar, the sidebar is away"),
                    "update-window" => {
                        assert_eq!(stage, 0);
                        assert_eq!(app.get_update_rows().row_count(), 6);
                        assert_eq!(app.get_update_counts().row_count(), 3);
                    }
                    "update-window-downloading" => {
                        assert_eq!((stage, app.get_update_pct()), (1, 42));
                        assert_eq!(app.get_update_amount(), "16.0 of 38 MB");
                    }
                    "update-window-checking" => assert_eq!(stage, 2),
                    "update-window-ready" => {
                        assert_eq!(stage, 3);
                        assert_eq!(app.get_update_main_label(), "Restart to update");
                    }
                    "update-window-failed" => assert_eq!(stage, 5),
                    "update-window-small" => {
                        assert_eq!(
                            scene.phys,
                            (
                                (1000.0 * scale).round() as u32,
                                (420.0 * scale).round() as u32
                            )
                        );
                        assert_eq!(app.get_update_rows().row_count(), 20, "the cap");
                        assert_eq!(app.get_update_more().as_str(), "+ 5 more");
                        assert_eq!(app.get_update_counts().row_count(), 0);
                        assert!(app.get_update_box_y() >= 0.0);
                    }
                    "update-window-empty" => {
                        assert_eq!(app.get_update_rows().row_count(), 0);
                        assert_eq!(
                            app.get_update_empty_note().as_str(),
                            flare_update::notes::NO_NOTES
                        );
                    }
                    "update-toast" => assert_eq!(toast, "Flare is now 0.55.6"),
                    "update-news" => {
                        assert_eq!((stage, toast.as_str()), (6, ""));
                        assert_eq!(app.get_update_main_label(), "OK");
                    }
                    _ => unreachable!(),
                }
            }
        }
    }
}
