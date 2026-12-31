//! The WebView2 glue: one controller per slot (a tab's open web panel, and for plugins a bar beside a tab or a
//! background page, see `flare_surfaces::slot`), parented to Flare's window. Views, their pending work and
//! their callbacks are keyed by slot, and each slot counts its own generations, so an answer for a view that
//! was closed or replaced is never applied to the slot's next one.
//!
//! Everything runs on the UI thread, which is a COM single-threaded apartment (winit initialises
//! OLE for drag and drop) with the message loop WebView2 needs. Nothing here waits for the browser:
//! the environment and each controller are created asynchronously, their completions arrive through
//! the message loop and are parked in an inbox; the window is told with [`WebEvent::Pump`] and
//! [`WebBackend::pump`] takes them in. A WebView2 callback never touches the host's state, so a
//! callback that fires while a call into the browser is still on the stack cannot re-enter it.
//!
//! No browser exists until the first web panel opens, and the environment is let go with the last
//! controller (rule 34 and the anti-goal "panels cost nothing while closed"): the web panel's is kept 30 seconds for a
//! page opened at once, and a folder whose browser is still closing waits for its end before a new one is made there
//! (`crate::engines`, rule 1788). A view's handlers go quiet when the view ends (`ViewLife`, rule 1787). A mini-app never shares
//! a browser with the web panel: it runs in an environment of its own, started with the WebRTC policy
//! and, when it has no network, a proxy that is not there (`EnvKind`, rule 199). There is one such
//! environment per kind, made when the first view of the kind opens and closed with the last. A
//! mini-app's view does not navigate until the script that removes the peer-connection API is
//! confirmed installed. The mods and plugins have a browser of their own as well (`EnvKind::Plugin`), apart
//! from the web panel's and the mini-apps', in the folder their profiles were always kept in, and every one of
//! their views is sealed by one function (`seal_plugin_view`, the walls of `crate::seal`).
//!
//! The profile is the folder the caller gives, never the user's own Edge profile (S4). Permissions
//! (camera, microphone, location, notifications and the rest) are denied. A web panel's page that asks for a
//! window of its own after the person's click gets a pop-up when the request looks like one (a size or position, a
//! name, a blank page to write into): a second controller on the same browser, shown over the page in the panel while
//! the page waits hidden behind it, so the pop-up keeps its link back (`window.opener`). A plain `target=_blank`
//! goes to the same panel, and a request no click started opens nothing (`popup_plan`, rules 249 and 250). A mini-app's
//! or plugin's page opens no window at all. A navigation to anything but http, https and about:blank is cancelled; on the
//! web panel and its pop-ups a link to an app (`bankid:`, `mailto:`) is told to the window to ask the person
//! (`WebEvent::AppLink`, `AppLinks`, rule 252) and the browser's own launch is always cancelled, and a page may open a
//! `blob:` it made itself (`own_blob`, rule 253). A download is held back until the window
//! has asked the person (`WebEvent::Download`, `answer_download`); no answer, a no, a closed panel or
//! a failed registration all mean no file is saved (S6). A process failure that the browser mends
//! itself (GPU, utility, a frame) is only logged; a lost renderer ends that panel's page and a lost
//! browser process ends every page and the environment, so the next open starts fresh.
//!
//! A page's `alert`, `confirm`, `prompt` and leave-page question are never the browser's own dialog (a window owned by
//! Flare's that disables it, rule 1781): the web panel's, a pop-up's and a mini-app's are held (`HeldDialog`) and told
//! to the window (`WebEvent::Dialog`) until `answer_dialog`; a plugin's are dismissed by its seal.
//!
//! A remote tab's web panel runs in the browsers of its linked computer (`EnvKind::Remote`, `crate::remote`), never in
//! the web panel's: one for the computer's own pages, one for public sites, each with its own folder, sign-ins and
//! proxy, and with fewer rights than the person's browser (`guard_remote`). A page that goes to the other side is opened in
//! the other browser (`cross`); the computer's page waits behind the public one and has its history and its storage
//! when it is shown again.
//!
//! For the diagnostics log, each of these (a refusal, a pop-up, a denied permission, a process failure, an ignored
//! `window.close()`, and on the web panel the chain of sites, a failed load and a certificate error) is also told as
//! a [`WebEvent::Note`], made here with the sites alone (rules 247, 248). Noting never changes what the browser does.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flare_mods::serve as modserve;
use flare_surfaces::app::{self, AppSpec};
use flare_surfaces::chatview;
use flare_surfaces::hostproxy::Side;
use flare_surfaces::modview::{self, Route};
use flare_surfaces::netproxy;
use flare_surfaces::page_look::{PageAsk, emulation_calls};
use flare_surfaces::web::{
    AppLinkDedupe, ExternalScheme, Failure, PhysRect, PopupPlan, PopupRefusal, external_scheme,
    failure_of_kind, host_label, load_failure_logged, navigation_allowed, own_blob, pdf_view,
    permission_word, popup_plan, process_reason_word, process_word, site_of, web_error_name,
};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    BrowserProcessExitedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    CapturePreviewCompletedHandler, ContainsFullScreenElementChangedEventHandler,
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, DocumentTitleChangedEventHandler,
    DownloadStartingEventHandler, ExecuteScriptCompletedHandler, FocusChangedEventHandler,
    HistoryChangedEventHandler, LaunchingExternalUriSchemeEventHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler, ProcessFailedEventHandler,
    ScriptDialogOpeningEventHandler, ServerCertificateErrorDetectedEventHandler,
    SourceChangedEventHandler, WebMessageReceivedEventHandler, WebResourceRequestedEventHandler,
    WindowCloseRequestedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{E_POINTER, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetParent, GetWindowRect,
};
use windows::core::{BOOL, Interface, PCWSTR, PWSTR};

use crate::backend::{
    BROWSER_ENDED, ControllerProbe, DialogKind, KeyFilter, KeyPress, Nav, NoteKind, PAGE_ENDED,
    PopupProbe, Sink, Slot, ViewKind, ViewLife, ViewSink, WebBackend, WebEvent, WebNote,
};
use crate::engines::{Engines, START_LIMIT, start_overdue};
use crate::page_guard::REMOTE_SCRIPT;
use crate::popups::PopupBook;
use crate::remote::{
    Computer, Crossing, Going, RemoteBrowser, Start, Trail, crossing, origin, side_for,
};

mod native_ui;
use crate::seal::{DownloadWall, Seal, chat_seal, plugin_seal};
use crate::sized::scaled_mouse;

/// The Alt key (`VK_MENU`).
const VK_ALT: u32 = 0x12;

/// The longest still kept (a PNG of a very large panel).
const STILL_MAX: usize = 48 * 1024 * 1024;

/// Is the Edge WebView2 Runtime installed? The version string, or why not. It reads the registry and the
/// disk, so it runs on a worker thread (rule 34), once per browser that is made.
pub type RuntimeCheck = Arc<dyn Fn() -> Result<String, String> + Send + Sync>;

/// The real check: `GetAvailableCoreWebView2BrowserVersionString`.
pub fn installed_runtime() -> Result<String, String> {
    let mut version = PWSTR::null();
    // SAFETY: `version` is a valid out pointer; on success the loader allocates the string with
    // CoTaskMemAlloc and `take_pwstr` frees it.
    let r = unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) };
    match r {
        Ok(()) => {
            let v = take_pwstr(version);
            if v.is_empty() {
                Err("no WebView2 Runtime version".to_string())
            } else {
                Ok(v)
            }
        }
        Err(e) => Err(e.message()),
    }
}

/// What the host is told at the start: the window it sits in, where its profile is, and (the e2e
/// only) which host names map to which folders.
pub struct HostConfig {
    pub parent: crate::backend::Parent,
    pub data_dir: PathBuf,
    pub sink: Sink,
    pub runtime: RuntimeCheck,
    /// Host name to folder mappings added to every view before it navigates (the e2e's local pages;
    /// empty in a real run).
    pub virtual_hosts: Vec<(String, PathBuf)>,
    /// The e2e's seam only: do not add the peer-connection script to a mini-app, so the browser-level
    /// walls (the WebRTC policy and the dead proxy) can be tested on their own.
    pub without_webrtc_script: bool,
    /// The plugins' budgets (design 13): a message from a plugin's page that is over its budget is dropped before
    /// it is copied out of the page. None: no plugin is limited (a run with no mods).
    pub limits: Option<Arc<flare_mods::limit::Limits>>,
}

/// Which browser a view runs in. A mini-app never shares a browser with the web panel, and an app with
/// the network and one without are two browsers (they differ in the arguments they are started with).
/// The mods and plugins have their own (design 13).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum EnvKind {
    /// The web panel's.
    Web,
    /// Mini-apps with no network: the WebRTC policy and a proxy that is not there.
    AppSealed,
    /// Mini-apps that were granted `https:`: the WebRTC policy and Flare's filtering proxy
    /// (`flare_surfaces::netproxy`, issue #97).
    AppNet,
    /// Mods' and plugins' views (no network): the sealed mini-apps' arguments, in the folder every mod's
    /// profile lives in (`modview::env_folder`), so their storage is where it always was.
    Plugin,
    /// The views of a plugin that holds `network` (plugins phase 6): the WebRTC policy, Flare's filtering proxy and a
    /// resolver that knows no local name, in a folder of its own (`modview::net_env_folder`).
    PluginNet,
    /// The web panel of a remote tab: one of the two browsers of its linked computer.
    Remote(Computer, Side),
    /// The chat's view: the sealed mini-apps' arguments, in a folder of its own (`chatview::env_folder`).
    Chat,
}

impl EnvKind {
    /// The kind's fixed word for the diagnostics log.
    fn word(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::AppSealed => "app",
            Self::AppNet => "app-net",
            Self::Plugin => "plugin",
            Self::PluginNet => "plugin-net",
            Self::Remote(_, Side::Host) => "remote",
            Self::Remote(_, Side::Public) => "remote-public",
            Self::Chat => "chat",
        }
    }

    fn of(app: Option<&AppSpec>) -> Self {
        match app {
            None => Self::Web,
            Some(a) if chatview::is_chat(a) => Self::Chat,
            Some(a) if a.module.is_some() && a.allow_network => Self::PluginNet,
            Some(a) if a.module.is_some() => Self::Plugin,
            Some(a) if a.allow_network => Self::AppNet,
            Some(_) => Self::AppSealed,
        }
    }
}

enum Inbound {
    /// The browser process of the environment numbered `env` ended: every view of it is dead. One that names an
    /// environment that is no longer the kind's (a late word of one already let go) changes nothing (rule 1787).
    BrowserExited { kind: EnvKind, env: u64 },
    Env {
        kind: EnvKind,
        /// The number the environment was asked for with: an answer for an attempt that was given up is let go.
        attempt: u64,
        result: Result<(ICoreWebView2Environment, Option<Keeper>), String>,
        /// It is a browser that was kept, not a new one.
        again: bool,
    },
    /// The mini-app's script wall was (or was not) installed in its view: only now may it navigate.
    Script {
        slot: Slot,
        generation: u64,
        result: Result<(), String>,
    },
    Controller {
        slot: Slot,
        generation: u64,
        result: Result<ICoreWebView2Controller, String>,
    },
    /// A page asked for a pop-up and the browser holds the request (`PopupBook`): its view is to be made.
    PopupAsked(u64),
    /// The controller of a pop-up arrived, or could not be made.
    PopupController {
        id: u64,
        result: Result<ICoreWebView2Controller, String>,
    },
    /// A pop-up's page called `window.close()`, or its process ended: it closes.
    PopupClosed(u64),
    /// A pop-up's page moved: the strip names its new site.
    PopupMoved { id: u64, url: String },
    /// A page of a linked computer's view (or its pop-up) goes to the computer's other browser. `from`: where a public
    /// page may go back to with no click.
    Cross {
        slot: Slot,
        generation: u64,
        url: String,
        from: Option<String>,
    },
}

enum Env {
    /// The folder's last browser is still closing: the new one waits for its end, or `engines::EXIT_WAIT`.
    Waiting,
    /// The runtime question is with a worker.
    Checking {
        since: Instant,
    },
    Creating {
        since: Instant,
        attempt: u64,
    },
    Ready(Engine),
}

/// A browser that exists: its environment and its number (events name it, rule 1787).
#[derive(Clone)]
struct Engine {
    env: ICoreWebView2Environment,
    id: u64,
    /// A view could not be made on it (an error or no answer in time): it is never kept for reuse, so the next page
    /// gets a fresh browser, as before rule 1788.
    spoiled: bool,
    /// A linked computer's browser: what denies its pages the clipboard for as long as the browser is used.
    _keeper: Option<Rc<Keeper>>,
}

/// A view with no page that nobody sees. The browser forgets a denial made through the DevTools protocol for every page
/// when the view that asked for it closes, so none of the pages' own views may be the one that asks.
struct Keeper(ICoreWebView2Controller);

impl Drop for Keeper {
    fn drop(&mut self) {
        // SAFETY: closing a controller we own.
        let _ = unsafe { self.0.Close() };
    }
}

thread_local! {
    /// The browsers that outlive the host that made them (closing ones, the kept web panel's), rule 1788. WebView2 is
    /// the UI thread's, and so is this; it is never borrowed across a call into the browser.
    static ENGINES: RefCell<Engines<ICoreWebView2Environment>> = RefCell::new(Engines::default());
    /// When the book's next sweep is already woken for: one waiting thread at a time, not one per pump.
    static SWEEP_ARMED: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    /// The window's sink, for waking a sweep when no host is left (an expired kept browser starts closing then).
    static WAKE_SINK: RefCell<Option<Sink>> = const { RefCell::new(None) };
}

/// Remembers the window's sink for the book's own wakes.
fn remember_sink(sink: &Sink) {
    WAKE_SINK.with(|w| *w.borrow_mut() = Some(Arc::clone(sink)));
}

/// Has the book swept again at `due`, unless a wake at or before it is already on its way.
fn arm_sweep(due: Instant) {
    let now = Instant::now();
    if SWEEP_ARMED.get().is_some_and(|at| at <= due && at > now) {
        return;
    }
    let Some(sink) = WAKE_SINK.with(|w| w.borrow().clone()) else {
        return;
    };
    SWEEP_ARMED.set(Some(due));
    wake_after(&sink, due.saturating_duration_since(now));
}

/// Has the window pumped after `wait`: a short-lived worker sleeps it out and posts `WebEvent::Pump` (rule 34).
fn wake_after(sink: &Sink, wait: Duration) {
    let sink = Arc::clone(sink);
    let _ = std::thread::Builder::new()
        .name("flare-web-wake".into())
        .spawn(move || {
            // sync-ok: a worker of its own sleeps, never the UI thread
            std::thread::sleep(wait + Duration::from_millis(50));
            sink(WebEvent::Pump);
        });
}

/// Runs `f` on the UI thread's book of browsers. Handles it lets go are returned and released after the borrow.
fn with_engines<R>(f: impl FnOnce(&mut Engines<ICoreWebView2Environment>) -> R) -> R {
    ENGINES.with(|e| f(&mut e.borrow_mut()))
}

/// Lets go of the browsers whose time is up: a kept one past its 30 seconds starts closing, a closing one past five
/// seconds is forgotten. The window calls it when no host is left to (its `Pump` with no backend); every host does
/// it in its own pump. The next due time, if any.
pub fn sweep_engines() -> Option<Instant> {
    let swept = with_engines(|e| e.sweep(Instant::now()));
    drop(swept.released);
    let due = with_engines(|e| e.next_due());
    if let Some(due) = due {
        arm_sweep(due);
    }
    due
}

/// The window is ending: every browser kept or closing is let go now.
pub fn drop_engines() {
    let all = with_engines(Engines::drain);
    drop(all);
    SWEEP_ARMED.set(None);
    WAKE_SINK.with(|w| *w.borrow_mut() = None);
}

/// A page event handler of a view's own, kept by its token so the view's close takes it off (rule 1787).
#[derive(Clone, Copy, Debug)]
enum Hook {
    NavStarting,
    NavCompleted,
    Source,
    History,
    Title,
    ProcessFailed,
    CloseRequested,
    FullScreen,
}

/// Is the view that raised a dialog still there to have it answered: the panel's view (`events`), and the pop-up
/// `popup` in `book` when it was a pop-up's page. One that is not is never held (rules 1781, 1787).
fn view_heard<R, V>(
    events: &ViewSink,
    popup: Option<u64>,
    book: &RefCell<PopupBook<R, V>>,
) -> bool {
    events.alive()
        && popup.is_none_or(|id| book.try_borrow().is_ok_and(|b| b.slot_of(id).is_some()))
}

/// Takes one of a view's handlers off its page.
fn unhook(webview: &ICoreWebView2, hook: Hook, token: i64) {
    // SAFETY: `webview` is a live COM object and `token` is the one its `add_` call gave.
    let _ = unsafe {
        match hook {
            Hook::NavStarting => webview.remove_NavigationStarting(token),
            Hook::NavCompleted => webview.remove_NavigationCompleted(token),
            Hook::Source => webview.remove_SourceChanged(token),
            Hook::History => webview.remove_HistoryChanged(token),
            Hook::Title => webview.remove_DocumentTitleChanged(token),
            Hook::ProcessFailed => webview.remove_ProcessFailed(token),
            Hook::CloseRequested => webview.remove_WindowCloseRequested(token),
            Hook::FullScreen => webview.remove_ContainsFullScreenElementChanged(token),
        }
    };
}

#[derive(Clone)]
struct Live {
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
    /// The page handlers `configure` added, taken off when the view closes (a pop-up's are none).
    hooks: Rc<Vec<(Hook, i64)>>,
    /// Makes no sound while it is hidden (a linked computer's page).
    quiet: bool,
}

impl Live {
    fn new(
        controller: ICoreWebView2Controller,
        webview: ICoreWebView2,
        hooks: Vec<(Hook, i64)>,
        quiet: bool,
    ) -> Self {
        Self {
            controller,
            webview,
            hooks: Rc::new(hooks),
            quiet,
        }
    }

    /// Closes the controller; the page and its window go with it. Its handlers are taken off first, so nothing the
    /// browser still has queued for it reaches the slot's next view.
    fn shut(self) {
        for (hook, token) in self.hooks.iter() {
            unhook(&self.webview, *hook, *token);
        }
        // SAFETY: closing a controller we own.
        let _ = unsafe { self.controller.Close() };
    }

    /// Puts the view at `bounds`, shown or not.
    fn place(&self, bounds: PhysRect, visible: bool) {
        // SAFETY: `controller` is a live COM object.
        unsafe {
            let _ = self.controller.SetBounds(to_rect(bounds));
        }
        self.show(visible);
    }

    /// Shows or hides the view.
    fn show(&self, visible: bool) {
        // SAFETY: both are live COM objects.
        unsafe {
            let _ = self.controller.SetIsVisible(visible);
            if self.quiet
                && let Ok(w8) = self.webview.cast::<ICoreWebView2_8>()
            {
                let _ = w8.SetIsMuted(!visible);
            }
        }
    }
}

/// A page's request for a pop-up, held by the browser (its deferral) while the pop-up's view is made (rule 250).
/// Letting it go completes the deferral whatever happened: with the new view set (`SetNewWindow`), the pop-up opens
/// in it; without, nothing opens. So every way out (made, failed, the panel or tab closed, Flare quitting) completes it.
struct PopupAsk {
    args: ICoreWebView2NewWindowRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    /// The site the strip names first: the address's, or the opener's for a blank pop-up the page writes into.
    site: String,
    /// When the page asked: past `engines::START_LIMIT` with no view the request is let go.
    asked: Instant,
}

impl Drop for PopupAsk {
    fn drop(&mut self) {
        // SAFETY: the event argument and its deferral are live COM objects kept since the callback.
        unsafe {
            let _ = self.args.SetHandled(true);
            let _ = self.deferral.Complete();
        }
    }
}

type Popups = Rc<RefCell<PopupBook<PopupAsk, Live>>>;

struct View {
    /// Which of the slot's views this is (`State::generations`): a callback carries it, and one for an
    /// earlier view of the slot is let go.
    generation: u64,
    /// The view's life: every handler of its page sends through a sink tied to it, and it ends when the view is
    /// dropped (closed, replaced, failed or lost with its browser), so a late event of this view is heard by no one.
    life: ViewLife,
    /// When the controller was asked for (None until then): past `engines::START_LIMIT` the view fails.
    asked: Option<Instant>,
    /// A mini-app's controller that exists but may not navigate yet: its script wall is not confirmed.
    pending: Option<Live>,
    /// A mini-app's view (its own private profile, its folder on its own host, a wall round it).
    app: Option<AppSpec>,
    /// A linked computer's view: the computer, and which of its two browsers it runs in.
    remote: Option<(Computer, Side)>,
    /// How a linked computer's page got where it is.
    trail: Rc<RefCell<Trail>>,
    /// A linked computer's page that a page of the other browser leads to, until it shows.
    over: Rc<Over>,
    crossed: Crossed,
    /// On a public view: the computer's page it was opened from, hidden and silent (`ViewLife::rest`).
    behind: Option<Behind>,
    creating: bool,
    live: Option<Live>,
    url: String,
    bounds: PhysRect,
    visible: bool,
    /// The size and the colours its page was asked for, shared with the handler that hears its new frames. Always the
    /// default for a mini-app's or a plugin's page.
    page: Rc<Cell<PageAsk>>,
}

/// The view that waits behind another one, with what the host keeps for it by its slot.
struct Behind {
    view: Box<View>,
    frames: Option<native_ui::FrameSessions>,
}

/// How often a view changed browsers lately: two pages that send each other the person do not go on for ever.
#[derive(Clone, Copy, Default)]
struct Crossed {
    since: Option<Instant>,
    times: u32,
}

impl Crossed {
    const MOST: u32 = 10;
    const WITHIN: Duration = Duration::from_secs(20);

    /// One more at `now`; false when it is one too many.
    fn again(&mut self, now: Instant) -> bool {
        if self
            .since
            .is_none_or(|s| now.saturating_duration_since(s) > Self::WITHIN)
        {
            *self = Self {
                since: Some(now),
                times: 0,
            };
        }
        self.times += 1;
        self.times <= Self::MOST
    }
}

/// The way over of a page that a page of the other browser leads to ([`lead_over`]).
#[derive(Default)]
struct Over {
    next: RefCell<Next>,
    /// The address that the empty page went to, for a reload before a page of it shows.
    sent: RefCell<Option<String>>,
    /// The address that Flare asked for since. Never one that a page chose: a reload asks for it as the person's own.
    mine: RefCell<Option<String>>,
    /// The empty page that sends the view there is in it, or about to be. The window is told nothing of it.
    empty: Cell<bool>,
    /// The number of the navigation to that empty page.
    nav: Cell<Option<u64>>,
    /// The number of the last navigation that left the empty page. The end of one that another took the place of is no
    /// reason to go back.
    way: Cell<Option<u64>>,
    /// A page before the empty one is still there to go back to when the address shows none.
    back: Cell<bool>,
}

/// What the empty page does once it is there.
#[derive(Default)]
enum Next {
    /// Nothing: it did it, or Flare goes elsewhere.
    #[default]
    Rest,
    /// It goes to this address.
    Go(String),
    /// The person stopped the way over: the page before comes back.
    Back,
}

impl Over {
    /// A page leads to `url`; `back`: another page is in the view.
    fn begin(&self, url: &str, back: bool) {
        self.give_up(Next::Go(url.to_string()));
        self.empty.set(true);
        self.back.set(back);
    }

    /// What was under way is over.
    fn give_up(&self, next: Next) {
        self.next.replace(next);
        self.sent.take();
        self.mine.take();
        self.way.set(None);
    }

    /// The empty page did not send the view on yet.
    fn waits(&self) -> bool {
        matches!(*self.next.borrow(), Next::Go(_))
    }

    /// Whether `webview` goes back from the empty page to the one before it.
    fn step_off(&self, webview: &ICoreWebView2) -> bool {
        self.shows(webview)
            && self.back.replace(false)
            // SAFETY: a live COM object.
            && unsafe { webview.GoBack() }.is_ok()
    }

    /// The person stopped the way over: `webview` goes back now, or once the empty page is told to be there.
    fn turn_back(&self, webview: &ICoreWebView2) {
        if !self.step_off(webview) && self.back.get() {
            self.next.replace(Next::Back);
        }
    }

    /// The empty page is in `webview`.
    fn shows(&self, webview: &ICoreWebView2) -> bool {
        // SAFETY: a live COM object.
        self.hides(&get_string(|p| unsafe { webview.Source(p) }))
    }

    /// The view shows the empty page, or no page yet.
    fn hides(&self, url: &str) -> bool {
        self.empty.get() && url == EMPTY
    }

    /// The person's step while the way over is under way. False: the view takes it as any other.
    fn takes(self: &Rc<Self>, webview: &ICoreWebView2, nav: Nav, sink: ViewSink) -> bool {
        let shows = self.shows(webview);
        if !shows && !self.waits() {
            return false;
        }
        match nav {
            Nav::Back | Nav::Stop if self.back.get() => {
                self.give_up(Next::Back);
                if !self.step_off(webview) {
                    // SAFETY: a live COM object.
                    let _ = unsafe { webview.Stop() };
                }
            }
            Nav::Stop => return self.sent.borrow().is_none() && self.mine.borrow().is_none(),
            Nav::Reload if shows && !self.waits() => {
                let (sent, mine) = (self.sent.take(), self.mine.borrow().clone());
                if let Some(url) = sent {
                    self.give_up(Next::Go(url));
                    send_over(webview, self, sink);
                } else if let Some(url) = mine {
                    self.way.set(None);
                    go_by_flare(webview, &url, true);
                }
            }
            // It goes on, there or back to the page before.
            _ => {}
        }
        true
    }
}

const EMPTY: &str = "about:blank";

/// Who sends a view over to the computer's other browser.
enum By {
    Flare,
    /// A page. `from`: where a public page may go back to with no click.
    Page {
        from: Option<String>,
    },
}

/// What a web page's handlers need to know of a linked computer's view.
#[derive(Clone)]
struct RemoteNav {
    slot: Slot,
    generation: u64,
    side: Side,
    trail: Rc<RefCell<Trail>>,
    over: Rc<Over>,
    popups: Popups,
    inbox: Rc<RefCell<VecDeque<Inbound>>>,
    sink: Sink,
}

impl RemoteNav {
    /// No pop-up is over the page, nor about to be.
    fn alone(&self) -> bool {
        self.popups
            .try_borrow()
            .is_ok_and(|b| b.counts(&self.slot).0 == 0)
    }

    /// Has `url` opened in the computer's other browser, by `pump`; `page` is the page that goes there.
    fn cross(&self, url: String, page: &str) {
        self.inbox.borrow_mut().push_back(Inbound::Cross {
            slot: self.slot.clone(),
            generation: self.generation,
            url,
            from: origin(page),
        });
        (self.sink)(WebEvent::Pump);
    }
}

impl View {
    fn kind(&self) -> EnvKind {
        match self.remote {
            Some((computer, side)) => EnvKind::Remote(computer, side),
            None => EnvKind::of(self.app.as_ref()),
        }
    }

    /// Closes every controller of the view (live or waiting for its script wall).
    fn shut(mut self) {
        self.life.end();
        if let Some(b) = self.behind.take() {
            b.view.shut();
        }
        for l in [self.live.take(), self.pending.take()]
            .into_iter()
            .flatten()
        {
            l.shut();
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.life.end();
    }
}

/// A download the browser started and is holding until it is told yes or no.
struct Download {
    slot: Slot,
    args: ICoreWebView2DownloadStartingEventArgs,
    deferral: ICoreWebView2Deferral,
}

type Downloads = Rc<RefCell<HashMap<u64, Download>>>;

/// A page's dialog the browser holds (its own dialog is off, `ScriptDialogOpening`) until the window answers. Letting it
/// go completes the deferral whatever happened: unanswered, `alert` returns, `confirm` is false, `prompt` is null and
/// the page stays (the leave-page question). So every way out (the view or pop-up closed, Flare quitting) lets the
/// page go on, and nothing ever waits for it on the UI thread.
struct HeldDialog {
    slot: Slot,
    /// The pop-up whose page asked (None: the panel's own page).
    popup: Option<u64>,
    args: HeldArgs,
    deferral: ICoreWebView2Deferral,
}

/// What a held dialog's event gave (`native_ui` holds the sign-in and Save As, rule 1781).
enum HeldArgs {
    Script(ICoreWebView2ScriptDialogOpeningEventArgs),
    /// Cancelled unless signed in: unanswered, the browser would show its own sign-in window.
    SignIn(ICoreWebView2BasicAuthenticationRequestedEventArgs, bool),
    /// Cancelled unless let through.
    SaveAs(ICoreWebView2SaveAsUIShowingEventArgs, bool),
}

impl Drop for HeldDialog {
    fn drop(&mut self) {
        // SAFETY: the event argument and its deferral are live COM objects kept since the callback.
        unsafe {
            match &self.args {
                HeldArgs::SignIn(a, false) => {
                    let _ = a.SetCancel(true);
                }
                HeldArgs::SaveAs(a, false) => {
                    let _ = a.SetCancel(true);
                }
                _ => {}
            }
            let _ = self.deferral.Complete();
        }
    }
}

type Dialogs = Rc<RefCell<HashMap<u64, HeldDialog>>>;

/// A request for a file of a mod's page, held by the browser until the worker that reads the file has
/// answered (the page's request never waits on the UI thread, rule 34).
struct PendingServe {
    slot: Slot,
    /// The page is a plugin's that holds `network`: its answer carries the networked policy.
    network: bool,
    args: ICoreWebView2WebResourceRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    webview: ICoreWebView2,
}

type Serving = Rc<RefCell<HashMap<u64, PendingServe>>>;
/// What the serve workers have read, by request id, waiting for the UI thread to hand it to the browser.
type Served = Arc<Mutex<VecDeque<(u64, Result<modserve::Served, modserve::Refused>)>>>;
/// File reads for mod pages running at once; the next request is answered 503.
const MAX_SERVE_WORKERS: usize = 8;
/// A message from a mod's page larger than this is dropped here (the bridge refuses over 1 MB itself).
const MAX_PAGE_MESSAGE: usize = 4 * 1024 * 1024;
struct State {
    /// The browsers that exist or are being made, by kind (absent: none).
    envs: HashMap<EnvKind, Env>,
    views: HashMap<Slot, View>,
    /// The last generation each slot gave a view. Kept when the view closes, so the slot's next view never
    /// has the number of one whose callbacks may still arrive (one small entry per slot ever used).
    generations: HashMap<Slot, u64>,
}

pub struct WebHost {
    parent: crate::backend::Parent,
    data_dir: PathBuf,
    sink: Sink,
    runtime: RuntimeCheck,
    virtual_hosts: Vec<(String, PathBuf)>,
    without_webrtc_script: bool,
    limits: Option<Arc<flare_mods::limit::Limits>>,
    state: State,
    inbox: Rc<RefCell<VecDeque<Inbound>>>,
    filter: Rc<RefCell<Option<KeyFilter>>>,
    /// The chat's own key question (`set_chat_key_filter`).
    chat_filter: Rc<RefCell<Option<KeyFilter>>>,
    /// The chat's document, served from memory.
    chat_doc: Rc<RefCell<Arc<str>>>,
    downloads: Downloads,
    download_seq: Rc<Cell<u64>>,
    serving: Serving,
    serve_seq: Rc<Cell<u64>>,
    served: Served,
    serve_live: Arc<AtomicUsize>,
    /// The web panels' pop-ups: requests waiting for their view and, per panel, the open ones (rules 249, 250).
    popups: Popups,
    /// The pages' dialogs waiting for the window's answer, by id.
    dialogs: Dialogs,
    dialog_seq: Rc<Cell<u64>>,
    /// The tabs whose panel may show the browser's own file picker now (the person's page on screen, rule 1781).
    native_on: Rc<RefCell<HashSet<String>>>,
    /// The linked computers whose browsers were asked for: their proxies.
    remotes: HashMap<Computer, RemoteBrowser>,
    /// The frames with a process of their own, per view (a panel's page or its pop-up), for the file picker.
    frame_sessions: RefCell<HashMap<(Slot, Option<u64>), native_ui::FrameSessions>>,
}

/// Makes a controller on the apps' own private profile (nothing shared with the web panel: no
/// cookies, cache or storage, and nothing kept on disk). A runtime too old to have profiles is an error:
/// a mini-app is never put on the web panel's profile instead.
fn create_app_controller(
    env: &ICoreWebView2Environment,
    parent: HWND,
    handler: &ICoreWebView2CreateCoreWebView2ControllerCompletedHandler,
    module: Option<&str>,
) -> windows::core::Result<()> {
    let e10 = env.cast::<ICoreWebView2Environment10>().map_err(|_| {
        windows::core::Error::new(
            windows::Win32::Foundation::E_NOINTERFACE,
            "this WebView2 Runtime is too old to keep a mini-app apart",
        )
    })?;
    // A mod has a profile of its own that keeps its storage between runs (its notes); a mini-app's is private
    // and keeps nothing. Neither is the web panel's, and neither is Edge's.
    let name = wide(&module.map_or_else(|| app::PROFILE_NAME.to_string(), modview::profile_name));
    // SAFETY: `e10`, the options and the handler are live COM objects on this thread; `name` is
    // NUL-terminated and outlives the call.
    unsafe {
        let options = e10.CreateCoreWebView2ControllerOptions()?;
        options.SetProfileName(PCWSTR(name.as_ptr()))?;
        options.SetIsInPrivateModeEnabled(module.is_none())?;
        e10.CreateCoreWebView2ControllerWithOptions(parent, &options, handler)
    }
}

fn to_rect(r: PhysRect) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

fn from_rect(r: RECT) -> PhysRect {
    PhysRect {
        x: r.left,
        y: r.top,
        w: r.right - r.left,
        h: r.bottom - r.top,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A string out of a COM `PWSTR` getter.
fn get_string(f: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>) -> String {
    let mut p = PWSTR::null();
    match f(&mut p) {
        Ok(()) => take_pwstr(p),
        Err(_) => String::new(),
    }
}

fn get_bool(f: impl FnOnce(*mut BOOL) -> windows::core::Result<()>) -> bool {
    let mut b = BOOL(0);
    f(&mut b).is_ok() && b.as_bool()
}

/// Is this modifier down in the thread's message queue now.
fn modifier_down(vk: i32) -> bool {
    // SAFETY: GetKeyState takes a plain key code and reads the calling thread's key state.
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(vk) < 0 }
}

fn read_stream(stream: &IStream) -> Option<Vec<u8>> {
    // SAFETY: `stream` is a live memory stream; `st` and `read` are valid out values and `buf` is as
    // long as the `cb` passed to Read.
    unsafe {
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut st = STATSTG::default();
        stream.Stat(&mut st, STATFLAG_NONAME).ok()?;
        let len = usize::try_from(st.cbSize).ok()?;
        if len == 0 || len > STILL_MAX {
            return None;
        }
        let mut buf = vec![0u8; len];
        let mut read = 0u32;
        let cb = u32::try_from(len).ok()?;
        stream
            .Read(buf.as_mut_ptr().cast(), cb, Some(&mut read))
            .ok()
            .ok()?;
        buf.truncate(read as usize);
        Some(buf)
    }
}

impl WebHost {
    pub fn new(cfg: HostConfig) -> Self {
        // Winit has made this thread a single-threaded apartment already; this only makes sure
        // (S_FALSE, already done, is fine; a thread that is something else fails at the first view).
        // SAFETY: plain COM initialisation of the calling thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            parent: cfg.parent,
            data_dir: cfg.data_dir,
            sink: cfg.sink,
            runtime: cfg.runtime,
            virtual_hosts: cfg.virtual_hosts,
            without_webrtc_script: cfg.without_webrtc_script,
            limits: cfg.limits,
            state: State {
                envs: HashMap::new(),
                views: HashMap::new(),
                generations: HashMap::new(),
            },
            inbox: Rc::new(RefCell::new(VecDeque::new())),
            filter: Rc::new(RefCell::new(None)),
            chat_filter: Rc::default(),
            chat_doc: Rc::new(RefCell::new(Arc::from(""))),
            downloads: Rc::new(RefCell::new(HashMap::new())),
            download_seq: Rc::new(Cell::new(0)),
            serving: Rc::new(RefCell::new(HashMap::new())),
            serve_seq: Rc::new(Cell::new(0)),
            served: Arc::new(Mutex::new(VecDeque::new())),
            serve_live: Arc::new(AtomicUsize::new(0)),
            popups: Rc::default(),
            dialogs: Rc::default(),
            dialog_seq: Rc::new(Cell::new(0)),
            native_on: Rc::default(),
            remotes: HashMap::new(),
            frame_sessions: RefCell::default(),
        }
    }

    /// The page's dialogs are told to the window and held for its answer (`WebEvent::Dialog`, `answer_dialog`): the
    /// browser's own are off, since WebView2 shows them as a window owned by Flare's that disables it and sits wherever
    /// the view is, off the screen when the agent's page is parked (Max, 2026-12-19). `popup` names a pop-up's page.
    fn hold_dialogs(&self, webview: &ICoreWebView2, slot: &Slot, popup: Option<u64>) {
        // SAFETY: `webview` is live; settings are plain flags.
        unsafe {
            if let Ok(s) = webview.Settings() {
                let _ = s.SetAreDefaultScriptDialogsEnabled(false);
            }
        }
        let (sink, held_slot) = (self.view_sink(slot), slot.clone());
        let (held, seq) = (Rc::clone(&self.dialogs), Rc::clone(&self.dialog_seq));
        let book = Rc::clone(&self.popups);
        let h = ScriptDialogOpeningEventHandler::create(Box::new(move |w, args| {
            let Some(args) = args else { return Ok(()) };
            // A closed view's late dialog is dismissed: nobody would ever let go of it (rules 1781, 1787).
            if !view_heard(&sink, popup, &book) {
                return Ok(());
            }
            // The page script asking Flare to print or for a file (`native_ui`): answered at once, never held.
            if let Some(kind) = native_ui::marked_ask(&args) {
                // SAFETY: `w` is the live sender of this callback.
                let uri = w
                    .map(|w| unsafe { get_string(|p| w.Source(p)) })
                    .unwrap_or_default();
                sink.send(|tab| WebEvent::Withheld {
                    tab,
                    kind,
                    site: site_of(&uri),
                    popup,
                });
                return Ok(());
            }
            // SAFETY: `args` is the live argument of this callback.
            let Ok(deferral) = (unsafe { args.GetDeferral() }) else {
                // No way to wait for the answer: dismissed at once (the handler returns without accepting).
                return Ok(());
            };
            let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND(0);
            // SAFETY: as above.
            let (message, default, uri) = unsafe {
                let _ = args.Kind(&mut kind);
                (
                    get_string(|p| args.Message(p)),
                    get_string(|p| args.DefaultText(p)),
                    get_string(|p| args.Uri(p)),
                )
            };
            let kind = match kind {
                COREWEBVIEW2_SCRIPT_DIALOG_KIND_CONFIRM => DialogKind::Confirm,
                COREWEBVIEW2_SCRIPT_DIALOG_KIND_PROMPT => DialogKind::Prompt,
                COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD => DialogKind::Leave,
                _ => DialogKind::Alert,
            };
            seq.set(seq.get() + 1);
            let id = seq.get();
            held.borrow_mut().insert(
                id,
                HeldDialog {
                    slot: held_slot.clone(),
                    popup,
                    args: HeldArgs::Script(args.clone()),
                    deferral,
                },
            );
            sink.send(|tab| WebEvent::Dialog {
                tab,
                id,
                kind,
                message,
                default,
                site: site_of(&uri),
            });
            Ok(())
        }));
        let mut token = 0i64;
        // SAFETY: `webview` and the handler are live COM objects; `token` is a valid out value.
        if unsafe { webview.add_ScriptDialogOpening(&h, &mut token) }.is_err() {
            log::warn!("a page's dialogs could not be held; they are dismissed");
        }
    }

    /// Lets go of the held dialogs `gone` picks, unanswered (the page goes on), and tells the window each is over.
    fn drop_dialogs(&self, gone: impl Fn(&HeldDialog) -> bool) {
        let ended: Vec<(u64, HeldDialog)> = {
            let mut d = self.dialogs.borrow_mut();
            let ids: Vec<u64> = d
                .iter()
                .filter(|(_, h)| gone(h))
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter()
                .filter_map(|id| d.remove(&id).map(|h| (id, h)))
                .collect()
        };
        for (id, h) in ended {
            let slot = h.slot.clone();
            drop(h);
            ViewSink::new(&self.sink, &slot).send(|tab| WebEvent::DialogGone { tab, id });
        }
    }

    /// Ends the downloads still waiting for a yes (all of them, or the slot's): none is saved.
    fn cancel_downloads(&self, slot: Option<&Slot>) {
        let ids: Vec<u64> = self
            .downloads
            .borrow()
            .iter()
            .filter(|(_, d)| slot.is_none_or(|s| d.slot == *s))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.finish_download(id, false);
        }
    }

    fn finish_download(&self, id: u64, save: bool) {
        let Some(d) = self.downloads.borrow_mut().remove(&id) else {
            return;
        };
        // SAFETY: the event argument and its deferral are live COM objects kept since the callback;
        // the browser saves to its proposed path in Downloads unless this is cancelled.
        unsafe {
            if !save {
                let _ = d.args.SetCancel(true);
            }
            let _ = d.deferral.Complete();
        }
    }

    /// The slot's view cannot be made: nothing of it is kept (a later open tries again, so a runtime
    /// installed meanwhile is found), and the window is told why.
    fn fail(&mut self, slot: &Slot, why: &str, missing_runtime: bool) {
        self.let_go_dialogs(slot);
        if let Some(view) = self.state.views.remove(slot) {
            let kind = view.kind();
            // A controller still waiting for its script wall (a start that ran out of time) is closed, not dropped.
            view.shut();
            // The browser it was being made in is not kept for reuse: the next page gets a fresh one.
            if let Some(Env::Ready(e)) = self.state.envs.get_mut(&kind) {
                e.spoiled = true;
            }
        }
        ViewSink::new(&self.sink, slot).send(|tab| WebEvent::Failed {
            tab,
            why: why.to_string(),
            missing_runtime,
        });
        // A browser left with no view is let go now, not when some later view closes.
        self.drop_idle_envs();
    }

    /// Where the handlers of the slot's view send: tied to that view's life, so they go quiet when it ends.
    fn view_sink(&self, slot: &Slot) -> ViewSink {
        match self.state.views.get(slot) {
            Some(v) => ViewSink::of_view(&self.sink, slot, &v.life),
            None => ViewSink::new(&self.sink, slot),
        }
    }

    /// The next generation of the slot's view.
    fn next_generation(&mut self, slot: &Slot) -> u64 {
        let g = self.state.generations.entry(slot.clone()).or_insert(0);
        *g += 1;
        *g
    }

    /// Starts the slot's browser (the first time) and, once it exists, the slot's controller. The web panel's browser
    /// kept from a moment ago is used again; a folder whose last browser is still closing waits for it (rule 1788).
    fn ensure(&mut self, slot: &Slot) {
        let Some(kind) = self.state.views.get(slot).map(View::kind) else {
            return;
        };
        match self.state.envs.get(&kind) {
            None => {
                let dir = self.dir_of(kind);
                if let Some((id, env)) = with_engines(|e| e.take(&dir)) {
                    log::info!("browser {id} ({}) used again", kind.word());
                    self.note(WebNote::engine("reuse", kind.word(), None));
                    if matches!(kind, EnvKind::Remote(..)) {
                        // Its denial of the clipboard went with the last use.
                        let since = Instant::now();
                        let attempt = id;
                        self.state
                            .envs
                            .insert(kind, Env::Creating { since, attempt });
                        self.wake_in(START_LIMIT);
                        let done = self.env_answer(kind, id, true);
                        hold_clipboard(env, self.parent(), done);
                        return;
                    }
                    self.state.envs.insert(
                        kind,
                        Env::Ready(Engine {
                            env,
                            id,
                            spoiled: false,
                            _keeper: None,
                        }),
                    );
                    self.start_controller(slot);
                    return;
                }
                if let Some(left) = with_engines(|e| e.wait_left(&dir, Instant::now())) {
                    self.note(WebNote::engine(
                        "wait",
                        kind.word(),
                        Some(left.as_millis() as u64),
                    ));
                    self.state.envs.insert(kind, Env::Waiting);
                    self.wake_in(left);
                    return;
                }
                self.check_runtime(kind);
            }
            Some(Env::Waiting | Env::Checking { .. } | Env::Creating { .. }) => {}
            Some(Env::Ready(_)) => self.start_controller(slot),
        }
    }

    /// Asks a worker whether the runtime is there; the answer comes as `WebEvent::Runtime`.
    fn check_runtime(&mut self, kind: EnvKind) {
        let (check, sink) = (Arc::clone(&self.runtime), Arc::clone(&self.sink));
        let job = move || sink(WebEvent::Runtime(check()));
        match std::thread::Builder::new()
            .name("flare-web-runtime".into())
            .spawn(job)
        {
            Ok(_) => {
                self.state.envs.insert(
                    kind,
                    Env::Checking {
                        since: Instant::now(),
                    },
                );
                self.wake_in(START_LIMIT);
            }
            Err(e) => {
                self.state.envs.remove(&kind);
                for s in self.slots_of(kind) {
                    self.fail(
                        &s,
                        &format!("the runtime check could not start: {e}"),
                        false,
                    );
                }
            }
        }
    }

    /// The user data folder of the browser of `kind`.
    fn dir_of(&self, kind: EnvKind) -> PathBuf {
        match kind {
            EnvKind::Web => self.data_dir.clone(),
            EnvKind::AppSealed => app::env_folder(&self.data_dir, false),
            EnvKind::AppNet => app::env_folder(&self.data_dir, true),
            EnvKind::Plugin => modview::env_folder(&self.data_dir),
            EnvKind::PluginNet => modview::net_env_folder(&self.data_dir),
            EnvKind::Remote(computer, side) => computer.folder(&self.data_dir, side),
            EnvKind::Chat => chatview::env_folder(&self.data_dir),
        }
    }

    /// A note for the diagnostics log about the host's browsers (no tab: the window logs it as the web panel's).
    fn note(&self, note: WebNote) {
        (self.sink)(WebEvent::Note {
            tab: String::new(),
            note,
        });
    }

    /// Has the window pump this host again after `wait` (a deadline: a start that may be overdue, a folder that may
    /// be free). A short-lived thread sleeps it out; the window's queue does the rest (rule 34).
    fn wake_in(&self, wait: Duration) {
        wake_after(&self.sink, wait);
    }

    /// A browser no view uses any more is let go: the web panel's and a linked computer's are kept for a moment, to be
    /// used again by a page opened at once (the window is not ending); any other starts closing, and its folder waits for its end.
    fn let_go(&self, kind: EnvKind, engine: Engine, keep: bool) {
        let dir = self.dir_of(kind);
        let now = Instant::now();
        if keep && matches!(kind, EnvKind::Web | EnvKind::Remote(..)) {
            self.note(WebNote::engine("keep", kind.word(), None));
            let old = with_engines(|e| e.keep(engine.id, &dir, engine.env, now));
            drop(old);
        } else {
            self.note(WebNote::engine("drop", kind.word(), None));
            with_engines(|e| e.retire(engine.id, &dir, Some(engine.env), now));
        }
        remember_sink(&self.sink);
        if let Some(due) = with_engines(|e| e.next_due()) {
            arm_sweep(due);
        }
    }

    /// Hears when the browser's processes have ended (`ICoreWebView2Environment5`): a folder that waited for them is
    /// free (rule 1788). A browser that fails under its views says so by `ProcessFailed`, never by this. An older runtime
    /// says nothing, and `EXIT_WAIT` stands in.
    fn hear_exit(&self, engine: &Engine) {
        let Ok(env5) = engine.env.cast::<ICoreWebView2Environment5>() else {
            return;
        };
        let (id, sink) = (engine.id, Arc::clone(&self.sink));
        let h = BrowserProcessExitedEventHandler::create(Box::new(move |_e, _a| {
            log::info!("browser {id}: its processes ended");
            // What it frees is released by the pump's sweep, not inside this browser's own event.
            with_engines(|e| e.exited(id));
            sink(WebEvent::Pump);
            Ok(())
        }));
        let mut token = 0i64;
        // SAFETY: `env5` and the handler are live COM objects; `token` is a valid out value.
        let _ = unsafe { env5.add_BrowserProcessExited(&h, &mut token) };
    }

    /// Handles what the browser's callbacks left for the window, in order.
    fn take_inbox(&mut self) {
        loop {
            let next = self.inbox.borrow_mut().pop_front();
            let Some(item) = next else { break };
            match item {
                // Every page of that browser is gone and the environment with them: what is left of it is closed,
                // it is let go (the next open makes a fresh one once it has ended) and each view's owner is told.
                Inbound::BrowserExited { kind, env } => self.browser_exited(kind, env),
                Inbound::Env {
                    kind,
                    attempt,
                    result,
                    again,
                } => {
                    let since = match self.state.envs.get(&kind) {
                        Some(Env::Creating { since, attempt: a }) if *a == attempt => *since,
                        _ => {
                            // Given up (past its time, or everyone left and came back): it is let go, and its
                            // folder waits for it like any other.
                            if let Ok((env, keeper)) = result {
                                let engine = Engine {
                                    env,
                                    id: attempt,
                                    spoiled: false,
                                    _keeper: keeper.map(Rc::new),
                                };
                                if !again {
                                    self.hear_exit(&engine);
                                }
                                self.let_go(kind, engine, false);
                            }
                            continue;
                        }
                    };
                    match result {
                        Ok((env, keeper)) => {
                            let engine = Engine {
                                env,
                                id: attempt,
                                spoiled: false,
                                _keeper: keeper.map(Rc::new),
                            };
                            if !again {
                                self.hear_exit(&engine);
                            }
                            self.note(WebNote::engine(
                                "ready",
                                kind.word(),
                                Some(since.elapsed().as_millis() as u64),
                            ));
                            self.state.envs.remove(&kind);
                            let slots = self.slots_of(kind);
                            if slots.is_empty() {
                                // Everyone left while it was being made.
                                self.let_go(kind, engine, true);
                                continue;
                            }
                            self.state.envs.insert(kind, Env::Ready(engine));
                            for s in slots {
                                self.start_controller(&s);
                            }
                        }
                        Err(why) => {
                            self.state.envs.remove(&kind);
                            if matches!(kind, EnvKind::Remote(..)) {
                                // The browser may have started and only its wall failed: the folder waits for it.
                                let dir = self.dir_of(kind);
                                with_engines(|e| e.retire(attempt, &dir, None, Instant::now()));
                            }
                            for s in self.slots_of(kind) {
                                self.fail(&s, &why, false);
                            }
                        }
                    }
                }
                Inbound::Script {
                    slot,
                    generation,
                    result,
                } => self.script_armed(&slot, generation, result),
                Inbound::PopupAsked(id) => self.start_popup(id),
                Inbound::PopupController { id, result } => self.adopt_popup(id, result),
                Inbound::PopupClosed(id) => self.remove_popup(id),
                Inbound::PopupMoved { id, url } => self.popup_moved(id, &url),
                Inbound::Cross {
                    slot,
                    generation,
                    url,
                    from,
                } => {
                    let current = self.state.views.get(&slot);
                    if current.is_some_and(|v| v.generation == generation) {
                        self.cross(&slot, &url, By::Page { from });
                    }
                }
                Inbound::Controller {
                    slot,
                    generation,
                    result,
                } => match result {
                    Ok(c) => self.adopt(&slot, generation, c),
                    Err(why) => {
                        let mine = self
                            .state
                            .views
                            .get(&slot)
                            .is_some_and(|v| v.generation == generation);
                        if mine {
                            self.fail(&slot, &why, false);
                        }
                    }
                },
            }
        }
    }

    /// What has run out of time: a browser start past `START_LIMIT` fails its views, so does a view whose controller
    /// never came, and a pop-up's request whose view never came is let go; a folder that waited is tried now.
    fn check_times(&mut self) {
        remember_sink(&self.sink);
        let now = Instant::now();
        let kinds: Vec<EnvKind> = self.state.envs.keys().copied().collect();
        for kind in kinds {
            match self.state.envs.get(&kind) {
                Some(Env::Waiting) => {
                    let dir = self.dir_of(kind);
                    if with_engines(|e| e.wait_left(&dir, now)).is_none() {
                        self.state.envs.remove(&kind);
                        if !self.slots_of(kind).is_empty() {
                            self.check_runtime(kind);
                        }
                    }
                }
                Some(Env::Checking { since } | Env::Creating { since, .. })
                    if start_overdue(*since, now) =>
                {
                    // A browser still being made on the folder: a retry waits for it as for one closing.
                    if let Some(Env::Creating { attempt, .. }) = self.state.envs.remove(&kind) {
                        let dir = self.dir_of(kind);
                        with_engines(|e| e.retire(attempt, &dir, None, now));
                    }
                    self.note(WebNote::engine(
                        "timeout",
                        kind.word(),
                        Some(START_LIMIT.as_millis() as u64),
                    ));
                    for s in self.slots_of(kind) {
                        self.fail(
                            &s,
                            "the browser did not start within 20 seconds; open_page tries again",
                            false,
                        );
                    }
                }
                _ => {}
            }
        }
        let late: Vec<Slot> = self
            .state
            .views
            .iter()
            .filter(|(_, v)| v.creating && v.asked.is_some_and(|at| start_overdue(at, now)))
            .map(|(s, _)| s.clone())
            .collect();
        for s in late {
            self.note(WebNote::engine(
                "timeout",
                "view",
                Some(START_LIMIT.as_millis() as u64),
            ));
            self.fail(
                &s,
                "the page's view was not made within 20 seconds; open_page tries again",
                false,
            );
        }
        // A pop-up whose view never came: its request is completed (nothing opens) and counts no more (rule 249). A
        // view that still comes is closed by `adopt_popup`.
        let late = self
            .popups
            .borrow_mut()
            .take_where(|ask| start_overdue(ask.asked, now));
        if !late.is_empty() {
            log::info!("{} pop-up view(s) were not made in time", late.len());
        }
        drop(late);
        let _ = sweep_engines();
    }

    /// The browser numbered `id` ended under its views: they are closed and told, and the browser is let go; its
    /// folder waits for its processes to end before a new one is made there (rule 1788). A word about any other
    /// browser (one already let go) changes nothing.
    fn browser_exited(&mut self, kind: EnvKind, id: u64) {
        let current = matches!(self.state.envs.get(&kind), Some(Env::Ready(e)) if e.id == id);
        if !current {
            log::info!("a late browser exit was let go (kind {})", kind.word());
            return;
        }
        let slots = self.slots_of(kind);
        for s in &slots {
            self.drop_view(s);
        }
        // A page of it that waited behind another one is gone too; the one in front goes on.
        for v in self.state.views.values_mut() {
            if v.behind.as_ref().is_some_and(|b| b.view.kind() == kind)
                && let Some(b) = v.behind.take()
            {
                b.view.shut();
            }
        }
        if let Some(Env::Ready(engine)) = self.state.envs.remove(&kind) {
            self.note(WebNote::engine("ended", kind.word(), None));
            self.let_go(kind, engine, false);
        }
        for s in slots {
            ViewSink::new(&self.sink, &s).send(|tab| WebEvent::Gone {
                tab,
                why: BROWSER_ENDED.to_string(),
            });
        }
    }

    /// The number of the browser of `kind` that exists now (0: none).
    fn engine_id(&self, kind: EnvKind) -> u64 {
        match self.state.envs.get(&kind) {
            Some(Env::Ready(e)) => e.id,
            _ => 0,
        }
    }

    /// Makes a browser of `kind` with [`env_arguments`], in a user data folder of its own. A networked kind whose proxy
    /// could not start is refused here, never made without it.
    fn start_env(&self, kind: EnvKind, attempt: u64) -> Result<(), String> {
        let arguments = match kind {
            EnvKind::Remote(computer, side) => {
                let remote = self
                    .remotes
                    .get(&computer)
                    .ok_or("the linked computer is not known")?;
                Some(remote.arguments(side))
            }
            _ => env_arguments(kind)?,
        };
        if kind != EnvKind::Web {
            seal_against_overrides()?;
        }
        let done = self.env_answer(kind, attempt, false);
        let keeper_at = matches!(kind, EnvKind::Remote(..)).then(|| self.parent());
        let handler =
            CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |err, env| {
                let result = match err {
                    Ok(()) => env.ok_or_else(|| "the browser gave no environment".to_string()),
                    Err(e) => Err(e.message()),
                };
                match (result, keeper_at) {
                    (Ok(env), Some(parent)) => hold_clipboard(env, parent, done),
                    (result, _) => done(result.map(|env| (env, None))),
                }
                Ok(())
            }));
        let dir = self.dir_of(kind);
        let folder = wide(&dir.to_string_lossy());
        let o = CoreWebView2EnvironmentOptions::default();
        // SAFETY: the options object is ours alone and not yet shared with the loader.
        unsafe {
            // Thin scrollbars over the page that fade when it is still, as Windows 11 draws them,
            // instead of the classic grey bar with arrows (2026-10-25).
            o.set_scroll_bar_style(COREWEBVIEW2_SCROLLBAR_STYLE_FLUENT_OVERLAY);
            if let Some(arguments) = arguments {
                o.set_additional_browser_arguments(arguments);
                o.set_target_compatible_browser_version(app::APP_MIN_BROWSER.to_string());
            }
        }
        let options: Option<ICoreWebView2EnvironmentOptions> = Some(o.into());
        // SAFETY: `folder` is a NUL-terminated UTF-16 string that outlives the call; the options and
        // the handler are live COM objects the loader keeps alive until it fires.
        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                // sync-ok: WebView2 objects are thread-affine to the UI STA; first open only
                PCWSTR::null(),
                PCWSTR(folder.as_ptr()),
                options.as_ref(),
                &handler,
            )
        }
        .map_err(|e| e.message())
    }

    /// Hands the browser of `kind`, or why there is none, to the window's pump.
    fn env_answer(&self, kind: EnvKind, attempt: u64, again: bool) -> EnvAnswer {
        let (inbox, sink) = (Rc::clone(&self.inbox), Arc::clone(&self.sink));
        Box::new(move |result| {
            inbox.borrow_mut().push_back(Inbound::Env {
                kind,
                attempt,
                result,
                again,
            });
            sink(WebEvent::Pump);
        })
    }

    /// The slots whose view runs in the browser of `kind`.
    fn slots_of(&self, kind: EnvKind) -> Vec<Slot> {
        self.state
            .views
            .iter()
            .filter(|(_, v)| v.kind() == kind)
            .map(|(s, _)| s.clone())
            .collect()
    }

    /// Lets go of the browsers no view uses any more: the web panel's is kept a moment, the others start closing
    /// (rule 1788). One still being made is answered later and let go then.
    fn drop_idle_envs(&mut self) {
        let used: HashSet<EnvKind> = self
            .state
            .views
            .values()
            .flat_map(|v| {
                let behind = v.behind.as_ref().map(|b| b.view.kind());
                std::iter::once(v.kind()).chain(behind)
            })
            .collect();
        let idle: Vec<EnvKind> = self
            .state
            .envs
            .keys()
            .filter(|k| !used.contains(k))
            .copied()
            .collect();
        for kind in idle {
            if let Some(Env::Ready(engine)) = self.state.envs.remove(&kind) {
                let keep = !engine.spoiled;
                self.let_go(kind, engine, keep);
            }
        }
    }

    /// Flare's window; null while it has none, which every call that needs it refuses.
    fn parent(&self) -> HWND {
        HWND(self.parent.get() as *mut std::ffi::c_void)
    }

    fn start_controller(&mut self, slot: &Slot) {
        let parent = self.parent();
        let Some(view) = self.state.views.get_mut(slot) else {
            return;
        };
        let Some(Env::Ready(Engine { env, .. })) = self.state.envs.get(&view.kind()) else {
            return;
        };
        if view.creating || view.live.is_some() {
            return;
        }
        view.creating = true;
        view.asked = Some(Instant::now());
        wake_after(&self.sink, START_LIMIT);
        let (inbox, sink) = (Rc::clone(&self.inbox), Arc::clone(&self.sink));
        let (held_slot, generation) = (slot.clone(), view.generation);
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |err, controller| {
                let result = match err {
                    Ok(()) => controller.ok_or_else(|| "the browser gave no view".to_string()),
                    Err(e) => Err(e.message()),
                };
                inbox.borrow_mut().push_back(Inbound::Controller {
                    slot: held_slot.clone(),
                    generation,
                    result,
                });
                sink(WebEvent::Pump);
                Ok(())
            },
        ));
        let is_app = view.app.is_some();
        let module = view
            .app
            .as_ref()
            .and_then(|a| a.module.as_ref())
            .map(|m| m.id.clone());
        // SAFETY: `parent` is Flare's own live window on this thread; the handler is a live COM object.
        // sync-ok: WebView2 objects are thread-affine to the UI STA; one call per web panel
        let r = if is_app {
            create_app_controller(env, parent, &handler, module.as_deref())
        } else {
            // SAFETY: as above.
            // sync-ok: WebView2 objects are thread-affine to the UI STA; one call per web panel
            unsafe { env.CreateCoreWebView2Controller(parent, &handler) }
        };
        if let Err(e) = r {
            let why = e.message();
            self.fail(slot, &why, false);
        }
    }

    /// A controller arrived: set it up and send it where it was asked to go.
    fn adopt(&mut self, slot: &Slot, generation: u64, controller: ICoreWebView2Controller) {
        let current = self
            .state
            .views
            .get(slot)
            .is_some_and(|v| v.generation == generation);
        if !current {
            // The panel closed (or reopened) while the browser was making this one.
            // SAFETY: closing a controller we own.
            let _ = unsafe { controller.Close() };
            return;
        }
        let app = self.state.views.get(slot).and_then(|v| v.app.clone());
        match self.configure(slot, generation, &controller, app.as_ref()) {
            Ok((webview, hooks)) => {
                let sink = self.view_sink(slot);
                let Some(view) = self.state.views.get_mut(slot) else {
                    return;
                };
                let live = Live::new(controller, webview, hooks, view.remote.is_some());
                if app.is_some() {
                    // A mini-app does not navigate until its script wall is confirmed
                    // (`Inbound::Script`): the page is never loaded without it.
                    view.pending = Some(live);
                } else {
                    view.creating = false;
                    Self::go_live(view, live, sink);
                    ViewSink::new(&self.sink, slot).send(|tab| WebEvent::Ready { tab });
                }
            }
            Err(why) => {
                self.let_go_dialogs(slot);
                // SAFETY: closing a controller we own.
                let _ = unsafe { controller.Close() };
                self.fail(slot, &why, false);
            }
        }
    }

    /// Puts the view where it was asked to be and sends it to its address.
    fn go_live(view: &mut View, live: Live, sink: ViewSink) {
        live.place(view.bounds, view.visible);
        // The page's size and colours are in before its first document.
        for (method, params) in emulation_calls(PageAsk::default(), view.page.get(), false) {
            native_ui::cdp_quiet(&live.webview, None, method, &params.to_string());
        }
        // A page led here: the view's first, empty page sends it on.
        if view.over.empty.get() {
            send_over(&live.webview, &view.over, sink);
        } else {
            go_by_flare(&live.webview, &view.url, view.remote.is_some());
        }
        view.live = Some(live);
    }

    /// The script wall of a mini-app's view came back: on success the view goes live and navigates, on
    /// an error it fails (there is no fallback to a page without the wall).
    fn script_armed(&mut self, slot: &Slot, generation: u64, result: Result<(), String>) {
        let current = self
            .state
            .views
            .get(slot)
            .is_some_and(|v| v.generation == generation && v.pending.is_some());
        if !current {
            return;
        }
        match result {
            Ok(()) => {
                let sink = self.view_sink(slot);
                let Some(view) = self.state.views.get_mut(slot) else {
                    return;
                };
                let Some(live) = view.pending.take() else {
                    return;
                };
                view.creating = false;
                Self::go_live(view, live, sink);
                ViewSink::new(&self.sink, slot).send(|tab| WebEvent::Ready { tab });
            }
            Err(why) => {
                self.let_go_dialogs(slot);
                if let Some(v) = self.state.views.remove(slot) {
                    v.shut();
                }
                self.fail(slot, &format!("the mini-app's script wall: {why}"), false);
            }
        }
    }

    /// Settings and every handler of one view. The handlers hold the sink and the view's slot and
    /// nothing of the host. A mod's or plugin's view gets its walls from `seal_plugin_view`; the web
    /// panel's and a mini-app's are set here and in `configure_app` as they always were.
    fn configure(
        &self,
        slot: &Slot,
        generation: u64,
        controller: &ICoreWebView2Controller,
        app: Option<&AppSpec>,
    ) -> Result<(ICoreWebView2, Vec<(Hook, i64)>), String> {
        // SAFETY: `controller` is a live COM object.
        let webview = unsafe { controller.CoreWebView2() }
            .map_err(|x| format!("the page: {}", x.message()))?;
        // The chat's page has a plugin's walls and its own channel.
        let chat = app.is_some_and(chatview::is_chat);
        let plugin = chat || app.is_some_and(|a| a.module.is_some());
        let remote = self.remote_nav(slot);
        // SAFETY: `webview` is live; settings are plain flags.
        unsafe {
            if let Ok(s) = webview.Settings() {
                // A page cannot talk to the app, except a mod's page, over the bridge (`window.flare`), and the chat's.
                let _ = s.SetIsWebMessageEnabled(plugin);
                let _ = s.SetAreHostObjectsAllowed(false);
                if app.is_some() && !plugin {
                    // A mini-app is a page of the agent's: no developer tools of the person's to poke
                    // at it with, no status bar of links (the agent's calls go through the controller).
                    let _ = s.SetAreDevToolsEnabled(false);
                    let _ = s.SetIsStatusBarEnabled(false);
                }
                // The web panel is the person's browser: it offers to save a password and fills in saved ones and
                // forms, in its own folder (2026-10-28). A mini-app's or a plugin's page gets neither, and so does a
                // linked computer's: its agent sees and uses that page.
                if let Ok(s4) = s.cast::<ICoreWebView2Settings4>() {
                    let fills = app.is_none() && remote.is_none();
                    let _ = s4.SetIsPasswordAutosaveEnabled(fills);
                    let _ = s4.SetIsGeneralAutofillEnabled(fills);
                }
            }
        }
        if let Some(r) = &remote {
            self.guard_remote(&webview, r)?;
        }
        if let Some(a) = app {
            self.configure_app(&webview, a, slot, generation)?;
            if plugin {
                let seal = if chat {
                    chat_seal()
                } else {
                    plugin_seal(slot.kind)
                };
                self.seal_plugin_view(&webview, a, slot, seal)?;
                if chat {
                    // Ctrl and the wheel change nothing either: the app gives the text size.
                    // SAFETY: `webview` is live; the setting is a plain flag.
                    unsafe {
                        if let Ok(s) = webview.Settings() {
                            let _ = s.SetIsZoomControlEnabled(false);
                        }
                    }
                }
            }
        }
        // The web panel's and a mini-app's dialogs are the window's to show or the agent's to answer, never the
        // browser's own window (a plugin's are dismissed by its seal).
        if !plugin {
            self.hold_dialogs(&webview, slot, None);
        }
        // The browser's other windows (sign-in, certificate, file picker, print, Save As) are Flare's to allow.
        self.guard_native_ui(&webview, slot, None);
        for (host, folder) in &self.virtual_hosts {
            if let Ok(w3) = webview.cast::<ICoreWebView2_3>() {
                let (h, f) = (wide(host), wide(&folder.to_string_lossy()));
                // SAFETY: both strings are NUL-terminated and outlive the call.
                let _ = unsafe {
                    w3.SetVirtualHostNameToFolderMapping(
                        PCWSTR(h.as_ptr()),
                        PCWSTR(f.as_ptr()),
                        COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
                    )
                };
            }
        }
        let mut token = 0i64;
        let mut hooks: Vec<(Hook, i64)> = Vec::new();
        // The plain web panel's page events (the chain of sites, a failed load, a certificate error) are noted for
        // the diagnostics log (rule 247); a mini-app's and a plugin's pages are Flare's own and say only refusals,
        // permissions, pop-ups and process failures.
        let page_log = app.is_none();
        // The navigation that began last (its number, its address and the page it left): a failed load names
        // where it was going and where it came from.
        let started: Rc<RefCell<Option<(u64, String, String)>>> = Rc::default();
        // The web panel's app links (rule 252): its navigations, its new-window requests and the browser's launch share
        // one memory, so a link the browser tells twice is asked about once. A mini-app's and a plugin's open nothing.
        let app_links = app
            .is_none()
            .then(|| AppLinks::new(self.view_sink(slot), remote.is_none()));
        let over = remote
            .as_ref()
            .map_or_else(Rc::default, |r| Rc::clone(&r.over));
        // The navigation that was stopped to go on in the linked computer's other browser: its end is no failed load.
        let left: Rc<Cell<Option<u64>>> = Rc::default();
        // The step in the history to an empty page, which goes on to the page behind it.
        let past: Rc<Cell<Option<u64>>> = Rc::default();

        // ---- navigation ----
        {
            let sink = self.view_sink(slot);
            // A mini-app's view may only show its own page; a web panel's, any http or https address.
            let app_url = app.map(|a| a.url.clone());
            // A mod's view may only go to its own host (any path of it).
            let mod_host = app.filter(|a| a.module.is_some()).map(|a| a.host.clone());
            let started = Rc::clone(&started);
            let links = app_links.clone();
            let remote_view = remote.is_some();
            let (remote, left, past) = (remote.clone(), Rc::clone(&left), Rc::clone(&past));
            let h = NavigationStartingEventHandler::create(Box::new(move |w, args| {
                let Some(args) = args else { return Ok(()) };
                // SAFETY: `args` is the live event argument of this callback.
                let uri = get_string(|p| unsafe { args.Uri(p) });
                // The page the navigation leaves (the address only changes once the new one commits).
                // SAFETY: `w` is the live sender of this callback.
                let from = w
                    .map(|w| get_string(|p| unsafe { w.Source(p) }))
                    .unwrap_or_default();
                let (mut allowed, mut why) = match (&mod_host, &app_url) {
                    (Some(h), _) => (modview::nav_allowed(&uri, h), "not-its-host"),
                    (None, Some(u)) => (app::nav_allowed(&uri, u), "not-its-page"),
                    // The web panel: a web address, or a blob the page made itself (rule 253).
                    (None, None) => (navigation_allowed(&uri) || own_blob(&uri, &from), "scheme"),
                };
                // A link to an app is stopped here and the window asks the person (rule 252); the browser never
                // launches it.
                if !allowed && links.as_ref().is_some_and(|l| l.offer(&uri, &from)) {
                    // SAFETY: as above.
                    let _ = unsafe { args.SetCancel(true) };
                    return Ok(());
                }
                let mut nav = 0u64;
                // SAFETY: as above.
                let _ = unsafe { args.NavigationId(&mut nav) };
                if let Some(r) = &remote
                    && r.over.hides(&uri)
                {
                    r.over.nav.set(Some(nav));
                    return Ok(());
                }
                if let Some(r) = &remote {
                    if r.over.hides(&from) {
                        r.over.way.set(Some(nav));
                    } else if uri == EMPTY
                        && is_kind(&args, COREWEBVIEW2_NAVIGATION_KIND_BACK_OR_FORWARD)
                    {
                        // An empty page that Flare went on from is no page of the person's.
                        // SAFETY: as above.
                        let _ = unsafe { args.SetCancel(true) };
                        past.set(Some(nav));
                        return Ok(());
                    }
                }
                if allowed && let Some(r) = &remote {
                    // SAFETY: as above.
                    let (user, redirected) = unsafe {
                        (
                            get_bool(|b| args.IsUserInitiated(b)),
                            get_bool(|b| args.IsRedirected(b)),
                        )
                    };
                    let going = Going {
                        nav,
                        from: &from,
                        to: &uri,
                        start: match new_page(&args) {
                            false => Start::Again,
                            true if user => Start::Click,
                            true => Start::Itself,
                        },
                        redirected,
                        alone: r.alone(),
                    };
                    let goes = r.trail.borrow_mut().goes(r.side, going);
                    match goes {
                        Crossing::Stay => {}
                        Crossing::Cross => {
                            // SAFETY: as above.
                            let _ = unsafe { args.SetCancel(true) };
                            left.set(Some(nav));
                            // A server that sends the person on is where they come from, not the page before it.
                            let page = match started.borrow().as_ref() {
                                Some((n, to, _)) if redirected && *n == nav => to.clone(),
                                _ => from,
                            };
                            r.cross(uri, &page);
                            return Ok(());
                        }
                        Crossing::Refuse => (allowed, why) = (false, "public-to-host"),
                    }
                }
                if allowed {
                    if page_log {
                        sink.send(|tab| WebEvent::Note {
                            tab,
                            note: WebNote::new(NoteKind::Nav, &uri, &from),
                        });
                        *started.borrow_mut() = Some((nav, uri.clone(), from));
                    }
                    sink.send(|tab| WebEvent::Loading { tab, url: uri, nav });
                } else {
                    // SAFETY: as above.
                    let _ = unsafe { args.SetCancel(true) };
                    sink.send(|tab| WebEvent::Note {
                        tab,
                        note: WebNote::new(NoteKind::NavRefused, &uri, &from).detail(why),
                    });
                    sink.send(|tab| WebEvent::Refused { tab, url: uri });
                }
                Ok(())
            }));
            // SAFETY: `webview` and the handler are live COM objects; `token` is a valid out value.
            match unsafe { webview.add_NavigationStarting(&h, &mut token) } {
                Ok(()) => hooks.push((Hook::NavStarting, token)),
                Err(e) if remote_view => {
                    return Err(format!("the page's addresses: {}", e.message()));
                }
                Err(_) => {}
            }
        }
        {
            let sink = self.view_sink(slot);
            let (started, left, over) = (Rc::clone(&started), Rc::clone(&left), Rc::clone(&over));
            let h = NavigationCompletedEventHandler::create(Box::new(move |w, args| {
                let (Some(w), Some(args)) = (w, args) else {
                    return Ok(());
                };
                let mut st = COREWEBVIEW2_WEB_ERROR_STATUS(0);
                let mut nav = 0u64;
                // SAFETY: both are the live arguments of this callback.
                let (mut url, ok) = unsafe {
                    let _ = args.WebErrorStatus(&mut st);
                    let _ = args.NavigationId(&mut nav);
                    (get_string(|p| w.Source(p)), get_bool(|b| args.IsSuccess(b)))
                };
                if left.get() == Some(nav) {
                    left.set(None);
                    return Ok(());
                }
                if over.nav.get() == Some(nav) {
                    over.nav.set(None);
                    // The answer to Flare's asking for it can come before the view says that it is there.
                    if matches!(*over.next.borrow(), Next::Back) {
                        over.step_off(&w);
                    }
                    return Ok(());
                }
                if past.get() == Some(nav) {
                    past.set(None);
                    step_past(&w);
                    return Ok(());
                }
                if over.hides(&url) {
                    // The end of a page that the empty one took the place of, or of a way that another one ended.
                    if over.way.get() != Some(nav) {
                        return Ok(());
                    }
                    // The address showed no page (a file, an answer with nothing in it): the page before is there again.
                    over.step_off(&w);
                    if let Some((_, to, _)) = started.borrow().as_ref() {
                        url = to.clone();
                    }
                }
                if page_log && load_failure_logged(ok, st.0) {
                    let (to, from) = match started.borrow().as_ref() {
                        Some((n, to, from)) if *n == nav => (to.clone(), from.clone()),
                        _ => (url.clone(), String::new()),
                    };
                    let mut note =
                        WebNote::new(NoteKind::LoadFailed, &to, &from).detail(web_error_name(st.0));
                    // The server's own answer, when it gave one (rule 1790): a newer interface's.
                    if let Ok(a2) = args.cast::<ICoreWebView2NavigationCompletedEventArgs2>() {
                        let mut http = 0i32;
                        // SAFETY: `a2` is the live argument of this callback.
                        if unsafe { a2.HttpStatusCode(&mut http) }.is_ok() {
                            note = note.http(http);
                        }
                    }
                    sink.send(|tab| WebEvent::Note { tab, note });
                }
                // A new document clears the title (`WebEvent::Url`); one whose title is the same as the last page's
                // raises no change, so the title is read again once a load has succeeded. Not after a failed one:
                // a sound file "fails" (its stream is handed to the player) and still reports the last page's title.
                if ok {
                    // SAFETY: `w` is the live sender of this callback.
                    let title = get_string(|p| unsafe { w.DocumentTitle(p) });
                    sink.send(|tab| WebEvent::Title { tab, title });
                }
                sink.send(|tab| WebEvent::Loaded {
                    tab,
                    url,
                    ok,
                    status: st.0.to_string(),
                    nav,
                });
                Ok(())
            }));
            // SAFETY: as above.
            if unsafe { webview.add_NavigationCompleted(&h, &mut token) }.is_ok() {
                hooks.push((Hook::NavCompleted, token));
            }
        }
        {
            let (sink, over) = (self.view_sink(slot), Rc::clone(&over));
            let h = SourceChangedEventHandler::create(Box::new(move |w, args| {
                let Some(w) = w else { return Ok(()) };
                // SAFETY: `w` and `args` are the live arguments of this callback.
                let url = get_string(|p| unsafe { w.Source(p) });
                if over.hides(&url) {
                    return Ok(());
                }
                // The page that the empty one led to, or that was there before it. Until the empty one is there, the
                // page that it replaces is.
                if !over.waits() {
                    over.empty.set(false);
                    over.back.set(false);
                }
                // A change inside the same document raises no navigation: a waiting call hears of it here.
                // SAFETY: as above, `args` is live for the whole callback.
                let new_document = args
                    .as_ref()
                    .is_none_or(|a| get_bool(|b| unsafe { a.IsNewDocument(b) }));
                if new_document {
                    sink.send(|tab| WebEvent::Url { tab, url });
                } else {
                    sink.send(|tab| WebEvent::SameDocument { tab, url });
                }
                Ok(())
            }));
            // SAFETY: as above.
            if unsafe { webview.add_SourceChanged(&h, &mut token) }.is_ok() {
                hooks.push((Hook::Source, token));
            }
        }
        {
            let sink = self.view_sink(slot);
            // The linked computer's page behind this one is one step back from its first.
            let waits = self
                .state
                .views
                .get(slot)
                .is_some_and(|v| v.behind.is_some());
            let h = HistoryChangedEventHandler::create(Box::new(move |w, _args| {
                let Some(w) = w else { return Ok(()) };
                // SAFETY: `w` is the live sender of this callback.
                let (can_back, can_forward) = unsafe {
                    (
                        waits || get_bool(|b| w.CanGoBack(b)),
                        get_bool(|b| w.CanGoForward(b)),
                    )
                };
                sink.send(|tab| WebEvent::History {
                    tab,
                    can_back,
                    can_forward,
                });
                Ok(())
            }));
            // SAFETY: as above.
            if unsafe { webview.add_HistoryChanged(&h, &mut token) }.is_ok() {
                hooks.push((Hook::History, token));
            }
        }
        {
            let (sink, over) = (self.view_sink(slot), Rc::clone(&over));
            let h = DocumentTitleChangedEventHandler::create(Box::new(move |w, _args| {
                let Some(w) = w else { return Ok(()) };
                // SAFETY: `w` is the live sender of this callback.
                if over.hides(&get_string(|p| unsafe { w.Source(p) })) {
                    return Ok(());
                }
                // SAFETY: `w` is the live sender of this callback.
                let title = get_string(|p| unsafe { w.DocumentTitle(p) });
                sink.send(|tab| WebEvent::Title { tab, title });
                Ok(())
            }));
            // SAFETY: as above.
            if unsafe { webview.add_DocumentTitleChanged(&h, &mut token) }.is_ok() {
                hooks.push((Hook::Title, token));
            }
        }
        if !plugin {
            if app.is_none() {
                // The web panel: a pop-up after the person's click, a plain new-tab link in this panel, the rest
                // nothing (rule 249). An app link is asked about, and the browser's own launch is the backstop that
                // asks too and never opens anything itself (rule 252).
                let links = app_links
                    .clone()
                    .unwrap_or_else(|| AppLinks::new(self.view_sink(slot), false));
                take_new_windows(&webview, self.popup_ctx(slot), links.clone())?;
                ask_external_uris(&webview, links, true);
            } else {
                // A mini-app's links open nowhere: it is one page, and the browser panel is the person's to
                // point somewhere.
                refuse_new_windows(&webview, self.view_sink(slot));
            }
            deny_permissions(&webview, self.view_sink(slot));
        }
        if page_log {
            log_cert_errors(&webview, self.view_sink(slot));
        }
        {
            let (sink, inbox) = (Arc::clone(&self.sink), Rc::clone(&self.inbox));
            let events = self.view_sink(slot);
            let env_kind = self.kind_of(slot);
            // The browser this view runs in: its end is told by its number, so a late one never ends the next.
            let env_id = self.engine_id(env_kind);
            let h = ProcessFailedEventHandler::create(Box::new(move |w, args| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(-1);
                // A view that was closed or replaced says nothing more (rule 1787). One that waits behind another says
                // only that its browser is gone.
                if !events.alive() {
                    if events.resting() {
                        if let Some(args) = &args {
                            // SAFETY: `args` is the live argument of this callback.
                            let _ = unsafe { args.ProcessFailedKind(&mut kind) };
                        }
                        if matches!(failure_of_kind(kind.0), Failure::Browser) {
                            inbox.borrow_mut().push_back(Inbound::BrowserExited {
                                kind: env_kind,
                                env: env_id,
                            });
                            sink(WebEvent::Pump);
                        }
                    }
                    return Ok(());
                }
                let mut failure = None;
                let mut what = String::new();
                if let Some(args) = &args {
                    // SAFETY: `args` is the live argument of this callback.
                    let _ = unsafe { args.ProcessFailedKind(&mut kind) };
                    // The reason and exit code are a newer interface's: an older Runtime says the kind only.
                    if let Ok(a2) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                        let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON(-1);
                        let mut exit = 0i32;
                        // SAFETY: as above.
                        unsafe {
                            let _ = a2.Reason(&mut reason);
                            let _ = a2.ExitCode(&mut exit);
                        }
                        failure = Some((process_reason_word(reason.0), exit));
                        log::warn!(
                            "a browser process failed (kind {}, {}, exit {exit:#x})",
                            kind.0,
                            process_reason_word(reason.0)
                        );
                        // The browser's own name for the process (rule 1790), cut by `WebNote::described`.
                        // SAFETY: as above.
                        what = get_string(|p| unsafe { a2.ProcessDescription(p) });
                    }
                }
                // SAFETY: `w` is the live sender of this callback.
                let site = w
                    .map(|w| get_string(|p| unsafe { w.Source(p) }))
                    .unwrap_or_default();
                let mut note = WebNote::new(NoteKind::Process, &site, "")
                    .detail(process_word(kind.0))
                    .described(&what);
                if let Some((reason, exit)) = failure {
                    note = note.failure(reason, exit);
                }
                events.send(|tab| WebEvent::Note { tab, note });
                match failure_of_kind(kind.0) {
                    // The browser restarts it and the page keeps working.
                    Failure::Recovers => {
                        log::info!("a browser process restarted (kind {})", kind.0)
                    }
                    Failure::Page => events.send(|tab| WebEvent::Gone {
                        tab,
                        why: PAGE_ENDED.to_string(),
                    }),
                    Failure::Browser => {
                        let (r, x) = failure.unwrap_or(("unknown", 0));
                        log::warn!(
                            "browser {env_id} ({}) ended under a view: {r}, exit {x:#x}",
                            env_kind.word()
                        );
                        inbox.borrow_mut().push_back(Inbound::BrowserExited {
                            kind: env_kind,
                            env: env_id,
                        });
                        sink(WebEvent::Pump);
                    }
                }
                Ok(())
            }));
            // SAFETY: as above.
            if unsafe { webview.add_ProcessFailed(&h, &mut token) }.is_ok() {
                hooks.push((Hook::ProcessFailed, token));
            }
        }
        // `window.close()` does nothing here. A page that puts an element in full screen (a video's button) is
        // told to the app, which makes the page cover the window until the page leaves it. A linked computer's page is
        // not told of: its agent can click, and a page over the whole screen could look like Windows' own sign-in.
        {
            let sink = self.view_sink(slot);
            let h = WindowCloseRequestedEventHandler::create(Box::new(move |w, _a| {
                // SAFETY: `w` is the live sender of this callback.
                let site = w
                    .map(|w| get_string(|p| unsafe { w.Source(p) }))
                    .unwrap_or_default();
                sink.send(|tab| WebEvent::Note {
                    tab,
                    note: WebNote::new(NoteKind::CloseIgnored, &site, ""),
                });
                Ok(())
            }));
            // SAFETY: as above.
            if unsafe { webview.add_WindowCloseRequested(&h, &mut token) }.is_ok() {
                hooks.push((Hook::CloseRequested, token));
            }
        }
        if remote.is_none() {
            let sink = self.view_sink(slot);
            let h = ContainsFullScreenElementChangedEventHandler::create(Box::new(move |w, _a| {
                let Some(w) = w else { return Ok(()) };
                // SAFETY: `w` is the live sender of this callback.
                let on = unsafe { get_bool(|b| w.ContainsFullScreenElement(b)) };
                sink.send(|tab| WebEvent::FullScreen { tab, on });
                Ok(())
            }));
            // SAFETY: as above.
            if unsafe { webview.add_ContainsFullScreenElementChanged(&h, &mut token) }.is_ok() {
                hooks.push((Hook::FullScreen, token));
            }
        }
        if remote.is_some() {
            refuse_downloads(&webview, self.view_sink(slot))?;
        } else if !plugin {
            self.hold_downloads(&webview, slot)?;
        }
        self.hear_keys(controller, slot);
        Ok((webview, hooks))
    }

    /// The keys the app takes from the page (a chord, the second Escape) and the page taking or losing the keyboard,
    /// told as the panel's: a pop-up over the page says them as the page does.
    fn hear_keys(&self, controller: &ICoreWebView2Controller, slot: &Slot) {
        let mut token = 0i64;
        {
            let filter = if slot.kind == ViewKind::Chat {
                Rc::clone(&self.chat_filter)
            } else {
                Rc::clone(&self.filter)
            };
            let sink = self.view_sink(slot);
            let chat = *slot == Slot::chat();
            let h = AcceleratorKeyPressedEventHandler::create(Box::new(move |_c, args| {
                let Some(args) = args else {
                    return Err(E_POINTER.into());
                };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND(0);
                let mut vk = 0u32;
                // SAFETY: `args` is the live argument of this callback.
                unsafe {
                    let _ = args.KeyEventKind(&mut kind);
                    let _ = args.VirtualKey(&mut vk);
                }
                let down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
                if !down {
                    // Alt let go alone opens the window's menu, which Flare has none of: the next letter would go to
                    // it and be lost. The chat's page is typed in all day, so its Alt ends here.
                    if chat && vk == VK_ALT {
                        // SAFETY: as above.
                        let _ = unsafe { args.SetHandled(true) };
                    }
                    return Ok(());
                }
                let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                // SAFETY: as above; `status` is a valid out value.
                let _ = unsafe { args.PhysicalKeyStatus(&mut status) };
                let key = KeyPress {
                    vk,
                    ctrl: modifier_down(0x11),
                    shift: modifier_down(0x10),
                    alt: modifier_down(0x12),
                    down,
                    repeat: status.WasKeyDown.as_bool(),
                };
                let taken = filter.borrow().as_ref().is_some_and(|f| f(&key));
                if taken {
                    // SAFETY: as above.
                    let _ = unsafe { args.SetHandled(true) };
                    sink.send(|tab| WebEvent::Key { tab, key });
                }
                Ok(())
            }));
            // SAFETY: `controller` and the handler are live COM objects.
            let _ = unsafe { controller.add_AcceleratorKeyPressed(&h, &mut token) };
        }
        for has in [true, false] {
            let sink = self.view_sink(slot);
            let h = FocusChangedEventHandler::create(Box::new(move |_c, _a| {
                sink.send(|tab| WebEvent::Focus { tab, has });
                Ok(())
            }));
            // SAFETY: as above.
            let _ = unsafe {
                if has {
                    controller.add_GotFocus(&h, &mut token)
                } else {
                    controller.add_LostFocus(&h, &mut token)
                }
            };
        }
    }

    /// The browser the slot's view runs in (the web panel's when it has none).
    fn kind_of(&self, slot: &Slot) -> EnvKind {
        self.state.views.get(slot).map_or(EnvKind::Web, View::kind)
    }

    /// What the handlers of the slot's pages need when it is a linked computer's view.
    fn remote_nav(&self, slot: &Slot) -> Option<RemoteNav> {
        let v = self.state.views.get(slot)?;
        let (_, side) = v.remote?;
        Some(RemoteNav {
            slot: slot.clone(),
            generation: v.generation,
            side,
            trail: Rc::clone(&v.trail),
            over: Rc::clone(&v.over),
            popups: Rc::clone(&self.popups),
            inbox: Rc::clone(&self.inbox),
            sink: Arc::clone(&self.sink),
        })
    }

    /// The walls of a linked computer's page and of its pop-ups, before it goes anywhere. The browser's proxy is told
    /// which processes are the browser's: until then it takes nobody. No public frame is shown in the computer's own
    /// browser, whose proxy leads to the computer. A wall that cannot be put up means no page.
    fn guard_remote(&self, webview: &ICoreWebView2, remote: &RemoteNav) -> Result<(), String> {
        let view = self.state.views.get(&remote.slot);
        let proxy = view
            .and_then(|v| v.remote)
            .and_then(|(c, side)| self.remotes.get(&c).map(|r| r.proxy(side)))
            .ok_or("the linked computer is not known")?;
        // The two mixed up would give public pages the way to the computer.
        if proxy.side != remote.side {
            return Err("the linked computer's proxy is of the other side".into());
        }
        let mut pid = 0;
        // SAFETY: a live COM object and a valid out value.
        unsafe { webview.BrowserProcessId(&mut pid) }
            .map_err(|e| format!("the browser's process: {}", e.message()))?;
        proxy.callers.browser_is(pid);
        let script = wide(REMOTE_SCRIPT);
        let done =
            AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(())));
        // SAFETY: live COM objects; `script` is NUL-terminated and outlives the call.
        unsafe { webview.AddScriptToExecuteOnDocumentCreated(PCWSTR(script.as_ptr()), &done) }
            .map_err(|e| format!("the page's script wall: {}", e.message()))?;
        if remote.side == Side::Host {
            no_public_frames(webview, self.view_sink(&remote.slot))?;
        }
        Ok(())
    }

    /// What a web panel's request for a new window needs: where to note it, where to hold a pop-up's request and
    /// how to have its view made.
    fn popup_ctx(&self, slot: &Slot) -> PopupCtx {
        PopupCtx {
            events: self.view_sink(slot),
            slot: slot.clone(),
            book: Rc::clone(&self.popups),
            inbox: Rc::clone(&self.inbox),
            sink: Arc::clone(&self.sink),
            remote: self.remote_nav(slot),
        }
    }

    /// Settings and every handler of a pop-up's view, before the browser is handed it (`SetNewWindow`; it never
    /// navigates on its own). It is its opener's kind of view, in the same browser: the same profile, saved passwords and autofill, the
    /// permission denial and the address rule. Its downloads are cancelled at once, its own requests for a window
    /// stack on the same tab, and `window.close()` or a lost process closes it. Its page events are not the panel's:
    /// the agent's calls and the bar never hear of them (rule 250).
    fn configure_popup(
        &self,
        slot: &Slot,
        id: u64,
        controller: &ICoreWebView2Controller,
    ) -> Result<ICoreWebView2, String> {
        // SAFETY: `controller` is a live COM object.
        let webview = unsafe { controller.CoreWebView2() }
            .map_err(|x| format!("the pop-up: {}", x.message()))?;
        let remote = self.remote_nav(slot);
        // SAFETY: `webview` is live; settings are plain flags.
        unsafe {
            if let Ok(s) = webview.Settings() {
                let _ = s.SetIsWebMessageEnabled(false);
                let _ = s.SetAreHostObjectsAllowed(false);
                if let Ok(s4) = s.cast::<ICoreWebView2Settings4>() {
                    let _ = s4.SetIsPasswordAutosaveEnabled(remote.is_none());
                    let _ = s4.SetIsGeneralAutofillEnabled(remote.is_none());
                }
            }
        }
        if let Some(r) = &remote {
            self.guard_remote(&webview, r)?;
        }
        for (host, folder) in &self.virtual_hosts {
            if let Ok(w3) = webview.cast::<ICoreWebView2_3>() {
                let (h, f) = (wide(host), wide(&folder.to_string_lossy()));
                // SAFETY: both strings are NUL-terminated and outlive the call.
                let _ = unsafe {
                    w3.SetVirtualHostNameToFolderMapping(
                        PCWSTR(h.as_ptr()),
                        PCWSTR(f.as_ptr()),
                        COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
                    )
                };
            }
        }
        cancel_downloads_at_once(&webview)?;
        // A pop-up's dialogs are asked in the panel as its page's are.
        self.hold_dialogs(&webview, slot, Some(id));
        self.guard_native_ui(&webview, slot, Some(id));
        let mut token = 0i64;
        // A pop-up's app links are asked about as the panel's are (a bank's page opens its app from the pop-up), with a
        // memory of its own (rule 252).
        let links = AppLinks::new(self.view_sink(slot), remote.is_none());
        {
            let sink = self.view_sink(slot);
            // The address the pop-up began to go to last, before a page of it shows.
            let last: RefCell<String> = RefCell::default();
            let links = links.clone();
            let h = NavigationStartingEventHandler::create(Box::new(move |w, args| {
                let Some(args) = args else { return Ok(()) };
                // SAFETY: `args` and `w` are the live arguments of this callback.
                let (uri, from) = unsafe {
                    (
                        get_string(|p| args.Uri(p)),
                        w.map(|w| get_string(|p| w.Source(p))).unwrap_or_default(),
                    )
                };
                if !navigation_allowed(&uri) && !own_blob(&uri, &from) {
                    // SAFETY: as above.
                    let _ = unsafe { args.SetCancel(true) };
                    if links.offer(&uri, &from) {
                        return Ok(());
                    }
                    sink.send(|tab| WebEvent::Note {
                        tab,
                        note: WebNote::new(NoteKind::NavRefused, &uri, &from).detail("scheme"),
                    });
                    return Ok(());
                }
                let Some(r) = &remote else { return Ok(()) };
                // A computer's pop-up that goes to a public site takes the person there in the panel (its opener cannot
                // be reached from another browser). A public pop-up never goes to the computer.
                match crossing(r.side, &uri, false, None) {
                    Crossing::Stay => *last.borrow_mut() = uri,
                    to => {
                        // SAFETY: as above.
                        let _ = unsafe { args.SetCancel(true) };
                        if to == Crossing::Cross {
                            // A server that sends its first page on is where the person comes from: no page shows yet.
                            let blank = origin(&from).is_none();
                            let page = if blank { last.take() } else { from };
                            r.cross(uri, &page);
                        } else {
                            let note = WebNote::new(NoteKind::NavRefused, &uri, &from)
                                .detail("public-to-host");
                            sink.send(|tab| WebEvent::Note { tab, note });
                            sink.send(|tab| WebEvent::Refused { tab, url: uri });
                        }
                    }
                }
                Ok(())
            }));
            // SAFETY: `webview` and the handler are live COM objects; `token` is a valid out value.
            unsafe { webview.add_NavigationStarting(&h, &mut token) }
                .map_err(|e| format!("the pop-up's addresses: {}", e.message()))?;
        }
        {
            let (inbox, sink) = (Rc::clone(&self.inbox), Arc::clone(&self.sink));
            let h = SourceChangedEventHandler::create(Box::new(move |w, _args| {
                let Some(w) = w else { return Ok(()) };
                // SAFETY: `w` is the live sender of this callback.
                let url = get_string(|p| unsafe { w.Source(p) });
                inbox
                    .borrow_mut()
                    .push_back(Inbound::PopupMoved { id, url });
                sink(WebEvent::Pump);
                Ok(())
            }));
            // SAFETY: as above.
            let _ = unsafe { webview.add_SourceChanged(&h, &mut token) };
        }
        {
            let (inbox, sink) = (Rc::clone(&self.inbox), Arc::clone(&self.sink));
            let h = WindowCloseRequestedEventHandler::create(Box::new(move |_w, _a| {
                inbox.borrow_mut().push_back(Inbound::PopupClosed(id));
                sink(WebEvent::Pump);
                Ok(())
            }));
            // SAFETY: as above.
            let _ = unsafe { webview.add_WindowCloseRequested(&h, &mut token) };
        }
        {
            let (inbox, sink) = (Rc::clone(&self.inbox), Arc::clone(&self.sink));
            let events = self.view_sink(slot);
            let env_kind = self.kind_of(slot);
            let env_id = self.engine_id(env_kind);
            let h = ProcessFailedEventHandler::create(Box::new(move |w, args| {
                // The panel the pop-up was over is gone: nothing of it is told (rule 1787).
                if !events.alive() {
                    return Ok(());
                }
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(-1);
                if let Some(args) = &args {
                    // SAFETY: `args` is the live argument of this callback.
                    let _ = unsafe { args.ProcessFailedKind(&mut kind) };
                }
                // SAFETY: `w` is the live sender of this callback.
                let site = w
                    .map(|w| get_string(|p| unsafe { w.Source(p) }))
                    .unwrap_or_default();
                events.send(|tab| WebEvent::Note {
                    tab,
                    note: WebNote::new(NoteKind::Process, &site, "").detail(process_word(kind.0)),
                });
                match failure_of_kind(kind.0) {
                    Failure::Recovers => {}
                    Failure::Page => {
                        inbox.borrow_mut().push_back(Inbound::PopupClosed(id));
                        sink(WebEvent::Pump);
                    }
                    Failure::Browser => {
                        let mut inbox = inbox.borrow_mut();
                        inbox.push_back(Inbound::PopupClosed(id));
                        inbox.push_back(Inbound::BrowserExited {
                            kind: env_kind,
                            env: env_id,
                        });
                        drop(inbox);
                        sink(WebEvent::Pump);
                    }
                }
                Ok(())
            }));
            // SAFETY: as above.
            let _ = unsafe { webview.add_ProcessFailed(&h, &mut token) };
        }
        take_new_windows(&webview, self.popup_ctx(slot), links.clone())?;
        ask_external_uris(&webview, links, false);
        deny_permissions(&webview, self.view_sink(slot));
        log_cert_errors(&webview, self.view_sink(slot));
        self.hear_keys(controller, slot);
        Ok(webview)
    }

    /// A download is held until the person has said yes (S6): the browser would otherwise save it
    /// into Downloads at once. A runtime too old to hold one back cannot show a web panel at all.
    fn hold_downloads(&self, webview: &ICoreWebView2, slot: &Slot) -> Result<(), String> {
        let w4 = webview.cast::<ICoreWebView2_4>().map_err(|_| {
            "this WebView2 Runtime cannot hold a download for a question".to_string()
        })?;
        let (sink, held_slot) = (self.view_sink(slot), slot.clone());
        let (held, seq) = (Rc::clone(&self.downloads), Rc::clone(&self.download_seq));
        let h = DownloadStartingEventHandler::create(Box::new(move |_w, args| {
            let Some(args) = args else { return Ok(()) };
            // SAFETY: `args` is the live argument of this callback.
            let deferral = unsafe { args.GetDeferral() };
            let Ok(deferral) = deferral else {
                // No way to wait for the person: no file.
                // SAFETY: as above.
                let _ = unsafe { args.SetCancel(true) };
                return Ok(());
            };
            // SAFETY: as above.
            let (path, uri) = unsafe {
                let uri = args
                    .DownloadOperation()
                    .map(|op| get_string(|p| op.Uri(p)))
                    .unwrap_or_default();
                (get_string(|p| args.ResultFilePath(p)), uri)
            };
            let file = path
                .rsplit(['\\', '/'])
                .next()
                .filter(|f| !f.is_empty())
                .unwrap_or("a file")
                .to_string();
            seq.set(seq.get() + 1);
            let id = seq.get();
            held.borrow_mut().insert(
                id,
                Download {
                    slot: held_slot.clone(),
                    args: args.clone(),
                    deferral,
                },
            );
            sink.send(|tab| WebEvent::Download {
                tab,
                id,
                file,
                host: host_label(&uri),
            });
            Ok(())
        }));
        let mut token = 0i64;
        // SAFETY: `w4` and the handler are live COM objects; `token` is a valid out value.
        if unsafe { w4.add_DownloadStarting(&h, &mut token) }.is_err() {
            return Err("the download question could not be registered".to_string());
        }
        Ok(())
    }

    /// The one function that seals a mod's or plugin's view, whatever its slot (design 13): every wall of
    /// `seal` (see `crate::seal`) is put up here, and a view whose walls cannot all be put up fails (there is no
    /// view with fewer). The network wall, the file server and the bridge are `configure_app`'s.
    fn seal_plugin_view(
        &self,
        webview: &ICoreWebView2,
        app: &AppSpec,
        slot: &Slot,
        seal: Seal,
    ) -> Result<(), String> {
        let refused = |what: &str| format!("this WebView2 Runtime cannot seal a plugin's {what}");
        // SAFETY: `webview` is live; settings are plain flags.
        unsafe {
            let s = webview.Settings().map_err(|_| refused("settings"))?;
            let _ = s.SetAreDevToolsEnabled(seal.dev_tools);
            let _ = s.SetIsStatusBarEnabled(seal.status_bar);
            let _ = s.SetAreDefaultContextMenusEnabled(seal.context_menu);
            // With the browser's dialogs off, a dialog is raised as `ScriptDialogOpening`; a handler that does
            // not accept it dismisses it (`alert` returns, `confirm` is false, `prompt` is null).
            let _ = s.SetAreDefaultScriptDialogsEnabled(seal.script_dialogs);
            if !seal.browser_keys {
                s.cast::<ICoreWebView2Settings3>()
                    .and_then(|s3| s3.SetAreBrowserAcceleratorKeysEnabled(false))
                    .map_err(|_| refused("keys"))?;
            }
        }
        if !seal.script_dialogs {
            let h = ScriptDialogOpeningEventHandler::create(Box::new(move |_w, _args| {
                log::debug!("a plugin's script dialog was dismissed");
                Ok(())
            }));
            let mut t = 0i64;
            // SAFETY: the view and the handler are live COM objects; `t` is a valid out value.
            unsafe { webview.add_ScriptDialogOpening(&h, &mut t) }
                .map_err(|_| refused("dialogs"))?;
        }
        if !seal.new_windows {
            refuse_new_windows(webview, self.view_sink(slot));
        }
        if !seal.permissions {
            deny_permissions(webview, self.view_sink(slot));
        }
        match seal.downloads {
            DownloadWall::Ask => self.hold_downloads(webview, slot)?,
            DownloadWall::Cancel => cancel_downloads_at_once(webview)?,
        }
        if !seal.external_uris {
            refuse_external_uris(webview, self.view_sink(slot))?;
        }
        if seal.frames_own_only {
            own_frames_only(webview, app, self.view_sink(slot))?;
        }
        Ok(())
    }

    /// What makes a view a mini-app's: its folder served on its own host name, and every request that
    /// is not the app's own refused (the second wall, behind the page's policy). A mod's view (stage 8)
    /// has the same walls with two differences: its files are NOT a folder mapping (each request is
    /// checked by `flare_mods::serve` on a worker, so a junction in the folder serves nothing outside it),
    /// and its page gets the `window.flare` bridge and a message channel to the host. A mod's launch and
    /// frame walls are put up with the rest of its seal (`seal_plugin_view`).
    fn configure_app(
        &self,
        webview: &ICoreWebView2,
        app: &AppSpec,
        slot: &Slot,
        generation: u64,
    ) -> Result<(), String> {
        let module = app.module.is_some();
        let chat = chatview::is_chat(app);
        if !module && !chat {
            let w3 = webview
                .cast::<ICoreWebView2_3>()
                .map_err(|_| "this WebView2 Runtime cannot serve a mini-app".to_string())?;
            let (h, f) = (wide(&app.host), wide(&app.folder.to_string_lossy()));
            // SAFETY: both strings are NUL-terminated and outlive the call.
            unsafe {
                w3.SetVirtualHostNameToFolderMapping(
                    PCWSTR(h.as_ptr()),
                    PCWSTR(f.as_ptr()),
                    COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY_CORS,
                )
            }
            .map_err(|e| format!("the mini-app's folder: {}", e.message()))?;
        }
        let (host, allow) = (app.host.clone(), app.allow_network);
        let files = app
            .module
            .as_ref()
            .map(|m| (m.entry.clone(), app.folder.clone()));
        let serve = ServeCtx {
            serving: Rc::clone(&self.serving),
            seq: Rc::clone(&self.serve_seq),
            served: Arc::clone(&self.served),
            live: Arc::clone(&self.serve_live),
            sink: Arc::clone(&self.sink),
            slot: slot.clone(),
            network: allow,
        };
        let doc = chat.then(|| Rc::clone(&self.chat_doc));
        let h = WebResourceRequestedEventHandler::create(Box::new(move |w, args| {
            let (Some(w), Some(args)) = (w, args) else {
                return Ok(());
            };
            // SAFETY: both are the live arguments of this callback.
            unsafe {
                let Ok(req) = args.Request() else {
                    return Ok(());
                };
                let uri = get_string(|p| req.Uri(p));
                // The chat's document from memory, and nothing else at all.
                if let Some(doc) = &doc {
                    if chatview::is_document(&uri) {
                        let doc = Arc::clone(&doc.borrow());
                        respond(
                            &w,
                            &args,
                            200,
                            "OK",
                            &chatview::headers(),
                            Some(doc.as_bytes()),
                        );
                    } else {
                        refuse_request(&w, &args, 403);
                    }
                    return Ok(());
                }
                if let Some((entry, folder)) = &files {
                    // A plugin that holds `network` reaches public https hosts, and nothing local (plugins phase 6).
                    match modview::route_request_net(&uri, &host, allow) {
                        Route::Pass => {}
                        Route::Refuse => refuse_request(&w, &args, 403),
                        Route::Serve(path) => serve.start(&w, &args, entry, folder, path),
                    }
                    return Ok(());
                }
                if app::request_allowed(&uri, &host, allow) {
                    return Ok(());
                }
                // Answered here with a refusal: the request never leaves the PC.
                refuse_request(&w, &args, 403);
            }
            Ok(())
        }));
        let star = wide("*");
        let mut token = 0i64;
        // SAFETY: `webview` and the handler are live COM objects; `star` is NUL-terminated and
        // outlives the call; `token` is a valid out value.
        unsafe {
            // Where the runtime has it, the filter covers requests of every source (shared and
            // service workers too), not only the document's.
            let wide_filter = webview.cast::<ICoreWebView2_22>().and_then(|w22| {
                w22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    PCWSTR(star.as_ptr()),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )
            });
            if wide_filter.is_err() {
                webview
                    .AddWebResourceRequestedFilter(
                        PCWSTR(star.as_ptr()),
                        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    )
                    .map_err(|e| format!("the mini-app's wall: {}", e.message()))?;
            }
            webview
                .add_WebResourceRequested(&h, &mut token)
                .map_err(|e| format!("the mini-app's wall: {}", e.message()))?;
            // No peer connections. The policy has no directive for them and their address lookups never
            // reach the wall, so the page loses the API before its own code runs. This is the first
            // of three walls (the others are the browser's own: the WebRTC policy and, with no
            // network, a proxy that is not there). A mod's page also gets its bridge here, in the same
            // script. The completion is awaited: the view navigates only when `Inbound::Script` says
            // it is installed, and fails if it is not.
            let mut text = String::new();
            if !self.without_webrtc_script {
                text.push_str(app::NO_WEBRTC_SCRIPT);
            }
            if module {
                text.push('\n');
                text.push_str(flare_mods::bridge::BRIDGE_JS);
            }
            if text.is_empty() {
                // The e2e's seam: the browser-level walls are tested alone.
                self.inbox.borrow_mut().push_back(Inbound::Script {
                    slot: slot.clone(),
                    generation,
                    result: Ok(()),
                });
                (self.sink)(WebEvent::Pump);
            } else {
                let script = wide(&text);
                let (inbox, sink) = (Rc::clone(&self.inbox), Arc::clone(&self.sink));
                let held_slot = slot.clone();
                let done = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
                    move |err, _id| {
                        inbox.borrow_mut().push_back(Inbound::Script {
                            slot: held_slot.clone(),
                            generation,
                            result: err.map_err(|e| e.message()),
                        });
                        sink(WebEvent::Pump);
                        Ok(())
                    },
                ));
                webview
                    .AddScriptToExecuteOnDocumentCreated(PCWSTR(script.as_ptr()), &done)
                    .map_err(|e| format!("the mini-app's script wall: {}", e.message()))?;
            }
        }
        // A mod's page talks to the host over web messages, from its own address only.
        if module {
            let (sink, host) = (self.view_sink(slot), app.host.clone());
            let (limits, id) = (
                self.limits.clone(),
                app.module.as_ref().map(|m| m.id.clone()),
            );
            let h = WebMessageReceivedEventHandler::create(Box::new(move |_w, args| {
                let Some(args) = args else { return Ok(()) };
                // A plugin's pages share one budget (protocol 1 mods have none): a message over it is dropped
                // here, before it is copied out of the page. The window spends what it takes.
                let limiter = limits
                    .as_ref()
                    .zip(id.as_deref())
                    .and_then(|(l, id)| l.of(id));
                if limiter
                    .as_ref()
                    .is_some_and(|l| !l.has_room(std::time::Instant::now()))
                {
                    return Ok(());
                }
                let cap = if limiter.is_some() {
                    flare_mods::limit::MAX_MESSAGE
                } else {
                    MAX_PAGE_MESSAGE
                };
                // SAFETY: `args` is the live argument of this callback.
                let (source, text) = unsafe {
                    (
                        get_string(|p| args.Source(p)),
                        get_string(|p| args.TryGetWebMessageAsString(p)),
                    )
                };
                if modview::nav_allowed(&source, &host) && !text.is_empty() && text.len() <= cap {
                    sink.send(|tab| WebEvent::ModMessage {
                        tab,
                        host: host.clone(),
                        json: text,
                    });
                }
                Ok(())
            }));
            let mut t = 0i64;
            // SAFETY: the view and the handler are live COM objects; `t` is a valid out value.
            unsafe { webview.add_WebMessageReceived(&h, &mut t) }
                .map_err(|e| format!("the mod's message channel: {}", e.message()))?;
        } else if chat {
            let sink = self.view_sink(slot);
            let h = WebMessageReceivedEventHandler::create(Box::new(move |_w, args| {
                let Some(args) = args else { return Ok(()) };
                // SAFETY: `args` is the live argument of this callback.
                let (source, json) = unsafe {
                    (
                        get_string(|p| args.Source(p)),
                        get_string(|p| args.TryGetWebMessageAsString(p)),
                    )
                };
                if chatview::message_ok(&source, &json) {
                    sink.send(|_| WebEvent::ChatMessage { json });
                } else {
                    log::debug!("a message of the chat's page was dropped");
                }
                Ok(())
            }));
            let mut t = 0i64;
            // SAFETY: the view and the handler are live COM objects; `t` is a valid out value.
            unsafe { webview.add_WebMessageReceived(&h, &mut t) }
                .map_err(|e| format!("the chat's message channel: {}", e.message()))?;
        } else {
            // A mini-app's launch and frame walls (a mod's are part of its seal).
            refuse_external_uris(webview, self.view_sink(slot))?;
            own_frames_only(webview, app, self.view_sink(slot))?;
        }
        Ok(())
    }

    /// A serve worker has read a file (or been refused): the browser is handed the answer and released.
    fn finish_serve(&self, id: u64, result: Result<modserve::Served, modserve::Refused>) {
        let Some(p) = self.serving.borrow_mut().remove(&id) else {
            return;
        };
        answer_request(&p.webview, &p.args, result, p.network);
        // SAFETY: the deferral is a live COM object kept since the callback.
        let _ = unsafe { p.deferral.Complete() };
    }

    /// Releases the page requests still waiting for a file read (all, or the slot's), each answered 503.
    fn cancel_serves(&self, slot: Option<&Slot>) {
        let ids: Vec<u64> = self
            .serving
            .borrow()
            .iter()
            .filter(|(_, p)| slot.is_none_or(|s| p.slot == *s))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.finish_serve(
                id,
                Err(modserve::Refused {
                    status: 503,
                    reason: "the page was closed".into(),
                }),
            );
        }
    }

    fn live(&self, slot: &Slot) -> Option<&Live> {
        self.state.views.get(slot).and_then(|v| v.live.as_ref())
    }

    /// The live view of the tab's panel.
    fn panel(&self, tab: &str) -> Option<&Live> {
        self.live(&Slot::panel(tab))
    }

    fn child_windows(&self) -> Vec<(String, PhysRect)> {
        struct Acc {
            parent: HWND,
            out: Vec<(String, PhysRect)>,
        }
        unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
            // SAFETY: `lparam` is the `&mut Acc` passed below, alive for the whole enumeration on
            // this thread.
            let acc = unsafe { &mut *(lparam.0 as *mut Acc) };
            // SAFETY: plain window queries on a handle the enumeration just gave.
            unsafe {
                if GetParent(hwnd).ok() == Some(acc.parent) {
                    let mut name = [0u16; 128];
                    let n = usize::try_from(GetClassNameW(hwnd, &mut name)).unwrap_or(0);
                    let class = String::from_utf16_lossy(&name[..n]);
                    let mut r = RECT::default();
                    if GetWindowRect(hwnd, &mut r).is_ok() {
                        let mut tl = POINT {
                            x: r.left,
                            y: r.top,
                        };
                        let mut br = POINT {
                            x: r.right,
                            y: r.bottom,
                        };
                        let _ = ScreenToClient(acc.parent, &mut tl);
                        let _ = ScreenToClient(acc.parent, &mut br);
                        acc.out.push((
                            class,
                            from_rect(RECT {
                                left: tl.x,
                                top: tl.y,
                                right: br.x,
                                bottom: br.y,
                            }),
                        ));
                    }
                }
            }
            BOOL(1)
        }
        let mut acc = Acc {
            parent: self.parent(),
            out: Vec::new(),
        };
        // SAFETY: `acc` outlives the call and the callback only runs inside it, on this thread.
        let _ = unsafe {
            EnumChildWindows(
                Some(self.parent()),
                Some(each),
                LPARAM(std::ptr::addr_of_mut!(acc) as isize),
            )
        };
        acc.out
    }
}

/// What the browser's request handler of a mod view needs to hand a file read to a worker.
struct ServeCtx {
    serving: Serving,
    seq: Rc<Cell<u64>>,
    served: Served,
    live: Arc<AtomicUsize>,
    sink: Sink,
    slot: Slot,
    network: bool,
}

impl ServeCtx {
    /// Holds the request and starts the worker that reads its file; the answer comes back through `served`
    /// and `WebEvent::Pump`.
    ///
    /// # Safety
    /// `w` and `args` are the live arguments of the browser's callback.
    unsafe fn start(
        &self,
        w: &ICoreWebView2,
        args: &ICoreWebView2WebResourceRequestedEventArgs,
        entry: &str,
        folder: &std::path::Path,
        path: String,
    ) {
        // SAFETY: `args` is live per the contract above.
        let Ok(deferral) = (unsafe { args.GetDeferral() }) else {
            refuse_request(w, args, 500);
            return;
        };
        self.seq.set(self.seq.get() + 1);
        let id = self.seq.get();
        self.serving.borrow_mut().insert(
            id,
            PendingServe {
                slot: self.slot.clone(),
                network: self.network,
                args: args.clone(),
                deferral,
                webview: w.clone(),
            },
        );
        let post = |served: &Served, sink: &Sink, r| {
            served
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_back((id, r));
            sink(WebEvent::Pump);
        };
        if self.live.fetch_add(1, Ordering::SeqCst) >= MAX_SERVE_WORKERS {
            self.live.fetch_sub(1, Ordering::SeqCst);
            post(
                &self.served,
                &self.sink,
                Err(modserve::Refused {
                    status: 503,
                    reason: "too many file reads at once".into(),
                }),
            );
            return;
        }
        let (served, sink, live) = (
            Arc::clone(&self.served),
            Arc::clone(&self.sink),
            Arc::clone(&self.live),
        );
        let (entry, folder) = (entry.to_string(), folder.to_path_buf());
        let spawned = std::thread::Builder::new()
            .name("flare-mod-serve".into())
            .spawn({
                let (served, sink, live) = (served.clone(), sink.clone(), live.clone());
                move || {
                    let r = modserve::serve_file(&folder, &entry, &path);
                    served
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push_back((id, r));
                    sink(WebEvent::Pump);
                    live.fetch_sub(1, Ordering::SeqCst);
                }
            });
        if spawned.is_err() {
            live.fetch_sub(1, Ordering::SeqCst);
            post(
                &served,
                &sink,
                Err(modserve::Refused {
                    status: 500,
                    reason: "the file reader could not start".into(),
                }),
            );
        }
    }
}

/// Answers a page request with a status and nothing else (the request never reaches the network).
fn refuse_request(
    w: &ICoreWebView2,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    status: i32,
) {
    answer_request(
        w,
        args,
        Err(modserve::Refused {
            status: status as u16,
            reason: String::new(),
        }),
        false,
    );
}

/// Sets the browser's answer to a request: the file with its headers, or the refusal's status.
fn answer_request(
    w: &ICoreWebView2,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    result: Result<modserve::Served, modserve::Refused>,
    network: bool,
) {
    let (status, reason, headers, bytes) = match &result {
        Ok(s) => (
            200,
            "OK",
            modserve::headers_for(s.mime, network),
            Some(s.bytes.as_slice()),
        ),
        Err(r) => (
            i32::from(r.status),
            match r.status {
                403 => "Blocked by Flare",
                404 => "Not found",
                413 => "Too large",
                503 => "Busy",
                _ => "Refused",
            },
            modserve::refusal_headers(),
            None,
        ),
    };
    respond(w, args, status, reason, &headers, bytes);
}

/// Sets the browser's answer to a request: a status, its headers and the bytes.
fn respond(
    w: &ICoreWebView2,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    status: i32,
    reason: &str,
    headers: &str,
    bytes: Option<&[u8]>,
) {
    let (reason, headers) = (wide(reason), wide(headers));
    // SAFETY: a memory stream over the bytes (copied by the call) and live COM objects; both strings are
    // NUL-terminated and outlive the call.
    unsafe {
        let stream = bytes.and_then(|b| SHCreateMemStream(Some(b)));
        if let Ok(env) = w.cast::<ICoreWebView2_2>().and_then(|w2| w2.Environment())
            && let Ok(resp) = env.CreateWebResourceResponse(
                stream.as_ref(),
                status,
                PCWSTR(reason.as_ptr()),
                PCWSTR(headers.as_ptr()),
            )
        {
            let _ = args.SetResponse(&resp);
        }
    }
}

// ---- the walls a view's set-up and the plugins' seal share ----

/// A page cannot open a window of its own (a mini-app, a mod or plugin): the address opens nowhere and the window is
/// told.
fn refuse_new_windows(webview: &ICoreWebView2, sink: ViewSink) {
    let h = NewWindowRequestedEventHandler::create(Box::new(move |w, args| {
        let (Some(w), Some(args)) = (w, args) else {
            return Ok(());
        };
        // SAFETY: both are the live arguments of this callback.
        unsafe {
            let uri = get_string(|p| args.Uri(p));
            let from = get_string(|p| w.Source(p));
            let user = get_bool(|b| args.IsUserInitiated(b));
            let _ = args.SetHandled(true);
            let note = WebNote::new(NoteKind::Popup, &uri, &from)
                .detail("refused")
                .user(user);
            sink.send(|tab| WebEvent::Note { tab, note });
            sink.send(|tab| WebEvent::Refused { tab, url: uri });
        }
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: `webview` and the handler are live COM objects; `token` is a valid out value.
    let _ = unsafe { webview.add_NewWindowRequested(&h, &mut token) };
}

/// What the web panel's new-window handler holds: the panel's events, the book of its tab's pop-ups and the host's
/// inbox (the pop-up's view is made in `pump`, never in the callback).
struct PopupCtx {
    events: ViewSink,
    slot: Slot,
    book: Popups,
    inbox: Rc<RefCell<VecDeque<Inbound>>>,
    sink: Sink,
    remote: Option<RemoteNav>,
}

/// The web panel's (and its pop-ups') answer to a page that asks for a window (rule 249, `popup_plan`): a pop-up is
/// held with the browser's deferral and made in `pump`; a plain new-tab link opens in the view that asked; anything
/// else opens nothing. Every request is noted for the log by site (`web-popup`, `web-refused`). The name of the window
/// is a newer interface's: an older Runtime decides by the size, the position and the address alone.
fn take_new_windows(webview: &ICoreWebView2, cx: PopupCtx, links: AppLinks) -> Result<(), String> {
    // A window of the browser's own would be a linked computer's page with none of its walls.
    let needed = cx.remote.is_some();
    let h = NewWindowRequestedEventHandler::create(Box::new(move |w, args| {
        let (Some(w), Some(args)) = (w, args) else {
            return Ok(());
        };
        // A link to an app in a new window (`target=_blank` to `bankid:`) opens no window: it is asked about (rule 252).
        {
            // SAFETY: both are the live arguments of this callback.
            let (uri, from) = unsafe { (get_string(|p| args.Uri(p)), get_string(|p| w.Source(p))) };
            if !navigation_allowed(&uri) && links.offer(&uri, &from) {
                // SAFETY: `args` is live.
                let _ = unsafe { args.SetHandled(true) };
                return Ok(());
            }
        }
        // SAFETY: both are the live arguments of this callback.
        let (uri, from, user, features, name) = unsafe {
            let features = args
                .WindowFeatures()
                .is_ok_and(|f| get_bool(|b| f.HasSize(b)) || get_bool(|b| f.HasPosition(b)));
            let name = args
                .cast::<ICoreWebView2NewWindowRequestedEventArgs2>()
                .ok()
                .map(|a2| get_string(|p| a2.Name(p)));
            (
                get_string(|p| args.Uri(p)),
                get_string(|p| w.Source(p)),
                get_bool(|b| args.IsUserInitiated(b)),
                features,
                name,
            )
        };
        // A book that is busy (it never is from the message loop) counts as full: nothing opens.
        let counts = cx
            .book
            .try_borrow()
            .map_or((usize::MAX, usize::MAX), |b| b.counts(&cx.slot));
        let mut plan = popup_plan(&uri, name.as_deref(), features, user, counts);
        // A blob the page made itself (a receipt) opens in the view that asked after the person's click; another site's
        // stays refused (rule 253).
        if plan == PopupPlan::Refuse(PopupRefusal::Scheme) && own_blob(&uri, &from) {
            plan = if user {
                PopupPlan::InPlace
            } else {
                PopupPlan::Refuse(PopupRefusal::Blocked)
            };
        }
        // A window for the linked computer's other side is no window of this browser: the panel goes there.
        let mut crosses = false;
        if let (Some(r), PopupPlan::Popup | PopupPlan::InPlace) = (&cx.remote, plan) {
            match crossing(r.side, &uri, user, None) {
                // A page that waits behind another one opens nothing over it.
                _ if !cx.events.alive() => plan = PopupPlan::Refuse(PopupRefusal::Blocked),
                Crossing::Stay => {}
                Crossing::Cross => {
                    (plan, crosses) = (PopupPlan::InPlace, true);
                    r.cross(uri.clone(), &from);
                }
                Crossing::Refuse => plan = PopupPlan::Refuse(PopupRefusal::Blocked),
            }
        }
        if plan == PopupPlan::Popup {
            // SAFETY: `args` is live for the whole callback.
            let held = unsafe { args.GetDeferral() }.ok().map(|deferral| PopupAsk {
                args: args.clone(),
                deferral,
                site: if uri.trim().is_empty() || uri.eq_ignore_ascii_case("about:blank") {
                    site_of(&from)
                } else {
                    site_of(&uri)
                },
                asked: Instant::now(),
            });
            let id = held.and_then(|ask| {
                cx.book
                    .try_borrow_mut()
                    .ok()
                    .map(|mut b| b.ask(&cx.slot, ask))
            });
            match id {
                Some(id) => {
                    cx.inbox.borrow_mut().push_back(Inbound::PopupAsked(id));
                    (cx.sink)(WebEvent::Pump);
                }
                // No way to hold the request: nothing opens (a request not held was let go and completed).
                None => plan = PopupPlan::Refuse(PopupRefusal::Blocked),
            }
        }
        let word = match plan {
            PopupPlan::InPlace => "panel",
            PopupPlan::Popup => "popup",
            PopupPlan::Refuse(r) => r.word(),
        };
        let note = WebNote::new(NoteKind::Popup, &uri, &from)
            .detail(word)
            .user(user);
        cx.events.send(|tab| WebEvent::Note { tab, note });
        match plan {
            PopupPlan::Popup => {}
            PopupPlan::InPlace if crosses => {
                // SAFETY: `args` is live.
                let _ = unsafe { args.SetHandled(true) };
            }
            PopupPlan::InPlace => {
                // `Navigate` counts as a click, and there was one: without it the plan is a refusal.
                let u = wide(&pdf_view(&uri));
                // SAFETY: both are live; `u` is NUL-terminated and outlives the call.
                unsafe {
                    let _ = args.SetHandled(true);
                    let _ = w.Navigate(PCWSTR(u.as_ptr()));
                }
            }
            PopupPlan::Refuse(why) => {
                // SAFETY: `args` is live.
                let _ = unsafe { args.SetHandled(true) };
                // An address that may not open is said in the bar as before; a blocked pop-up is said from its note.
                if why == PopupRefusal::Scheme {
                    cx.events.send(|tab| WebEvent::Refused { tab, url: uri });
                }
            }
        }
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: `webview` and the handler are live COM objects; `token` is a valid out value.
    match unsafe { webview.add_NewWindowRequested(&h, &mut token) } {
        Err(e) if needed => Err(format!("the page's new windows: {}", e.message())),
        _ => Ok(()),
    }
}

/// Every permission is denied (camera, microphone, location, notifications, clipboard ...), and the denial is
/// noted for the diagnostics log: the permission's word and the asking site.
fn deny_permissions(webview: &ICoreWebView2, sink: ViewSink) {
    let h = PermissionRequestedEventHandler::create(Box::new(move |w, args| {
        if let Some(args) = args {
            let mut kind = COREWEBVIEW2_PERMISSION_KIND(-1);
            // SAFETY: `args` and `w` are the live arguments of this callback.
            let (uri, from, user) = unsafe {
                let _ = args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY);
                let _ = args.PermissionKind(&mut kind);
                let from = w.map(|w| get_string(|p| w.Source(p))).unwrap_or_default();
                (
                    get_string(|p| args.Uri(p)),
                    from,
                    get_bool(|b| args.IsUserInitiated(b)),
                )
            };
            let note = WebNote::new(NoteKind::Permission, &uri, &from)
                .detail(permission_word(kind.0))
                .user(user);
            sink.send(|tab| WebEvent::Note { tab, note });
        }
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: `webview` and the handler are live COM objects; `token` is a valid out value.
    let _ = unsafe { webview.add_PermissionRequested(&h, &mut token) };
}

/// A server certificate error is noted for the diagnostics log: the error's name and the site only. The handler
/// reads `ErrorStatus` and `RequestUri` and never calls `SetAction`, so the browser does what it always did (its
/// own error page). An older Runtime without `ICoreWebView2_14` notes nothing.
fn log_cert_errors(webview: &ICoreWebView2, sink: ViewSink) {
    let Ok(w14) = webview.cast::<ICoreWebView2_14>() else {
        return;
    };
    let h = ServerCertificateErrorDetectedEventHandler::create(Box::new(move |w, args| {
        let Some(args) = args else { return Ok(()) };
        let mut st = COREWEBVIEW2_WEB_ERROR_STATUS(-1);
        // SAFETY: `args` and `w` are the live arguments of this callback.
        let (uri, from) = unsafe {
            let _ = args.ErrorStatus(&mut st);
            let from = w.map(|w| get_string(|p| w.Source(p))).unwrap_or_default();
            (get_string(|p| args.RequestUri(p)), from)
        };
        let note = WebNote::new(NoteKind::Cert, &uri, &from).detail(web_error_name(st.0));
        sink.send(|tab| WebEvent::Note { tab, note });
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: `w14` and the handler are live COM objects; `token` is a valid out value.
    let _ = unsafe { w14.add_ServerCertificateErrorDetected(&h, &mut token) };
}

/// A download is cancelled as it starts (a view with nobody to ask): nothing is saved, nothing is asked.
fn cancel_downloads_at_once(webview: &ICoreWebView2) -> Result<(), String> {
    cancel_downloads_with(webview, |_| {})
}

/// [`cancel_downloads_at_once`], and `told` hears the address of each.
fn cancel_downloads_with(
    webview: &ICoreWebView2,
    told: impl Fn(String) + 'static,
) -> Result<(), String> {
    let w4 = webview
        .cast::<ICoreWebView2_4>()
        .map_err(|_| "this WebView2 Runtime cannot refuse a download".to_string())?;
    let h = DownloadStartingEventHandler::create(Box::new(move |_w, args| {
        if let Some(args) = args {
            // SAFETY: `args` is the live argument of this callback.
            let uri = unsafe {
                let _ = args.SetCancel(true);
                args.DownloadOperation()
                    .map(|op| get_string(|p| op.Uri(p)))
                    .unwrap_or_default()
            };
            told(uri);
        }
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: `w4` and the handler are live COM objects; `token` is a valid out value.
    unsafe { w4.add_DownloadStarting(&h, &mut token) }
        .map_err(|_| "the download wall could not be registered".to_string())
}

/// Whether a navigation goes to a new page: no reload and no step in the history. A runtime that does not say is taken
/// for "no".
fn new_page(args: &ICoreWebView2NavigationStartingEventArgs) -> bool {
    is_kind(args, COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT)
}

fn is_kind(
    args: &ICoreWebView2NavigationStartingEventArgs,
    want: COREWEBVIEW2_NAVIGATION_KIND,
) -> bool {
    let mut kind = COREWEBVIEW2_NAVIGATION_KIND(-1);
    args.cast::<ICoreWebView2NavigationStartingEventArgs3>()
        // SAFETY: the live argument of the caller's callback and a valid out value.
        .and_then(|a| unsafe { a.NavigationKind(&mut kind) })
        .is_ok()
        && kind == want
}

type EnvAnswer = Box<dyn FnOnce(Result<(ICoreWebView2Environment, Option<Keeper>), String>)>;

/// Denies every page of a linked computer's browser the clipboard's functions, before it has a page, and hands it over:
/// the browser itself refuses, so it does not matter which document's function a page calls. The person's own Ctrl+C asks
/// for no permission. The two are the plain and the unchecked way to write: with the first alone, a function of a new
/// window still copied (measured on WebView2 159). A browser that takes no such denial is not used.
fn hold_clipboard(env: ICoreWebView2Environment, parent: HWND, done: EnvAnswer) {
    let done = Rc::new(RefCell::new(Some(done)));
    let held = env.clone();
    let answer = Rc::clone(&done);
    let handler =
        CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |err, controller| {
            let made = err.map_err(|e| e.message()).and_then(|()| {
                let keeper = Keeper(controller.ok_or("the browser gave no view")?);
                // SAFETY: a live controller.
                let webview = unsafe {
                    let _ = keeper.0.SetIsVisible(false);
                    keeper.0.CoreWebView2()
                };
                Ok((keeper, webview.map_err(|e| e.message())?))
            });
            match made {
                Ok((keeper, webview)) => deny_clipboard(&webview, held, keeper, answer),
                Err(why) => answer_once(&answer, Err(why)),
            }
            Ok(())
        }));
    // SAFETY: `parent` is Flare's own live window on this thread; the handler is a live COM object.
    // sync-ok: WebView2 objects are thread-affine to the UI STA; one call per linked computer's browser
    if let Err(e) = unsafe { env.CreateCoreWebView2Controller(parent, &handler) } {
        answer_once(&done, Err(e.message()));
    }
}

fn answer_once(
    done: &RefCell<Option<EnvAnswer>>,
    result: Result<(ICoreWebView2Environment, Option<Keeper>), String>,
) {
    let taken = done.borrow_mut().take();
    if let Some(done) = taken {
        done(result.map_err(|why| format!("the clipboard's wall: {why}")));
    }
}

/// The two calls of [`hold_clipboard`]: `env` is handed over once both are answered.
fn deny_clipboard(
    webview: &ICoreWebView2,
    env: ICoreWebView2Environment,
    keeper: Keeper,
    done: Rc<RefCell<Option<EnvAnswer>>>,
) {
    let method = wide("Browser.setPermission");
    let ready = Rc::new(RefCell::new(Some((env, Some(keeper)))));
    let left = Rc::new(Cell::new(2));
    for unchecked in [false, true] {
        let (ready, left, answer) = (Rc::clone(&ready), Rc::clone(&left), Rc::clone(&done));
        let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |err, _json| {
            left.set(left.get() - 1);
            match err {
                Err(e) => answer_once(&answer, Err(e.message())),
                Ok(()) if left.get() == 0 => {
                    let ready = ready.borrow_mut().take();
                    answer_once(&answer, ready.ok_or_else(|| "answered twice".to_string()));
                }
                Ok(()) => {}
            }
            Ok(())
        }));
        let ask = serde_json::json!({
            "permission": { "name": "clipboard-write", "allowWithoutSanitization": unchecked },
            "setting": "denied",
        });
        let ask = wide(&ask.to_string());
        // SAFETY: a live view and handler; both texts are NUL-terminated and outlive the call.
        let sent = unsafe {
            webview.CallDevToolsProtocolMethod(PCWSTR(method.as_ptr()), PCWSTR(ask.as_ptr()), &h)
        };
        if let Err(e) = sent {
            answer_once(&done, Err(e.message()));
        }
    }
}

/// Flare itself sends the view to `url`. In a linked computer's view that must not count as the person's click
/// ([`crossing`]), and the browser calls every `Navigate` one; what the DevTools protocol asks for is none, and neither is
/// where its server sends it on (measured on WebView2 159).
fn go_by_flare(webview: &ICoreWebView2, url: &str, remote: bool) {
    let url = pdf_view(url);
    if remote {
        let ask = serde_json::json!({ "url": url }).to_string();
        native_ui::cdp_quiet(webview, None, "Page.navigate", &ask);
        return;
    }
    let u = wide(&url);
    // SAFETY: a live view; `u` is NUL-terminated and outlives the call.
    let _ = unsafe { webview.Navigate(PCWSTR(u.as_ptr())) };
}

/// Goes on where a page of the computer's other browser led the person: `over.next`. To the server that must be a way from
/// another site, as it is within one browser. What Flare asks for (`Navigate`, `Page.navigate` with any referrer and any
/// kind of transition) is the person's own way there: the server's cookies for its own site alone go along, and
/// `Sec-Fetch-Site` says `none` (measured on WebView2 159). So an empty page, which is no site's, takes the place of
/// the view's page and goes there by itself, with no click.
fn lead_over(webview: &ICoreWebView2, over: &Rc<Over>, sink: ViewSink) {
    let (w, over) = (webview.clone(), Rc::clone(over));
    let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_err, _json| {
        send_over(&w, &over, sink);
        Ok(())
    }));
    let ask = serde_json::json!({ "url": EMPTY }).to_string();
    let (method, ask) = (wide("Page.navigate"), wide(&ask));
    // SAFETY: a live view and handler; both texts are NUL-terminated and outlive the call.
    let _ = unsafe {
        webview.CallDevToolsProtocolMethod(PCWSTR(method.as_ptr()), PCWSTR(ask.as_ptr()), &h)
    };
}

/// The view's empty page goes to `over.next` and leaves no step in the history. Any other page sends the view nowhere: from
/// a page of the server's own site it would be that site's own way.
fn send_over(webview: &ICoreWebView2, over: &Rc<Over>, sink: ViewSink) {
    let url = match over.next.take() {
        Next::Go(url) => url,
        Next::Rest => return,
        Next::Back => {
            over.turn_back(webview);
            return;
        }
    };
    over.sent.replace(Some(url.clone()));
    // JSON is a string of a script too, whatever is in the address.
    let to = serde_json::Value::from(pdf_view(&url));
    let js = format!(
        "location.href === '{EMPTY}' && self.origin === 'null' && (location.replace({to}), true)"
    );
    let gone = Rc::clone(over);
    let done = move |answer: Result<String, String>| {
        if answer.as_deref() != Ok("true") {
            log::warn!("a page led over to the linked computer's other browser and was stopped");
            gone.empty.set(false);
            gone.back.set(false);
            sink.send(|tab| WebEvent::Refused { tab, url });
        }
    };
    let _ = script_without_click(webview, &js, done);
}

/// The step in the history that led to an empty page goes on to the page behind it, if there is one.
fn step_past(webview: &ICoreWebView2) {
    let w = webview.clone();
    let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_err, json| {
        if let Some(id) = past_empty(&json) {
            let ask = serde_json::json!({ "entryId": id }).to_string();
            native_ui::cdp_quiet(&w, None, "Page.navigateToHistoryEntry", &ask);
        }
        Ok(())
    }));
    let (method, ask) = (wide("Page.getNavigationHistory"), wide("{}"));
    // SAFETY: a live view and handler; both texts are NUL-terminated and outlive the call.
    let _ = unsafe {
        webview.CallDevToolsProtocolMethod(PCWSTR(method.as_ptr()), PCWSTR(ask.as_ptr()), &h)
    };
}

/// The entry behind the empty page, in an answer of `Page.getNavigationHistory`. The empty one is just before the page
/// in the view, or just after it.
fn past_empty(answer: &str) -> Option<i64> {
    let v: serde_json::Value = serde_json::from_str(answer).ok()?;
    let entries = v["entries"].as_array()?;
    let at = usize::try_from(v["currentIndex"].as_u64()?).ok()?;
    let empty = |n: usize| entries.get(n).is_some_and(|e| e["url"] == EMPTY);
    let to = match at.checked_sub(1) {
        Some(before) if empty(before) => before.checked_sub(1)?,
        _ if empty(at + 1) => at + 2,
        _ => return None,
    };
    entries.get(to)?["id"].as_i64()
}

/// Runs `js` as `ExecuteScript` does, with the same answer, but not as a click of the person: `ExecuteScript` counts as
/// one, and a public page gets to the linked computer after a click ([`crossing`]).
fn script_without_click(
    webview: &ICoreWebView2,
    js: &str,
    done: impl FnOnce(Result<String, String>) + 'static,
) -> windows::core::Result<()> {
    let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |err, json| {
        done(err.map(|()| script_value(&json)).map_err(|e| e.message()));
        Ok(())
    }));
    let ask = serde_json::json!({ "expression": js, "returnByValue": true, "userGesture": false });
    let (method, ask) = (wide("Runtime.evaluate"), wide(&ask.to_string()));
    // SAFETY: a live view and handler; both texts are NUL-terminated and outlive the call.
    unsafe { webview.CallDevToolsProtocolMethod(PCWSTR(method.as_ptr()), PCWSTR(ask.as_ptr()), &h) }
}

/// The value in an answer of `Runtime.evaluate`, as JSON: `null` for none and for a script that threw.
fn script_value(answer: &str) -> String {
    serde_json::from_str::<serde_json::Value>(answer)
        .ok()
        .filter(|v| v.get("exceptionDetails").is_none())
        .and_then(|v| v.pointer("/result/value").cloned())
        .unwrap_or_default()
        .to_string()
}

/// A linked computer's page saves nothing here: the download is cancelled as it starts, and the panel's line says so.
/// No question is asked, since a page of a tab behind could ask one after the other.
fn refuse_downloads(webview: &ICoreWebView2, sink: ViewSink) -> Result<(), String> {
    cancel_downloads_with(webview, move |url| {
        sink.send(|tab| WebEvent::Refused { tab, url });
    })
}

/// No page of a public site is ever in a frame of the linked computer's own browser (its proxy leads to the computer,
/// and cannot tell which page asks). Two events see a frame's address: the navigation, and the request for its
/// document, which is told of a redirect as well.
fn no_public_frames(webview: &ICoreWebView2, sink: ViewSink) -> Result<(), String> {
    let failed = |e: windows::core::Error| format!("the page's frame wall: {}", e.message());
    let public = |uri: &str| Side::of(uri) == Some(Side::Public);
    let h = NavigationStartingEventHandler::create(Box::new(move |w, args| {
        let Some(args) = args else { return Ok(()) };
        // SAFETY: `args` and `w` are the live arguments of this callback.
        unsafe {
            let uri = get_string(|p| args.Uri(p));
            if public(&uri) {
                args.SetCancel(true)?;
                let from = w.map(|w| get_string(|p| w.Source(p))).unwrap_or_default();
                let note = WebNote::new(NoteKind::NavRefused, &uri, &from).detail("frame");
                sink.send(|tab| WebEvent::Note { tab, note });
            }
        }
        Ok(())
    }));
    let mut t = 0i64;
    // SAFETY: the view and the handler are live COM objects; `t` is a valid out value.
    unsafe { webview.add_FrameNavigationStarting(&h, &mut t) }.map_err(failed)?;
    let h = WebResourceRequestedEventHandler::create(Box::new(move |w, args| {
        let (Some(w), Some(args)) = (w, args) else {
            return Ok(());
        };
        // SAFETY: both are the live arguments of this callback.
        let uri = unsafe {
            args.Request()
                .map(|r| get_string(|p| r.Uri(p)))
                .unwrap_or_default()
        };
        if public(&uri) {
            refuse_request(&w, &args, 403);
        }
        Ok(())
    }));
    let star = wide("*");
    // SAFETY: as above; `star` is NUL-terminated and outlives the call.
    unsafe {
        webview
            .cast::<ICoreWebView2_22>()
            .and_then(|w| {
                w.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    PCWSTR(star.as_ptr()),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )
            })
            .map_err(failed)?;
        webview
            .add_WebResourceRequested(&h, &mut t)
            .map_err(failed)?;
    }
    Ok(())
}

/// The note of an app link (a mailto: or custom scheme) the launch wall refused: `why: app-link`, sites only.
fn app_link_refused(uri: &str, from: &str) -> WebNote {
    WebNote::new(NoteKind::NavRefused, uri, from).detail("app-link")
}

/// The frame wall's answer for a frame going to `uri` in the view showing `from`: nothing for a blank or srcdoc
/// frame or the page's own (the app's page, or any page of a mod's own host), and otherwise the note of its
/// refusal (`why: frame`), sites only.
fn frame_refusal(uri: &str, from: &str, app_url: &str, mod_host: Option<&str>) -> Option<WebNote> {
    let own = match mod_host {
        Some(h) => modview::nav_allowed(uri, h),
        None => app::nav_allowed(uri, app_url),
    };
    (!(uri == "about:blank" || uri == "about:srcdoc" || own))
        .then(|| WebNote::new(NoteKind::NavRefused, uri, from).detail("frame"))
}

/// No external program is launched from the page (a mailto: or custom scheme would carry the page's data out
/// through another program, past the proxy). A refused link is noted for the diagnostics log.
fn refuse_external_uris(webview: &ICoreWebView2, sink: ViewSink) -> Result<(), String> {
    let w18 = webview
        .cast::<ICoreWebView2_18>()
        .map_err(|_| "this WebView2 Runtime cannot seal a mini-app".to_string())?;
    let h = LaunchingExternalUriSchemeEventHandler::create(Box::new(move |w, args| {
        if let Some(args) = args {
            // SAFETY: `args` and `w` are the live arguments of this callback.
            unsafe {
                let uri = get_string(|p| args.Uri(p));
                let from = w.map(|w| get_string(|p| w.Source(p))).unwrap_or_default();
                let _ = args.SetCancel(true);
                let note = app_link_refused(&uri, &from);
                sink.send(|tab| WebEvent::Note { tab, note });
                sink.send(|tab| WebEvent::Refused { tab, url: uri });
            }
        }
        Ok(())
    }));
    let mut t = 0i64;
    // SAFETY: the view and the handler are live COM objects; `t` is a valid out value.
    unsafe { w18.add_LaunchingExternalUriScheme(&h, &mut t) }
        .map_err(|e| format!("the mini-app's launch wall: {}", e.message()))
}

/// One web panel's (or pop-up's) app links (rule 252): where they are told and the last one told, so a link the browser
/// says twice within a second (its navigation, then its launch) is asked about once.
#[derive(Clone)]
struct AppLinks {
    sink: ViewSink,
    seen: Rc<RefCell<AppLinkDedupe>>,
    start: std::time::Instant,
    /// A linked computer's page opens no app here, also not after a question.
    ask: bool,
}

impl AppLinks {
    fn new(sink: ViewSink, ask: bool) -> Self {
        Self {
            sink,
            ask,
            seen: Rc::default(),
            start: std::time::Instant::now(),
        }
    }

    /// The page at `from` went to `uri`, which the browser was stopped from opening. True when it is a link to an app
    /// (`external_scheme` offers it): the window is told once (`WebEvent::AppLink`) and the log notes `why: app-link`;
    /// the caller says nothing more. False for anything else, which the caller refuses as before.
    fn offer(&self, uri: &str, from: &str) -> bool {
        if !self.ask {
            return false;
        }
        let ExternalScheme::Offer(scheme) = external_scheme(uri) else {
            return false;
        };
        let now = u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX);
        let fresh = self
            .seen
            .try_borrow_mut()
            .is_ok_and(|mut d| d.fresh(uri, now));
        if fresh {
            let note = app_link_refused(uri, from);
            self.sink.send(|tab| WebEvent::Note { tab, note });
            let site = if from.is_empty() {
                String::new()
            } else {
                site_of(from)
            };
            self.sink.send(|tab| WebEvent::AppLink {
                tab,
                uri: uri.to_string(),
                scheme,
                site,
            });
        }
        true
    }
}

/// The web panel's and its pop-ups' backstop for app links (rule 252): the browser never launches a program itself.
/// `LaunchingExternalUriScheme` fires for a scheme Windows has a handler for after the person's click, when no
/// navigation was there to stop first (a link in a frame); it is always cancelled, and an app link is asked about as
/// the navigation's is (the same memory, so one link is one question). Anything else is refused and noted, and on the
/// panel (`panel`) said in the bar. A Runtime without `ICoreWebView2_18` has no launch event: the navigation handler
/// is then the only path, as it is the first one anyway.
fn ask_external_uris(webview: &ICoreWebView2, links: AppLinks, panel: bool) {
    let Ok(w18) = webview.cast::<ICoreWebView2_18>() else {
        log::info!(
            "this WebView2 Runtime has no launch event; app links are asked about from navigations only"
        );
        return;
    };
    let h = LaunchingExternalUriSchemeEventHandler::create(Box::new(move |w, args| {
        if let Some(args) = args {
            // SAFETY: `args` and `w` are the live arguments of this callback.
            let (uri, from) = unsafe {
                let _ = args.SetCancel(true);
                (
                    get_string(|p| args.Uri(p)),
                    w.map(|w| get_string(|p| w.Source(p))).unwrap_or_default(),
                )
            };
            if !links.offer(&uri, &from) {
                let note = WebNote::new(NoteKind::NavRefused, &uri, &from).detail("scheme");
                links.sink.send(|tab| WebEvent::Note { tab, note });
                if panel {
                    links.sink.send(|tab| WebEvent::Refused { tab, url: uri });
                }
            }
        }
        Ok(())
    }));
    let mut t = 0i64;
    // SAFETY: the view and the handler are live COM objects; `t` is a valid out value.
    if let Err(e) = unsafe { w18.add_LaunchingExternalUriScheme(&h, &mut t) } {
        log::warn!("the web panel's launch backstop: {}", e.message());
    }
}

/// No frame navigates anywhere but a blank or srcdoc frame or the page's own: the app's page, or any page of
/// a mod's own host. (No cookie sweep: each app has a site of its own, and wiping the shared profile's jar
/// would log another app's tab out.)
/// A refused frame is noted for the diagnostics log (`why: frame`).
fn own_frames_only(webview: &ICoreWebView2, app: &AppSpec, sink: ViewSink) -> Result<(), String> {
    let app_url = app.url.clone();
    let mod_host = app.module.is_some().then(|| app.host.clone());
    let h = NavigationStartingEventHandler::create(Box::new(move |w, args| {
        if let Some(args) = args {
            // SAFETY: `args` and `w` are the live arguments of this callback.
            unsafe {
                let uri = get_string(|p| args.Uri(p));
                let from = w.map(|w| get_string(|p| w.Source(p))).unwrap_or_default();
                if let Some(note) = frame_refusal(&uri, &from, &app_url, mod_host.as_deref()) {
                    let _ = args.SetCancel(true);
                    sink.send(|tab| WebEvent::Note { tab, note });
                }
            }
        }
        Ok(())
    }));
    let mut t = 0i64;
    // SAFETY: the view and the handler are live COM objects; `t` is a valid out value.
    unsafe { webview.add_FrameNavigationStarting(&h, &mut t) }
        .map_err(|e| format!("the mini-app's frame wall: {}", e.message()))
}

impl Drop for WebHost {
    fn drop(&mut self) {
        self.let_go_all_dialogs();
        // A download still waiting for a yes is never saved by the host going away, and a pop-up's request the
        // browser holds is let go.
        self.cancel_downloads(None);
        self.cancel_serves(None);
        self.close_popups(None);
        // A browser this host still holds (it goes with a view still open) starts closing, and the next host waits
        // for it on its folder (rule 1788).
        let kinds: Vec<EnvKind> = self.state.envs.keys().copied().collect();
        for kind in kinds {
            if let Some(Env::Ready(engine)) = self.state.envs.remove(&kind) {
                let (dir, now) = (self.dir_of(kind), Instant::now());
                with_engines(|e| e.retire(engine.id, &dir, Some(engine.env), now));
            }
        }
        // With no host left, the window's pump still sweeps them when their time is up.
        remember_sink(&self.sink);
        if let Some(due) = with_engines(|e| e.next_due()) {
            arm_sweep(due);
        }
    }
}

impl WebHost {
    /// Closes the slot's view and frees its controller; the browser environment stays. Its pop-ups go with it.
    fn drop_view(&mut self, slot: &Slot) {
        self.let_go_dialogs(slot);
        self.cancel_downloads(Some(slot));
        self.cancel_serves(Some(slot));
        if self.close_popups(Some(slot)) {
            self.tell_popups(slot);
        }
        if let Some(view) = self.state.views.remove(slot) {
            view.shut();
        }
    }

    /// Every view goes (the host is dropped, the window is ending): as `let_go_dialogs` for each, with nobody told.
    fn let_go_all_dialogs(&self) {
        for v in self.state.views.values() {
            v.life.end();
        }
        // Let go outside the borrow: completing a deferral may run the page on at once.
        let held = std::mem::take(&mut *self.dialogs.borrow_mut());
        drop(held);
    }

    /// The slot's view is closing, failed or lost its browser: what its pages (its pop-ups' too) hold is let go, and a
    /// page opened here next starts with no file picker of the browser's own (rule 1781). The view's life ends first, so
    /// nothing its pages raise from here on is held.
    fn let_go_dialogs(&mut self, slot: &Slot) {
        if let Some(v) = self.state.views.get(slot) {
            v.life.end();
        }
        self.drop_dialogs(|h| h.slot == *slot);
        self.frame_sessions
            .borrow_mut()
            .retain(|(s, _), _| s != slot);
        if slot.is_panel() {
            self.native_on.borrow_mut().remove(&slot.owner);
        }
    }

    // ---- the web panel's pop-ups (rules 249, 250) ----

    /// Lets go of the pop-ups of one panel, or of all: every request the browser holds is completed (nothing opens)
    /// and every open pop-up is closed. True when one was open.
    fn close_popups(&mut self, slot: Option<&Slot>) -> bool {
        let (asks, views) = self.popups.borrow_mut().drain(slot);
        drop(asks);
        let had = !views.is_empty();
        for v in views {
            v.shut();
        }
        had
    }

    /// What shows in the panel of `slot`: the pop-up on top, else the page.
    fn front(&self, slot: &Slot) -> Option<Live> {
        let top = self.popups.borrow().top(slot).cloned();
        top.or_else(|| self.live(slot).cloned())
    }

    /// Puts what shows in the panel where the panel is and as shown as the panel (a pop-up opened or closed).
    fn show_front(&self, slot: &Slot) {
        let Some(view) = self.state.views.get(slot) else {
            return;
        };
        let (bounds, visible) = (view.bounds, view.visible);
        if let Some(front) = self.front(slot) {
            front.place(bounds, visible);
        }
    }

    /// Tells the window the sites of the panel's pop-ups (its strip).
    fn tell_popups(&self, slot: &Slot) {
        if !slot.is_panel() {
            return;
        }
        let sites = self.popups.borrow().sites(slot);
        ViewSink::new(&self.sink, slot).send(|tab| WebEvent::Popups { tab, sites });
    }

    /// Lets a waiting pop-up's request go: nothing opens.
    fn let_go_popup(&self, id: u64) {
        let ask = self.popups.borrow_mut().take(id);
        drop(ask);
    }

    /// A page's request for a pop-up is held: its view is made on its opener's browser, in Flare's window.
    fn start_popup(&mut self, id: u64) {
        let Some(slot) = self.popups.borrow().waiting_slot(id).cloned() else {
            return;
        };
        let env = match self.state.envs.get(&self.kind_of(&slot)) {
            Some(Env::Ready(e)) => Some(e.env.clone()),
            _ => None,
        };
        let Some(env) = env.filter(|_| self.live(&slot).is_some()) else {
            // The panel closed, or its browser went, while the request waited.
            self.let_go_popup(id);
            return;
        };
        let (inbox, sink) = (Rc::clone(&self.inbox), Arc::clone(&self.sink));
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |err, controller| {
                let result = match err {
                    Ok(()) => controller.ok_or_else(|| "the browser gave no view".to_string()),
                    Err(e) => Err(e.message()),
                };
                inbox
                    .borrow_mut()
                    .push_back(Inbound::PopupController { id, result });
                sink(WebEvent::Pump);
                Ok(())
            },
        ));
        // SAFETY: `parent` is Flare's own live window on this thread; the handler is a live COM object.
        // sync-ok: WebView2 objects are thread-affine to the UI STA; one call per pop-up
        if unsafe { env.CreateCoreWebView2Controller(self.parent(), &handler) }.is_err() {
            self.let_go_popup(id);
            return;
        }
        wake_after(&self.sink, START_LIMIT);
    }

    /// A pop-up's controller arrived: it is set up, handed to the browser for the page's window, and shown over the
    /// page in the panel, which waits hidden behind it. The request is completed whatever happens here.
    fn adopt_popup(&mut self, id: u64, result: Result<ICoreWebView2Controller, String>) {
        let taken = self.popups.borrow_mut().take(id);
        let Some((slot, ask)) = taken else {
            // Let go meanwhile (the panel closed): the view is not wanted.
            if let Ok(c) = result {
                // SAFETY: closing a controller we own.
                let _ = unsafe { c.Close() };
            }
            return;
        };
        let controller = match result {
            Ok(c) if self.live(&slot).is_some() => c,
            Ok(c) => {
                // SAFETY: closing a controller we own.
                let _ = unsafe { c.Close() };
                return;
            }
            Err(why) => {
                log::info!("a pop-up's view could not be made: {why}");
                return;
            }
        };
        let webview = match self.configure_popup(&slot, id, &controller) {
            Ok(w) => w,
            Err(why) => {
                log::info!("a pop-up's view could not be set up: {why}");
                // SAFETY: closing a controller we own.
                let _ = unsafe { controller.Close() };
                return;
            }
        };
        // SAFETY: the event argument is live until its deferral completes (when `ask` is let go).
        if unsafe { ask.args.SetNewWindow(&webview) }.is_err() {
            // SAFETY: closing a controller we own.
            let _ = unsafe { controller.Close() };
            return;
        }
        let site = ask.site.clone();
        // Completed: the pop-up's page opens in its view.
        drop(ask);
        if matches!(self.kind_of(&slot), EnvKind::Remote(..)) {
            // Its opener may have put frames in it already, which the script of the view never ran in.
            let ask = serde_json::json!({ "source": REMOTE_SCRIPT, "runImmediately": true });
            let method = "Page.addScriptToEvaluateOnNewDocument";
            native_ui::cdp_quiet(&webview, None, method, &ask.to_string());
        }
        let quiet = matches!(self.kind_of(&slot), EnvKind::Remote(..));
        let live = Live::new(controller, webview, Vec::new(), quiet);
        // What showed until now (the page, or the pop-up below) waits hidden behind the new one.
        if let Some(below) = self.front(&slot) {
            below.show(false);
        }
        self.popups.borrow_mut().push(&slot, id, site, live);
        self.show_front(&slot);
        self.tell_popups(&slot);
    }

    /// A pop-up closes (its page's `window.close()`, its process, the strip's Close): the next one down, or the page,
    /// shows again.
    fn remove_popup(&mut self, id: u64) {
        let closed = self.popups.borrow_mut().close(id);
        let Some((slot, live, top)) = closed else {
            return;
        };
        self.drop_dialogs(|h| h.popup == Some(id));
        live.shut();
        self.frame_sessions
            .borrow_mut()
            .remove(&(slot.clone(), Some(id)));
        if top {
            self.show_front(&slot);
        }
        self.tell_popups(&slot);
    }

    /// A pop-up's page moved: the strip names the new site (not a blank page the opener is still writing into).
    fn popup_moved(&mut self, id: u64, url: &str) {
        if url.is_empty() || url.eq_ignore_ascii_case("about:blank") {
            return;
        }
        let changed = self.popups.borrow_mut().set_site(id, site_of(url));
        if changed && let Some(slot) = self.popups.borrow().slot_of(id).cloned() {
            self.tell_popups(&slot);
        }
    }

    /// Opens the slot's view for `url`, as a mini-app's (or a mod's) when `app` is given. A view of the other
    /// kind is closed first: a web page never gets an app's wall and an app is never left on the web panel's
    /// profile.
    fn put_view(
        &mut self,
        slot: &Slot,
        url: &str,
        app: Option<AppSpec>,
        remote: Option<(Computer, Side)>,
        bounds: PhysRect,
        visible: bool,
    ) {
        let kind = match remote {
            Some((computer, side)) => EnvKind::Remote(computer, side),
            None => EnvKind::of(app.as_ref()),
        };
        if self.state.views.get(slot).is_some_and(|v| {
            v.kind() != kind || v.app.as_ref().map(|a| &a.host) != app.as_ref().map(|a| &a.host)
        }) {
            // Swapped in the same browser: the environment stays, so a mini-app updated again and
            // again does not restart it.
            self.drop_view(slot);
        }
        if let Some(v) = self.state.views.get_mut(slot) {
            v.url = url.to_string();
            v.bounds = bounds;
            v.visible = visible;
            if v.live.is_some() {
                self.set_view_bounds(slot, bounds);
                self.set_view_visible(slot, visible);
                self.go_to(slot, url);
            }
            return;
        }
        self.new_view(slot, url, app, remote, bounds, visible);
        // A browser the swapped-out view alone used goes now (a different kind of view was put in).
        self.drop_idle_envs();
        self.ensure(slot);
    }

    /// Puts a view with no controller yet in the slot, which has none.
    fn new_view(
        &mut self,
        slot: &Slot,
        url: &str,
        app: Option<AppSpec>,
        remote: Option<(Computer, Side)>,
        bounds: PhysRect,
        visible: bool,
    ) {
        let generation = self.next_generation(slot);
        self.state.views.insert(
            slot.clone(),
            View {
                generation,
                life: ViewLife::new(),
                asked: None,
                pending: None,
                app,
                remote,
                trail: Rc::default(),
                over: Rc::default(),
                crossed: Crossed::default(),
                behind: None,
                creating: false,
                live: None,
                url: url.to_string(),
                bounds,
                visible,
                page: Rc::default(),
            },
        );
    }

    /// The view of a linked computer goes on at `url` in the computer's other browser. A page of the computer waits
    /// behind the public one, hidden, with its history and its storage: a sign-in that comes back finds what the page
    /// kept there. A public page is closed when the person goes back.
    fn cross(&mut self, slot: &Slot, url: &str, by: By) {
        let Some(v) = self.state.views.get_mut(slot) else {
            return;
        };
        let Some((computer, side)) = v.remote else {
            return;
        };
        if matches!(by, By::Flare) {
            // A page's way over that is still under way in this view ends.
            v.over.give_up(Next::Back);
        }
        if !v.crossed.again(Instant::now()) {
            log::warn!("a linked computer's page went to and fro too often and was stopped");
            if let Some(l) = &v.live {
                v.over.step_off(&l.webview);
            }
            let url = url.to_string();
            self.view_sink(slot)
                .send(|tab| WebEvent::Refused { tab, url });
            return;
        }
        if v.behind.is_some() {
            self.uncover(slot);
            match by {
                By::Flare => self.go_to(slot, url),
                By::Page { .. } => self.led_to(slot, url),
            }
            return;
        }
        let (bounds, visible, page, crossed) = (v.bounds, v.visible, v.page.get(), v.crossed);
        // The panel is the same one: what the window allowed it stays.
        let native = self.native_on.borrow().contains(&slot.owner);
        let over = Rc::clone(&v.over);
        let started = |l: &Live| {
            // SAFETY: `webview` is a live COM object.
            let at = get_string(|p| unsafe { l.webview.Source(p) });
            // A server sent the way over on at once: the page before the empty one is what waits.
            over.step_off(&l.webview) || !matches!(at.as_str(), "" | EMPTY)
        };
        let behind = if side == Side::Host && v.live.as_ref().is_some_and(started) {
            self.drop_dialogs(|h| h.slot == *slot);
            if self.close_popups(Some(slot)) {
                self.tell_popups(slot);
            }
            // Nobody sees the page while it waits: it may show none of the browser's own windows.
            if let Some(l) = self.live(slot) {
                self.intercept_all(&l.webview, slot, None, true);
            }
            self.state.views.remove(slot).map(|v| {
                v.life.rest();
                if let Some(l) = &v.live {
                    l.show(false);
                }
                Behind {
                    view: Box::new(v),
                    frames: self
                        .frame_sessions
                        .borrow_mut()
                        .remove(&(slot.clone(), None)),
                }
            })
        } else {
            self.drop_view(slot);
            None
        };
        let to = match side {
            Side::Host => Side::Public,
            Side::Public => Side::Host,
        };
        self.new_view(slot, url, None, Some((computer, to)), bounds, visible);
        if let Some(v) = self.state.views.get_mut(slot) {
            v.page.set(page);
            if let By::Page { from } = by {
                v.trail = Rc::new(RefCell::new(Trail::sent_from(from, url)));
                v.over.begin(url, false);
            }
            v.crossed = crossed;
            v.behind = behind;
        }
        if native {
            self.native_on.borrow_mut().insert(slot.owner.clone());
        }
        self.drop_idle_envs();
        self.ensure(slot);
    }

    /// Closes the public page in front and shows the computer's page behind it again, as it was.
    fn uncover(&mut self, slot: &Slot) {
        let Some(v) = self.state.views.get_mut(slot) else {
            return;
        };
        let Some(Behind { view, frames }) = v.behind.take() else {
            return;
        };
        let (bounds, visible, page, crossed) = (v.bounds, v.visible, v.page.get(), v.crossed);
        let native = self.native_on.borrow().contains(&slot.owner);
        self.drop_view(slot);
        let mut view = *view;
        view.life.wake();
        (view.bounds, view.visible, view.crossed) = (bounds, visible, crossed);
        self.state.views.insert(slot.clone(), view);
        if let Some(f) = frames {
            self.frame_sessions
                .borrow_mut()
                .insert((slot.clone(), None), f);
        }
        if native {
            self.native_on.borrow_mut().insert(slot.owner.clone());
        }
        if let Some(l) = self.live(slot) {
            self.intercept_all(&l.webview, slot, None, !native);
        }
        self.set_page(&slot.owner, page);
        self.show_front(slot);
        self.tell_page(slot);
        self.drop_idle_envs();
    }

    /// Tells the window what the slot's page is now, as its own events would.
    fn tell_page(&self, slot: &Slot) {
        let Some(l) = self.live(slot) else { return };
        // SAFETY: `webview` is a live COM object.
        let (url, title, can_back, can_forward) = unsafe {
            (
                get_string(|p| l.webview.Source(p)),
                get_string(|p| l.webview.DocumentTitle(p)),
                get_bool(|b| l.webview.CanGoBack(b)),
                get_bool(|b| l.webview.CanGoForward(b)),
            )
        };
        let sink = self.view_sink(slot);
        if self
            .state
            .views
            .get(slot)
            .is_none_or(|v| !v.over.hides(&url))
        {
            sink.send(|tab| WebEvent::Url { tab, url });
            sink.send(|tab| WebEvent::Title { tab, title });
        }
        sink.send(|tab| WebEvent::History {
            tab,
            can_back,
            can_forward,
        });
    }

    /// A page of the other browser led the person to `url`, and the slot's view has a page: an empty one takes its place,
    /// and sends the view on.
    fn led_to(&mut self, slot: &Slot, url: &str) {
        let sink = self.view_sink(slot);
        let Some(v) = self.state.views.get_mut(slot) else {
            return;
        };
        v.url = url.to_string();
        v.over.begin(url, true);
        if let Some(l) = &v.live {
            lead_over(&l.webview, &v.over, sink);
        }
    }

    /// Sends the slot's view to `url`.
    fn go_to(&mut self, slot: &Slot, url: &str) {
        // A page's way over that waits its turn came before this one.
        let before = |i: &Inbound| matches!(i, Inbound::Cross { slot: s, .. } if s == slot);
        self.inbox.borrow_mut().retain(|i| !before(i));
        // Flare's own word for where to go: the browser is the address's, before anything is asked for.
        let side = self.state.views.get(slot).and_then(|v| v.remote);
        if side.is_some_and(|(_, side)| side != side_for(url)) {
            self.cross(slot, url, By::Flare);
            return;
        }
        if let Some(v) = self.state.views.get_mut(slot) {
            v.url = url.to_string();
            v.trail.borrow_mut().no_way_back();
            v.over.give_up(Next::Rest);
            v.over.mine.replace(Some(url.to_string()));
            if v.live.is_none() {
                v.over.empty.set(false);
            }
            if let Some(l) = &v.live {
                go_by_flare(&l.webview, url, v.remote.is_some());
            }
        }
    }
}

impl WebHost {
    /// Takes a still of what shows in `slot`; answered by its `WebEvent::Still`, also when none could be taken.
    fn capture_slot(&self, slot: &Slot, token: u64) {
        let events = ViewSink::new(&self.sink, slot);
        let none = || {
            events.send(|tab| WebEvent::Still {
                tab,
                token,
                png: None,
            });
        };
        // The still is of what shows: the pop-up on top, else the page.
        let Some(l) = self.front(slot) else {
            none();
            return;
        };
        // SAFETY: a null argument asks for a new stream.
        let Some(stream) = (unsafe { SHCreateMemStream(None) }) else {
            none();
            return;
        };
        let (sink, held) = (ViewSink::new(&self.sink, slot), stream.clone());
        let h = CapturePreviewCompletedHandler::create(Box::new(move |err| {
            let png = err.ok().and_then(|()| read_stream(&held));
            sink.send(|tab| WebEvent::Still { tab, token, png });
            Ok(())
        }));
        // SAFETY: `webview`, the stream and the handler are live COM objects.
        let r = unsafe {
            l.webview
                .CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &h)
        };
        if r.is_err() {
            none();
        }
    }

    fn focus_slot(&self, slot: &Slot) {
        if let Some(l) = self.front(slot) {
            // SAFETY: `controller` is a live COM object.
            let _ = unsafe {
                l.controller
                    .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
            };
        }
    }
}

impl WebBackend for WebHost {
    fn open(&mut self, tab: &str, url: &str, bounds: PhysRect, visible: bool) {
        self.put_view(&Slot::panel(tab), url, None, None, bounds, visible);
    }

    fn open_remote(
        &mut self,
        tab: &str,
        remote: &RemoteBrowser,
        url: &str,
        bounds: PhysRect,
        visible: bool,
    ) {
        let (slot, computer) = (Slot::panel(tab), remote.computer);
        self.remotes.insert(computer, remote.clone());
        if self.computer_of(tab) == Some(computer) {
            if let Some(v) = self.state.views.get_mut(&slot) {
                (v.bounds, v.visible) = (bounds, visible);
            }
            self.show_front(&slot);
            self.go_to(&slot, url);
            return;
        }
        let at = Some((computer, side_for(url)));
        self.put_view(&slot, url, None, at, bounds, visible);
    }

    fn computer_of(&self, tab: &str) -> Option<Computer> {
        let v = self.state.views.get(&Slot::panel(tab))?;
        v.remote.map(|(computer, _)| computer)
    }

    fn open_view(&mut self, slot: &Slot, app: AppSpec, bounds: PhysRect, visible: bool) {
        // (The chat has a call of its own, `open_chat`.)
        if !slot.is_panel() && app.module.is_none() {
            // A bar or a background page is a plugin's only: no view is made for anything else.
            self.drop_view(slot);
            self.fail(slot, "only a plugin's page opens here", false);
            self.drop_idle_envs();
            return;
        }
        let url = app.url.clone();
        self.put_view(slot, &url, Some(app), None, bounds, visible);
    }

    fn open_chat(&mut self, doc: Arc<str>, bounds: PhysRect, visible: bool) -> bool {
        *self.chat_doc.borrow_mut() = doc;
        let slot = Slot::chat();
        // A view that is there keeps its page: only its place is new.
        if self.state.views.contains_key(&slot) {
            self.set_view_bounds(&slot, bounds);
            self.set_view_visible(&slot, visible);
        } else {
            let app = chatview::spec();
            let url = app.url.clone();
            self.put_view(&slot, &url, Some(app), None, bounds, visible);
        }
        true
    }

    fn focus_view(&mut self, slot: &Slot) {
        if slot.is_panel() || slot.kind == ViewKind::Chat {
            self.focus_slot(slot);
        }
    }

    fn capture_view(&mut self, slot: &Slot, token: u64) {
        self.capture_slot(slot, token);
    }

    fn set_chat_key_filter(&mut self, filter: KeyFilter) {
        *self.chat_filter.borrow_mut() = Some(filter);
    }

    fn navigate(&mut self, tab: &str, url: &str) {
        self.go_to(&Slot::panel(tab), url);
    }

    fn go(&mut self, tab: &str, nav: Nav) {
        let slot = Slot::panel(tab);
        // One step back from the first public page is the linked computer's page behind it.
        if nav == Nav::Back
            && self
                .state
                .views
                .get(&slot)
                .is_some_and(|v| v.behind.is_some())
            && self
                .live(&slot)
                // SAFETY: `webview` is a live COM object.
                .is_none_or(|l| !get_bool(|b| unsafe { l.webview.CanGoBack(b) }))
        {
            self.uncover(&slot);
            return;
        }
        if let Some(l) = self.panel(tab) {
            let over = self.state.views.get(&slot).map(|v| Rc::clone(&v.over));
            if over.is_some_and(|o| o.takes(&l.webview, nav, self.view_sink(&slot))) {
                return;
            }
            // SAFETY: `webview` is a live COM object.
            let _ = unsafe {
                match nav {
                    Nav::Back => l.webview.GoBack(),
                    Nav::Forward => l.webview.GoForward(),
                    Nav::Reload => l.webview.Reload(),
                    Nav::Stop => l.webview.Stop(),
                }
            };
        }
    }

    /// What shows in the slot follows: the page, or the pop-up on top of it (the page waits hidden behind).
    fn set_view_bounds(&mut self, slot: &Slot, bounds: PhysRect) {
        if let Some(v) = self.state.views.get_mut(slot) {
            v.bounds = bounds;
        }
        if let Some(l) = self.front(slot) {
            // SAFETY: `controller` is a live COM object.
            let _ = unsafe { l.controller.SetBounds(to_rect(bounds)) };
        }
    }

    /// Changes the plain web page's emulation and never its rectangle (`set_view_bounds`). A view not live yet gets it
    /// from `go_live`.
    fn set_page(&mut self, tab: &str, ask: PageAsk) {
        let slot = Slot::panel(tab);
        let Some(v) = self.state.views.get(&slot).filter(|v| v.app.is_none()) else {
            return;
        };
        let old = v.page.replace(ask);
        if let Some(l) = &v.live {
            self.emulate(&l.webview, &slot, old, ask);
        }
    }

    fn parent_moved(&mut self) {
        let mut all: Vec<Live> = self
            .state
            .views
            .values()
            .filter_map(|v| v.live.clone())
            .collect();
        all.extend(self.popups.borrow().views().cloned());
        for l in all {
            // SAFETY: `controller` is a live COM object.
            let _ = unsafe { l.controller.NotifyParentWindowPositionChanged() };
        }
    }

    fn set_view_visible(&mut self, slot: &Slot, visible: bool) {
        if let Some(v) = self.state.views.get_mut(slot) {
            v.visible = visible;
        }
        if let Some(l) = self.front(slot) {
            l.show(visible);
        }
    }

    fn capture_still(&mut self, tab: &str, token: u64) {
        self.capture_slot(&Slot::panel(tab), token);
    }

    /// Only a tab's panel (the pop-up on top, when one is open) and the chat take the keyboard: a bar or a background
    /// page never does.
    fn focus(&mut self, tab: &str) {
        self.focus_slot(&Slot::panel(tab));
    }

    fn close_view(&mut self, slot: &Slot) {
        self.drop_view(slot);
        // A browser no view uses is closed with its last view (a later open makes it again).
        self.drop_idle_envs();
    }

    fn close_popup(&mut self, tab: &str) {
        let top = self.popups.borrow().top_id(&Slot::panel(tab));
        if let Some(id) = top {
            self.remove_popup(id);
        }
    }

    fn close_all(&mut self) {
        self.let_go_all_dialogs();
        self.cancel_downloads(None);
        self.cancel_serves(None);
        self.close_popups(None);
        for (_, view) in self.state.views.drain() {
            view.shut();
        }
        self.frame_sessions.borrow_mut().clear();
        self.inbox.borrow_mut().clear();
        self.state.envs.clear();
        // The window is ending: nothing is kept or waited for.
        drop_engines();
    }

    fn answer_download(&mut self, id: u64, save: bool) {
        self.finish_download(id, save);
    }

    fn answer_dialog(&mut self, id: u64, accept: bool, text: &str) {
        let Some(mut h) = self.dialogs.borrow_mut().remove(&id) else {
            return;
        };
        match &mut h.args {
            HeldArgs::Script(a) if accept => {
                let text = wide(text);
                // SAFETY: the event argument is a live COM object kept since the callback; `text` is NUL-terminated
                // and outlives the call. The deferral completes when `h` drops.
                unsafe {
                    let _ = a.SetResultText(PCWSTR(text.as_ptr()));
                    let _ = a.Accept();
                }
            }
            HeldArgs::SaveAs(_, through) => *through = accept,
            // A sign-in is answered by `answer_sign_in`; here it is cancelled.
            _ => {}
        }
        drop(h);
    }

    fn answer_sign_in(&mut self, id: u64, user: &str, password: &str) {
        let Some(h) = self.dialogs.borrow_mut().remove(&id) else {
            return;
        };
        native_ui::sign_in(h, user, password);
    }

    fn allow_native_ui(&mut self, tab: &str, on: bool) {
        self.native_on(tab, on);
    }

    fn show_print(&mut self, tab: &str, popup: Option<u64>) {
        self.print_ui(tab, popup);
    }

    fn runtime_checked(&mut self, result: Result<String, String>) {
        // The answer is not tied to a kind: it settles every browser that is waiting for it.
        let waiting: Vec<EnvKind> = self
            .state
            .envs
            .iter()
            .filter(|(_, e)| matches!(e, Env::Checking { .. }))
            .map(|(k, _)| *k)
            .collect();
        for kind in waiting {
            self.state.envs.remove(&kind);
            let slots = self.slots_of(kind);
            if slots.is_empty() {
                // Everyone left while the question was out.
                continue;
            }
            match &result {
                Err(why) => {
                    for s in slots {
                        self.fail(&s, why, true);
                    }
                }
                Ok(version) => {
                    log::info!("WebView2 runtime {version}");
                    let attempt = with_engines(Engines::next_id);
                    self.note(WebNote::engine("create", kind.word(), None));
                    match self.start_env(kind, attempt) {
                        Ok(()) => {
                            self.state.envs.insert(
                                kind,
                                Env::Creating {
                                    since: Instant::now(),
                                    attempt,
                                },
                            );
                            self.wake_in(START_LIMIT);
                        }
                        Err(why) => {
                            for s in slots {
                                self.fail(&s, &why, false);
                            }
                        }
                    }
                }
            }
        }
    }

    fn pump(&mut self) {
        // Files the serve workers have read are handed to the browser first.
        let ready: Vec<_> = self
            .served
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for (id, r) in ready {
            self.finish_serve(id, r);
        }
        self.take_inbox();
        // After what has arrived: a browser or a view that came while the window was busy (or the PC asleep) is taken,
        // not timed out with its answer already waiting here.
        self.check_times();
    }

    fn controllers(&self) -> usize {
        self.state.views.len()
    }

    fn set_key_filter(&mut self, filter: KeyFilter) {
        *self.filter.borrow_mut() = Some(filter);
    }

    fn cdp(&mut self, tab: &str, id: u64, method: &str, params: &str) {
        let name = tab.to_string();
        let Some(l) = self.panel(tab) else {
            (self.sink)(WebEvent::Cdp {
                tab: name,
                id,
                result: Err("no web view".to_string()),
            });
            return;
        };
        let (sink, held_tab) = (Arc::clone(&self.sink), name.clone());
        let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |err, json| {
            let result = match err {
                Ok(()) => Ok(json),
                Err(e) if json.is_empty() => Err(e.message()),
                Err(e) => Err(format!("{} {json}", e.message())),
            };
            sink(WebEvent::Cdp {
                tab: held_tab.clone(),
                id,
                result,
            });
            Ok(())
        }));
        // The one call whose place is not in the page's own pixels when the page is scaled down to fit.
        let k = self
            .state
            .views
            .get(&Slot::panel(tab))
            .and_then(|v| v.page.get().size)
            .map_or(1.0, |s| s.k);
        let (m, p) = (wide(method), wide(&scaled_mouse(method, params, k)));
        // SAFETY: `webview` and the handler are live COM objects; both strings are NUL-terminated and
        // outlive the call.
        let r = unsafe {
            l.webview
                .CallDevToolsProtocolMethod(PCWSTR(m.as_ptr()), PCWSTR(p.as_ptr()), &h)
        };
        if let Err(e) = r {
            (self.sink)(WebEvent::Cdp {
                tab: name,
                id,
                result: Err(e.message()),
            });
        }
    }

    fn post_to_view(&mut self, slot: &Slot, json: &str) {
        let hears = self.state.views.get(slot).is_some_and(|v| {
            v.app
                .as_ref()
                .is_some_and(|a| a.module.is_some() || chatview::is_chat(a))
        });
        if !hears {
            return;
        }
        if let Some(l) = self.live(slot) {
            let j = wide(json);
            // SAFETY: `webview` is a live COM object; `j` is NUL-terminated and outlives the call.
            let _ = unsafe { l.webview.PostWebMessageAsJson(PCWSTR(j.as_ptr())) };
        }
    }

    fn set_zoom(&mut self, tab: &str, factor: f64) {
        if let Some(l) = self.panel(tab) {
            // SAFETY: `controller` is a live COM object.
            let _ = unsafe { l.controller.SetZoomFactor(factor) };
        }
    }

    fn run_script(&mut self, tab: &str, id: u64, js: &str) {
        let Some(l) = self.panel(tab) else {
            (self.sink)(WebEvent::Script {
                id,
                result: Err("no web view".to_string()),
            });
            return;
        };
        let sink = Arc::clone(&self.sink);
        if self.computer_of(tab).is_some() {
            if let Err(e) = script_without_click(&l.webview, js, move |result| {
                sink(WebEvent::Script { id, result });
            }) {
                (self.sink)(WebEvent::Script {
                    id,
                    result: Err(e.message()),
                });
            }
            return;
        }
        let h = ExecuteScriptCompletedHandler::create(Box::new(move |err, json| {
            sink(WebEvent::Script {
                id,
                result: err.map(|()| json).map_err(|e| e.message()),
            });
            Ok(())
        }));
        let script = wide(js);
        // SAFETY: `webview` and the handler are live; `script` is NUL-terminated and outlives the call.
        let r = unsafe { l.webview.ExecuteScript(PCWSTR(script.as_ptr()), &h) };
        if let Err(e) = r {
            (self.sink)(WebEvent::Script {
                id,
                result: Err(e.message()),
            });
        }
    }

    fn probe_view(&self, slot: &Slot) -> Option<ControllerProbe> {
        let l = self.live(slot)?;
        let mut r = RECT::default();
        let mut pid = 0u32;
        // SAFETY: `controller` and `webview` are live COM objects; the out values are valid.
        let (visible, url, title, profile, private, autofill) = unsafe {
            let _ = l.controller.Bounds(&mut r);
            let _ = l.webview.BrowserProcessId(&mut pid);
            let profile = l
                .webview
                .cast::<ICoreWebView2_13>()
                .and_then(|w| w.Profile())
                .map(|p| {
                    (
                        get_string(|s| p.ProfileName(s)),
                        get_bool(|b| p.IsInPrivateModeEnabled(b)),
                    )
                })
                .unwrap_or_default();
            (
                get_bool(|b| l.controller.IsVisible(b)),
                get_string(|p| l.webview.Source(p)),
                get_string(|p| l.webview.DocumentTitle(p)),
                profile.0,
                profile.1,
                autofill_on(&l.webview),
            )
        };
        let open: Vec<Live> = self
            .popups
            .borrow()
            .open_of(slot)
            .iter()
            .map(|o| o.view.clone())
            .collect();
        let popups = open
            .iter()
            .map(|p| {
                let mut b = RECT::default();
                // SAFETY: the pop-up's controller and page are live COM objects; `b` is a valid out value.
                unsafe {
                    let _ = p.controller.Bounds(&mut b);
                    PopupProbe {
                        bounds: from_rect(b),
                        visible: get_bool(|v| p.controller.IsVisible(v)),
                        url: get_string(|s| p.webview.Source(s)),
                        autofill: autofill_on(&p.webview),
                    }
                }
            })
            .collect();
        Some(ControllerProbe {
            bounds: from_rect(r),
            visible,
            child_windows: self.child_windows(),
            url,
            title,
            browser_pid: pid,
            profile,
            private,
            autofill,
            muted: l
                .webview
                .cast::<ICoreWebView2_8>()
                // SAFETY: a live COM object and a valid out value.
                .is_ok_and(|w| get_bool(|b| unsafe { w.IsMuted(b) })),
            popups,
        })
    }
}

/// The page offers to save passwords and fills them in, and fills in forms.
fn autofill_on(webview: &ICoreWebView2) -> bool {
    // SAFETY: `webview` is a live COM object; the getters take valid out values.
    unsafe {
        webview
            .Settings()
            .and_then(|s| s.cast::<ICoreWebView2Settings4>())
            .is_ok_and(|s4| {
                get_bool(|b| s4.IsPasswordAutosaveEnabled(b))
                    && get_bool(|b| s4.IsGeneralAutofillEnabled(b))
            })
    }
}

/// The extra browser arguments of a browser of `kind`. The web panel's has none. A mini-app's has the WebRTC policy and
/// either a proxy that is not there (no network) or Flare's filtering proxy (`https:` granted); the plugins' sealed
/// one has the sealed mini-apps' arguments, the networked one the filtering proxy and its resolver rules. The proxy's
/// port is fixed for the process, so a browser that was dropped while idle and made again gets the same arguments for
/// its folder. An error when the proxy could not start: a networked browser is then not made at all. A linked computer's
/// come with it (`RemoteBrowser::arguments`).
fn env_arguments(kind: EnvKind) -> Result<Option<String>, String> {
    Ok(match kind {
        EnvKind::Web => None,
        EnvKind::AppSealed | EnvKind::Plugin | EnvKind::Chat => Some(app::browser_arguments(None)),
        EnvKind::AppNet => Some(app::browser_arguments(Some(netproxy::port()?))),
        EnvKind::PluginNet => Some(modview::net_browser_arguments(netproxy::port()?)),
        EnvKind::Remote(..) => return Err("a linked computer brings its own arguments".into()),
    })
}

/// Before a mini-app's browser starts: takes out of this process the variables that would replace the
/// arguments, profile and runtime Flare passes (removed on the UI thread just before the loader reads
/// them), and refuses the app when a Windows policy holds such a value (it cannot be removed, and a
/// browser without its walls must not start).
fn seal_against_overrides() -> Result<(), String> {
    for name in app::OVERRIDE_ENV_VARS {
        // SAFETY: called on the UI thread; the loader reads these only when it creates the
        // environment right after, on this same thread.
        unsafe { std::env::remove_var(name) };
    }
    let found: Vec<String> = app::OVERRIDE_POLICY_KEYS
        .iter()
        .filter(|k| policy_key_has_values(k))
        .map(|k| k.to_string())
        .collect();
    app::override_refusal(&found).map_or(Ok(()), Err)
}

/// Does `Software\Policies\Microsoft\Edge\WebView2\<key>` hold a value in HKCU or HKLM?
fn policy_key_has_values(key: &str) -> bool {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW,
        RegQueryInfoKeyW,
    };
    let path = wide(&format!(r"Software\Policies\Microsoft\Edge\WebView2\{key}"));
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .any(|root| {
            let mut h: HKEY = std::ptr::null_mut();
            // SAFETY: `path` is NUL-terminated; `h` is a valid out value, closed below once opened.
            unsafe {
                if RegOpenKeyExW(root, path.as_ptr(), 0, KEY_READ, &mut h) != 0 {
                    return false;
                }
                let mut values = 0u32;
                let rc = RegQueryInfoKeyW(
                    h,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut values,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                RegCloseKey(h);
                rc != 0 || values > 0
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_that_goes_to_and_fro_between_two_browsers_is_stopped() {
        let (mut c, t) = (Crossed::default(), Instant::now());
        for _ in 0..Crossed::MOST {
            assert!(c.again(t));
        }
        assert!(!c.again(t + Crossed::WITHIN));
        assert!(c.again(t + Crossed::WITHIN * 2), "a person who clicks on");
    }

    #[test]
    fn a_step_to_an_empty_page_goes_on_to_the_one_behind_it() {
        let to = |at: usize, urls: &[&str]| {
            let entries: Vec<_> = urls
                .iter()
                .enumerate()
                .map(|(n, url)| serde_json::json!({ "id": n + 10, "url": url }))
                .collect();
            let answer = serde_json::json!({ "currentIndex": at, "entries": entries });
            past_empty(&answer.to_string())
        };
        let (a, b) = ("http://localhost:1/", "http://localhost:1/b");
        assert_eq!(to(2, &[a, EMPTY, b]), Some(10), "back");
        assert_eq!(to(0, &[a, EMPTY, b]), Some(12), "forward");
        assert_eq!(to(0, &[a, EMPTY]), None);
        assert_eq!(to(1, &[EMPTY, b]), None);
        assert_eq!(to(1, &[a, b]), None);
        assert_eq!(past_empty("{}"), None);
        assert_eq!(past_empty(""), None);
    }

    #[test]
    fn a_view_that_waits_says_nothing_until_it_is_shown_again() {
        let life = ViewLife::new();
        life.rest();
        assert!(!life.alive() && life.resting());
        life.wake();
        assert!(life.alive() && !life.resting());
        life.rest();
        life.end();
        life.wake();
        assert!(!life.alive() && !life.resting(), "an ended view stays so");
    }

    #[test]
    fn a_script_run_without_a_click_answers_as_any_other() {
        for (answer, value) in [
            (r#"{"result":{"type":"string","value":"a"}}"#, "\"a\""),
            (
                r#"{"result":{"type":"object","value":{"a":[1]}}}"#,
                r#"{"a":[1]}"#,
            ),
            (r#"{"result":{"type":"undefined"}}"#, "null"),
            (r#"{"result":{"value":"x"},"exceptionDetails":{}}"#, "null"),
            ("", "null"),
        ] {
            assert_eq!(script_value(answer), value);
        }
    }

    /// A dialog is held only for a view that is still there: not for a closed one, nor for a pop-up that closed or was
    /// never opened (rules 1781, 1787). A held one nobody lets go would keep its page waiting for ever.
    #[test]
    fn a_dialog_of_a_view_or_a_pop_up_that_closed_is_not_held() {
        let sink: Sink = Arc::new(|_| {});
        let (slot, life) = (Slot::panel("a"), ViewLife::new());
        let events = ViewSink::of_view(&sink, &slot, &life);
        let book: RefCell<PopupBook<(), ()>> = RefCell::default();
        assert!(view_heard(&events, None, &book));
        assert!(!view_heard(&events, Some(1), &book), "no such pop-up");
        book.borrow_mut().push(&slot, 1, String::new(), ());
        assert!(view_heard(&events, Some(1), &book));
        book.borrow_mut().close(1);
        assert!(!view_heard(&events, Some(1), &book), "the pop-up closed");
        life.end();
        assert!(!view_heard(&events, None, &book), "the view closed");
    }

    /// A browser dropped while idle is made again in the same folder: its arguments must be the same both times.
    #[test]
    fn every_browser_kind_gets_the_same_arguments_each_time_it_is_made() {
        for kind in [
            EnvKind::Web,
            EnvKind::AppSealed,
            EnvKind::AppNet,
            EnvKind::Plugin,
            EnvKind::PluginNet,
            EnvKind::Chat,
        ] {
            assert_eq!(env_arguments(kind), env_arguments(kind), "{kind:?}");
        }
    }

    #[test]
    fn the_networked_browsers_go_through_the_filtering_proxy_and_the_web_panel_does_not() {
        let port = netproxy::port().unwrap();
        let proxy =
            format!("--proxy-server=http://127.0.0.1:{port} --proxy-bypass-list=<-loopback>");
        for kind in [EnvKind::AppNet, EnvKind::PluginNet] {
            let a = env_arguments(kind).unwrap().unwrap();
            assert!(a.contains(&proxy), "{kind:?}: {a}");
        }
        for kind in [EnvKind::AppSealed, EnvKind::Plugin, EnvKind::Chat] {
            let a = env_arguments(kind).unwrap().unwrap();
            assert!(
                a.contains("--proxy-server=http://127.0.0.1:9 "),
                "{kind:?}: {a}"
            );
        }
        assert_eq!(env_arguments(EnvKind::Web), Ok(None));
    }

    #[test]
    fn a_refused_frame_or_app_link_of_a_mini_app_is_noted_by_site() {
        let app = "https://flare-app-1.local/index.html";
        let from = "https://flare-app-1.local/index.html?tok=1";
        let note = frame_refusal("https://pay.example/checkout?card=1", from, app, None)
            .expect("a frame to another site is refused");
        assert_eq!(note.kind(), NoteKind::NavRefused);
        assert_eq!(note.word(), "frame");
        assert_eq!(note.site(), "pay.example");
        assert_eq!(note.from(), "flare-app-1.local");
        // A mod's frame wall refuses another host and notes it the same way.
        let note = frame_refusal("https://evil.example/", "", app, Some("mod-x.local"))
            .expect("a mod's frame to another host is refused");
        assert_eq!(note.word(), "frame");
        // The page's own frames, and blank or srcdoc ones, pass with no note.
        for uri in [app, "about:blank", "about:srcdoc"] {
            assert_eq!(frame_refusal(uri, from, app, None), None, "{uri}");
        }
        assert_eq!(
            frame_refusal("https://mod-x.local/a.html", "", app, Some("mod-x.local")),
            None
        );
        let note = app_link_refused("zoommtg://zoom.us/join?pwd=secret", from);
        assert_eq!(note.kind(), NoteKind::NavRefused);
        assert_eq!(note.word(), "app-link");
        assert_eq!(note.from(), "flare-app-1.local");
        assert!(!note.site().contains("pwd"), "{}", note.site());
    }
}
