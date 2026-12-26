//! One windowless browser: CEF paints it into a pixel buffer (`on_paint`, BGRA), it speaks the DevTools Protocol
//! through `SendDevToolsMessage` (answers come to an observer, keyed by id), and every handler that could open
//! something native on a Mac is answered here so nothing reaches the screen: popups (`window.open`,
//! `target=_blank`) are refused or loaded into the same view, the context menu is emptied and never run, JavaScript
//! dialogs are answered at once, file pickers are cancelled, permission prompts are denied. `<select>` popups are no
//! native menu in windowless mode: Chromium paints them as a `PET_POPUP` layer, which [`State::frame`] lays over the
//! page. A view whose walls say [`Walls::asks`] (the web panel: the person is there) holds its script dialogs, file
//! choosers and right-click menu instead and asks its owner ([`ViewEvent::Ask`], [`View::reply`]), who shows
//! them on the window, as WebView2 shows its own.
//!
//! A view made with [`View::create`] carries its walls ([`Walls`]: which addresses it may navigate to, what each
//! request gets, new windows, downloads) and reports through an [`EventSink`] ([`ViewEvent`]); the web panel's host
//! (`flare_web::host` on macOS) is built on that. [`View::open`] is the engine tests' plain view: no walls, no sink,
//! everything read from [`State`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use cef::*;
use serde_json::Value;

use crate::status;

/// The last picture of the page: `width * height` pixels, 4 bytes each, BGRA, premultiplied.
#[derive(Clone, Debug, Default)]
pub struct Paint {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<Vec<u8>>,
}

impl Paint {
    /// The pixel at (x, y) as (r, g, b, a).
    pub fn rgba_at(&self, x: u32, y: u32) -> Option<(u8, u8, u8, u8)> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = ((y * self.width + x) * 4) as usize;
        let p = self.bgra.get(i..i + 4)?;
        Some((p[2], p[1], p[0], p[3]))
    }

    /// The picture as straight RGBA (premultiplied alpha divided out), for a PNG or an image of the window's.
    pub fn to_rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.bgra.len());
        for p in self.bgra.as_chunks::<4>().0 {
            let a = p[3];
            let un = |c: u8| {
                if a == 0 || a == 255 {
                    c
                } else {
                    ((u16::from(c) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8
                }
            };
            out.extend_from_slice(&[un(p[2]), un(p[1]), un(p[0]), a]);
        }
        out
    }

    /// The picture as a PNG, or None when there is none or it cannot be encoded.
    pub fn png(&self) -> Option<Vec<u8>> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, self.width, self.height);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().ok()?;
            w.write_image_data(&self.to_rgba()).ok()?;
        }
        Some(out)
    }
}

/// What the handlers kept off the screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refused {
    pub popups: u32,
    pub context_menus: u32,
    pub js_dialogs: u32,
    pub before_unload: u32,
    pub file_dialogs: u32,
    pub media_requests: u32,
    pub permission_prompts: u32,
    /// Downloads refused before they started (`Downloads::Cancel`).
    pub downloads: u32,
    /// Requests the request wall answered with a refusal.
    pub requests: u32,
    /// Navigations the navigation wall cancelled (any frame).
    pub navigations: u32,
    /// Programs another scheme would have started (`mailto:` and the rest): never.
    pub os_launches: u32,
    /// Client certificates a site asked for: the request went on with none (never one picked).
    pub certificates: u32,
}

/// What a page asks the person, in a view whose walls say [`Walls::asks`]: held until the owner's [`View::reply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// `alert`, `confirm` or `prompt` (`kind`): the message, the prompt's default text and the asking page.
    Script {
        kind: &'static str,
        message: String,
        default: String,
        origin: String,
    },
    /// The leave-page question (`beforeunload`): yes leaves (or reloads).
    Leave { reload: bool },
    /// `<input type=file>`: the extensions it takes (lower case, no dot; empty for any).
    Files {
        mode: FileMode,
        title: String,
        default_path: String,
        extensions: Vec<String>,
    },
    /// The right-click menu at (x, y), the view's CSS pixels.
    Menu {
        x: i32,
        y: i32,
        items: Vec<MenuItem>,
    },
}

/// What a file chooser picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileMode {
    Open,
    OpenMany,
    Folder,
    Save,
}

/// One row of a page's menu; a separator has id 0 and no label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub checked: bool,
}

impl MenuItem {
    pub fn is_separator(&self) -> bool {
        self.id == 0
    }
}

/// The person's answer to an [`Ask`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// Cancel, Stay, or the menu closed with nothing picked.
    No,
    /// OK or Leave, with the prompt's text (empty for the others).
    Yes(String),
    Files(Vec<PathBuf>),
    Command(i32),
}

/// A held ask's CEF callback.
enum Waiting {
    Script(JsdialogCallback),
    Files(FileDialogCallback),
    Menu(RunContextMenuCallback),
}

/// Answers a held ask (with no lock held: CEF may call a handler back at once). A reply of the wrong kind is a no.
fn answer(w: Waiting, r: Reply) {
    match (w, r) {
        (Waiting::Script(cb), Reply::Yes(t)) => cb.cont(1, Some(&t.as_str().into())),
        (Waiting::Script(cb), _) => cb.cont(0, None),
        (Waiting::Files(cb), Reply::Files(paths)) if !paths.is_empty() => {
            let mut list = CefStringList::new();
            for p in &paths {
                list.append(&p.to_string_lossy());
            }
            cb.cont(Some(&mut list));
        }
        (Waiting::Files(cb), _) => cb.cancel(),
        (Waiting::Menu(cb), Reply::Command(id)) => cb.cont(id, EventFlags::default()),
        (Waiting::Menu(cb), _) => cb.cancel(),
    }
}

/// The page menu's own rows (CEF's user range).
const OPEN_LINK: i32 = 26500;
const COPY_LINK: i32 = 26501;
const INSPECT: i32 = 26502;
/// Chromium's rows the page menu leaves out: Print (rule 1034: no print panel from a page) and View Source (a window
/// of its own).
const LEFT_OUT: [i32; 2] = [131, 132];

/// A menu's rows as the person sees them: no separator first, last or twice in a row, and CEF's `&` mnemonics gone.
pub fn tidy_menu(items: Vec<MenuItem>) -> Vec<MenuItem> {
    let mut out: Vec<MenuItem> = Vec::with_capacity(items.len());
    for mut i in items {
        if i.is_separator() {
            if out.last().is_some_and(|l| !l.is_separator()) {
                out.push(i);
            }
            continue;
        }
        i.label = i
            .label
            .replace("&&", "\u{1}")
            .replace('&', "")
            .replace('\u{1}', "&");
        out.push(i);
    }
    while out.last().is_some_and(MenuItem::is_separator) {
        out.pop();
    }
    out
}

/// The extensions a file chooser takes: each filter's extensions (CEF's `accept_extensions`, `;`-separated) or the
/// filter itself when it is one (`.png`). Empty (any file) when a filter has none CEF could name: a page's `image/*`
/// is never narrowed to nothing.
pub fn file_types(filters: &[String], extensions: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, f) in filters.iter().enumerate() {
        let listed = extensions.get(i).filter(|e| !e.trim().is_empty());
        let source = match listed {
            Some(e) => e.as_str(),
            None if f.trim_start().starts_with('.') => f.as_str(),
            None => return Vec::new(),
        };
        for e in source.split(';') {
            let e = e
                .trim()
                .trim_start_matches("*.")
                .trim_start_matches('.')
                .to_ascii_lowercase();
            if e.is_empty() {
                continue;
            }
            if e == "*" {
                return Vec::new();
            }
            if !out.contains(&e) {
                out.push(e);
            }
        }
    }
    out
}

/// A view's own DevTools calls (enabling the Page domain, the script before the page's own, the bridge's binding)
/// count down from here, so they never meet a caller's id.
const SETUP_IDS: i32 = i32::MAX - 1000;
/// The id of the call that forgets the blank page a view is made on (`Page.resetNavigationHistory`), so Back on
/// the first page goes nowhere, as on Windows.
const RESET_ID: i32 = SETUP_IDS - 100;

/// What a view reports to its owner (the host), on the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewEvent {
    /// The view's own setup answered: it navigates now (Ok) or cannot be used (Err).
    Armed(Result<(), String>),
    /// A main-frame navigation the wall let through began; `nav` is its number (unique in the process), `from` the
    /// address of the page it leaves.
    Loading {
        url: String,
        nav: u64,
        from: String,
    },
    /// A main-frame navigation ended (`status` is WebView2's error status, `0` for success; `http` the server's
    /// answer, `0` when there was none).
    Loaded {
        url: String,
        ok: bool,
        status: i32,
        http: i32,
        nav: u64,
    },
    /// The main frame has a new document at `url`.
    Url {
        url: String,
    },
    /// The address changed inside the same document (a fragment, `history.pushState`).
    SameDocument {
        url: String,
    },
    Title {
        title: String,
    },
    History {
        can_back: bool,
        can_forward: bool,
    },
    /// A navigation the wall cancelled: of the main frame (`main`) or of a frame in the page. `from` is the
    /// address of the page it would have left.
    Refused {
        url: String,
        from: String,
        main: bool,
    },
    /// A download is held for a yes ([`View::answer_download`]).
    Download {
        id: u64,
        file: String,
        url: String,
    },
    /// A held download that was let through ended: saved at `path` (ok) or not.
    DownloadEnded {
        id: u64,
        path: PathBuf,
        ok: bool,
    },
    Focus {
        has: bool,
    },
    FullScreen {
        on: bool,
    },
    /// The page's process ended: the sentence, the reason as a fixed word (`crashed`, `terminated`,
    /// `out-of-memory`, `launch-failed`, `unexpected`), the exit code and CEF's own words for the end (its
    /// `error_string`, cut by the owner before it is logged).
    Gone {
        why: String,
        reason: &'static str,
        code: i32,
        what: String,
    },
    /// A permission the page asked for was denied: CEF's permission bits (`cef_permission_request_types_t`) and
    /// media bits (`cef_media_access_permission_types_t`), with the asking origin.
    Permission {
        origin: String,
        permissions: u32,
        media: u32,
    },
    /// The server's certificate was refused (Chromium shows its own error page, as before): the address and
    /// WebView2's error status for the error.
    Cert {
        url: String,
        status: i32,
    },
    /// A site asked for a client certificate: the request went on with none, the picker never showed. `url` is
    /// `https://` and the site's host.
    ClientCertificate {
        url: String,
    },
    /// A DevTools answer for a caller's id.
    Cdp {
        id: u64,
        result: Result<String, String>,
    },
    /// The page called the bridge's binding (a mod's `window.chrome.webview.postMessage`): its text, and the main
    /// frame's address when it did.
    Binding {
        payload: String,
        url: String,
    },
    /// A script dialog the page opened and how it was answered (never shown).
    Dialog {
        kind: &'static str,
    },
    /// The page asks the person something: held until [`View::reply`] (or [`ViewEvent::AskGone`]).
    Ask {
        id: u64,
        ask: Ask,
    },
    /// A held ask is over without a reply (the page went on, or its process ended): put it away.
    AskGone {
        id: u64,
    },
    /// A new picture is there ([`View::frame`]).
    Painted,
    /// The page's status text (a link's address while the pointer is over it); empty when it is gone.
    Status {
        text: String,
    },
    /// A find in the page ([`View::find`]) counted `count` matches, the `active` one (1-based) selected.
    Found {
        count: i32,
        active: i32,
    },
    /// One of the view's own setup calls answered: the owner's next turn ([`View::poll`]) may navigate. Sent so
    /// an owner that turns only when told (the real window: CEF's work runs in AppKit's run loop, and CEF does
    /// not ask for a turn of its own for this) is told (rule 1152).
    SetupAnswered,
    /// The browser is gone for good (after [`View::close`]).
    Closed,
    /// The page's own `window.close()` was ignored: only the owner closes a view that is not a pop-up (WebView2's
    /// `WindowCloseRequested`, which closes nothing by itself). `url` is the main frame's address.
    CloseIgnored {
        url: String,
    },
    /// A navigation to a scheme that would start a program (a link to an app in a frame, which the navigation wall
    /// lets through) reached the browser's own launch, which never starts it: the address and the main frame's
    /// address (WebView2's `LaunchingExternalUriScheme`).
    External {
        url: String,
        from: String,
    },
}

/// May a popup or a new-tab request load `url` into this view's main frame? Only a web address, and only
/// one the view's navigation rule allows for the main frame. `load_url` of a `javascript:` address runs it
/// in the top frame without a navigation (so the browse wall never sees it): a cross-origin frame could
/// otherwise run script in the page above it. `data:`, `file:` and every other scheme are refused too.
pub fn popup_target_allowed(url: &str, nav: Option<&NavRule>) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    let web = lower.starts_with("https://") || lower.starts_with("http://");
    web && nav.is_none_or(|rule| rule(url, true, ""))
}

/// May a new-window rule's `SameView` answer load `url` into the main frame? A web address or a `blob:` (the
/// navigation wall then decides whether it is the page's own), never a `javascript:` or any other scheme, which
/// `load_url` would run or open past the wall (rule 1035).
pub fn same_view_target_ok(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("blob:")
}

/// Where a view's events go.
pub type EventSink = Arc<dyn Fn(ViewEvent) + Send + Sync>;
/// Asks the owner for a turn (the web panel's host: a `WebEvent::Pump` soon). Called from CEF's threads when
/// something the owner only sees in its turn has changed (rule 1152).
pub type Wake = Arc<dyn Fn() + Send + Sync>;
/// The next main-frame navigation's number: unique in the process, never 0, a redirect a number of its own.
fn next_nav() -> u64 {
    static NAV: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NAV.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// May a frame navigate to this address? (`url`, whether it is the main frame, the address of the page it
/// leaves.)
pub type NavRule = Arc<dyn Fn(&str, bool, &str) -> bool + Send + Sync>;
/// What one request gets (called on CEF's IO thread).
pub type RequestRule = Arc<dyn Fn(&str) -> Answer + Send + Sync>;

/// The answer of the request wall for one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The browser fetches it as usual.
    Pass,
    /// Answered here with this status and no body: the request never leaves the process.
    Refuse(u16),
    /// Answered here with this response.
    Serve {
        status: u16,
        mime: String,
        headers: Vec<(String, String)>,
        body: Arc<Vec<u8>>,
    },
}

/// A page's request for a window of its own, as [`NewWindowRule`] is asked it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowAsk {
    pub url: String,
    /// The window's name (`window.open`'s second argument, `target`), empty for none.
    pub name: String,
    /// The request gave a size or a position.
    pub features: bool,
    /// The person's click or key started it.
    pub user: bool,
    /// The address of the page that asked.
    pub from: String,
}

/// What becomes of a [`WindowAsk`].
pub enum NewWindow {
    /// Nothing opens.
    Refuse,
    /// The address loads in the view that asked (if the navigation wall lets it).
    SameView,
    /// A real second browser, windowless, which keeps its link to the page that opened it (`window.opener`): CEF
    /// makes it, and [`PopupSpec::made`] is handed its view (or None when CEF gave up on it).
    Popup(PopupSpec),
}

/// How a pop-up's browser is made.
pub struct PopupSpec {
    pub walls: Walls,
    pub events: EventSink,
    pub frame_rate: i32,
    pub made: Made,
}

/// Takes a pop-up's view once CEF made its browser, or None when it did not.
pub type Made = Box<dyn FnOnce(Option<View>) + Send>;

/// Decides a page's request for a window of its own (on CEF's UI thread, the window's).
pub type NewWindowRule = Arc<dyn Fn(&WindowAsk) -> NewWindow + Send + Sync>;

/// What a page's `window.open` and `target=_blank` do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewWindows {
    /// Nothing opens.
    Refuse,
    /// The address loads in this view (if the navigation wall lets it).
    SameView,
}

/// What a download the page starts does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Downloads {
    /// Held until the owner answers ([`ViewEvent::Download`], [`View::answer_download`]).
    Ask,
    /// Refused before it starts.
    Cancel,
}

/// The walls of a view.
#[derive(Clone)]
pub struct Walls {
    pub nav: Option<NavRule>,
    pub requests: Option<RequestRule>,
    pub new_windows: NewWindows,
    /// When set, it decides each request for a new window instead of `new_windows`.
    pub new_window_rule: Option<NewWindowRule>,
    pub downloads: Downloads,
    /// The person is there to ask (the web panel): script dialogs, file choosers and the right-click menu are held
    ///  for the owner ([`ViewEvent::Ask`]). Otherwise they are answered at once and never shown.
    pub asks: bool,
    /// The page's menu has Inspect, and [`View::show_dev_tools`] opens DevTools.
    pub dev_tools: bool,
}

impl Default for Walls {
    /// The engine tests' plain view: no navigation or request wall, no new window, no download.
    fn default() -> Self {
        Walls {
            nav: None,
            requests: None,
            new_windows: NewWindows::Refuse,
            new_window_rule: None,
            downloads: Downloads::Cancel,
            asks: false,
            dev_tools: false,
        }
    }
}

/// A download held for the owner's answer, or let through.
struct Held {
    callback: Option<BeforeDownloadCallback>,
    item: u32,
    /// The item's own callback, once CEF gave one (the way to cancel it).
    item_callback: Option<DownloadItemCallback>,
    /// The owner said no (or the view is closing): cancel at the first chance.
    cancel: bool,
    path: Option<PathBuf>,
}

/// The `<select>` list or another popup layer: where it sits (device pixels) and its picture.
#[derive(Clone, Debug, Default)]
struct Popup {
    shown: bool,
    x: i32,
    y: i32,
    paint: Option<Paint>,
}

/// Everything a view's handlers report, read by its owner between pumps.
#[derive(Default)]
pub struct State {
    /// The view's size in CSS pixels and its device scale.
    pub width: i32,
    pub height: i32,
    pub scale: f32,
    pub paint: Option<Paint>,
    pub paints: u64,
    pub popup_paints: u64,
    popup: Popup,
    pub loading: bool,
    /// Main-frame loads that ended: (url, HTTP status).
    pub loads: Vec<(String, i32)>,
    pub load_errors: Vec<String>,
    pub url: String,
    pub title: String,
    /// DevTools answers by message id: the result's JSON, or the error's.
    pub cdp: HashMap<i32, Result<String, String>>,
    /// DevTools events seen.
    pub cdp_events: u64,
    pub refused: Refused,
    /// The view may navigate (its setup answered).
    pub armed: bool,
    setup: HashSet<i32>,
    start_url: String,
    /// The main-frame navigation under way (its number).
    nav: u64,
    main_frame: String,
    history: Option<(bool, bool)>,
    downloads: HashMap<u64, Held>,
    download_seq: u64,
    pub focused: bool,
    /// How many of the person's keys the page left alone were run as Chrome's Mac keys ([`status::mac_page_key`]).
    pub page_keys: u32,
    /// The person's Cmd key downs sent ([`View::key`]) whose `on_key_event` may still come: only those are run as
    /// Chrome's Mac keys, never an agent's DevTools key (which carries its own editing command).
    person_cmd_keys: std::collections::VecDeque<i32>,
    pub fullscreen: bool,
    pub gone: Option<String>,
    pub closed: bool,
    /// The owner closes the view ([`View::close`]): the close goes through.
    owner_closing: bool,
    /// The bridge's binding name, when the view has one.
    binding: Option<String>,
    /// The first page's load has not ended yet: the blank page is still in the history.
    reset_pending: bool,
    /// A main-frame navigation the wall cancelled: its own "aborted" end is not reported (it never began).
    refused_main: Option<String>,
    /// The HTTP status of the main frame's last response (a failed load's end carries it).
    main_http: i32,
    /// Script dialogs answered, by kind.
    pub dialogs: Vec<&'static str>,
    /// Asks held for the owner's reply, by id.
    asks: HashMap<u64, Waiting>,
    ask_seq: u64,
    /// The walls allow DevTools.
    dev_tools: bool,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("paints", &self.paints)
            .field("armed", &self.armed)
            .field("refused", &self.refused)
            .finish_non_exhaustive()
    }
}

impl State {
    /// The page's picture with the popup layer (an open `<select>` list) laid over it where Chromium put it.
    pub fn frame(&self) -> Option<Paint> {
        let base = self.paint.clone()?;
        let Some(pop) = self.popup.paint.as_ref().filter(|_| self.popup.shown) else {
            return Some(base);
        };
        let mut px = (*base.bgra).clone();
        let (bw, bh) = (base.width as i32, base.height as i32);
        for row in 0..pop.height as i32 {
            let y = self.popup.y + row;
            if !(0..bh).contains(&y) {
                continue;
            }
            for col in 0..pop.width as i32 {
                let x = self.popup.x + col;
                if !(0..bw).contains(&x) {
                    continue;
                }
                let s = ((row * pop.width as i32 + col) * 4) as usize;
                let d = ((y * bw + x) * 4) as usize;
                if let (Some(src), true) = (pop.bgra.get(s..s + 4), d + 4 <= px.len()) {
                    px[d..d + 4].copy_from_slice(src);
                }
            }
        }
        Some(Paint {
            width: base.width,
            height: base.height,
            bgra: Arc::new(px),
        })
    }
}

pub type Shared = Arc<Mutex<State>>;

fn lock(s: &Shared) -> MutexGuard<'_, State> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

fn text(s: Option<&CefString>) -> String {
    s.map(|s| s.to_string()).unwrap_or_default()
}

/// What every handler of a view shares: its state, its walls and where its events go.
struct Ctx {
    state: Shared,
    walls: Walls,
    events: Option<EventSink>,
    /// A pop-up's: who takes its view once CEF made the browser (shared with the opener's `pending`).
    made: Option<Slot>,
    /// The pop-ups this view's page asked for that CEF has not made yet, by CEF's popup id.
    pending: Mutex<HashMap<i32, Slot>>,
}

/// Where a pop-up's [`Made`] waits between `on_before_popup` and `on_after_created` (or the abort).
type Slot = Arc<Mutex<Option<Made>>>;

fn take_made(slot: &Slot) -> Option<Made> {
    slot.lock().unwrap_or_else(|e| e.into_inner()).take()
}

type C = Arc<Ctx>;

impl Ctx {
    fn emit(&self, e: ViewEvent) {
        if let Some(sink) = &self.events {
            sink(e);
        }
    }

    /// Asks go to the owner: the walls say so and someone hears the events.
    fn asks(&self) -> bool {
        self.walls.asks && self.events.is_some()
    }

    /// Holds `w` and tells the owner.
    fn hold(&self, w: Waiting, ask: Ask) {
        let id = {
            let mut s = lock(&self.state);
            s.ask_seq += 1;
            let id = s.ask_seq;
            s.asks.insert(id, w);
            id
        };
        self.emit(ViewEvent::Ask { id, ask });
    }

    /// Every held ask (or only the script dialogs) answered no and put away.
    fn drop_asks(&self, scripts_only: bool) {
        let gone: Vec<(u64, Waiting)> = {
            let mut s = lock(&self.state);
            let ids: Vec<u64> = s
                .asks
                .iter()
                .filter(|(_, w)| !scripts_only || matches!(w, Waiting::Script(_)))
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter()
                .filter_map(|id| s.asks.remove(&id).map(|w| (id, w)))
                .collect()
        };
        for (id, w) in gone {
            answer(w, Reply::No);
            self.emit(ViewEvent::AskGone { id });
        }
    }
}

/// Puts `text` on the general pasteboard (the page menu's Copy Link).
fn copy_text(text: &str) {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: a constant AppKit string, read on the main thread (CEF's UI thread is the main thread here).
    let kind = unsafe { NSPasteboardTypeString };
    pb.setString_forType(&objc2_foundation::NSString::from_str(text), kind);
}

/// DevTools for `host` in a window of its own (asked for by the person: F12, Cmd+Option+I or Inspect), at `at` in
/// the page when given.
fn open_dev_tools(host: &BrowserHost, at: Option<Point>) {
    let info = WindowInfo {
        bounds: Rect {
            x: 80,
            y: 80,
            width: 1100,
            height: 760,
        },
        runtime_style: RuntimeStyle::ALLOY,
        window_name: CefString::from("DevTools"),
        ..Default::default()
    };
    host.show_dev_tools(
        Some(&info),
        None,
        Some(&BrowserSettings::default()),
        at.as_ref(),
    );
}

wrap_render_handler! {
    struct Render {
        c: C,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                let s = lock(&self.c.state);
                rect.x = 0;
                rect.y = 0;
                rect.width = s.width.max(1);
                rect.height = s.height.max(1);
            }
        }

        fn screen_info(
            &self,
            _browser: Option<&mut Browser>,
            screen_info: Option<&mut ScreenInfo>,
        ) -> ::std::os::raw::c_int {
            let Some(info) = screen_info else { return 0 };
            let s = lock(&self.c.state);
            info.device_scale_factor = s.scale;
            let r = Rect { x: 0, y: 0, width: s.width.max(1), height: s.height.max(1) };
            info.rect = r.clone();
            info.available_rect = r;
            1
        }

        fn on_popup_show(&self, _browser: Option<&mut Browser>, show: ::std::os::raw::c_int) {
            let mut s = lock(&self.c.state);
            s.popup.shown = show != 0;
            if show == 0 {
                s.popup.paint = None;
            }
        }

        fn on_popup_size(&self, _browser: Option<&mut Browser>, rect: Option<&Rect>) {
            let Some(r) = rect else { return };
            let mut s = lock(&self.c.state);
            let k = s.scale.max(1.0);
            s.popup.x = (r.x as f32 * k).round() as i32;
            s.popup.y = (r.y as f32 * k).round() as i32;
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: ::std::os::raw::c_int,
            height: ::std::os::raw::c_int,
        ) {
            let (Ok(w), Ok(h)) = (u32::try_from(width), u32::try_from(height)) else { return };
            if buffer.is_null() || w == 0 || h == 0 {
                return;
            }
            let len = w as usize * h as usize * 4;
            // SAFETY: CEF hands a buffer of width * height BGRA pixels that lives for this call.
            let px = unsafe { std::slice::from_raw_parts(buffer, len) };
            let paint = Paint { width: w, height: h, bgra: Arc::new(px.to_vec()) };
            {
                let mut s = lock(&self.c.state);
                if type_ == PaintElementType::POPUP {
                    s.popup_paints += 1;
                    s.popup.paint = Some(paint);
                } else {
                    s.paint = Some(paint);
                    s.paints += 1;
                }
            }
            self.c.emit(ViewEvent::Painted);
        }
    }
}

wrap_load_handler! {
    struct Load {
        c: C,
    }

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            _browser: Option<&mut Browser>,
            is_loading: ::std::os::raw::c_int,
            can_go_back: ::std::os::raw::c_int,
            can_go_forward: ::std::os::raw::c_int,
        ) {
            let now = (can_go_back != 0, can_go_forward != 0);
            let changed = {
                let mut s = lock(&self.c.state);
                s.loading = is_loading != 0;
                let changed = s.armed && s.history != Some(now);
                if changed {
                    s.history = Some(now);
                }
                changed
            };
            if changed {
                self.c.emit(ViewEvent::History { can_back: now.0, can_forward: now.1 });
            }
        }

        fn on_load_end(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            http_status_code: ::std::os::raw::c_int,
        ) {
            let Some(frame) = frame else { return };
            if frame.is_main() == 0 {
                return;
            }
            let url = CefString::from(&frame.url()).to_string();
            let (armed, nav) = {
                let mut s = lock(&self.c.state);
                s.loads.push((url.clone(), http_status_code));
                (s.armed, s.nav)
            };
            if armed && url != "about:blank" {
                forget_blank(&self.c, browser);
                self.c.emit(ViewEvent::Loaded { url, ok: true, status: 0, http: http_status_code, nav });
            }
        }

        fn on_load_error(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            let url = text(failed_url);
            let code: i32 = error_code.get_raw();
            let main = frame.is_some_and(|f| f.is_main() != 0);
            let (armed, nav, refused, http) = {
                let mut s = lock(&self.c.state);
                s.load_errors.push(format!("{url} {code} {}", text(error_text)));
                let refused = main && s.refused_main.as_deref() == Some(url.as_str());
                if refused {
                    s.refused_main = None;
                }
                (s.armed, s.nav, refused, s.main_http)
            };
            if main && armed && !refused {
                forget_blank(&self.c, browser);
                self.c.emit(ViewEvent::Loaded {
                    url,
                    ok: false,
                    status: status::web_error_status(code),
                    http,
                    nav,
                });
            }
        }
    }
}

wrap_display_handler! {
    struct Display {
        c: C,
    }

    impl DisplayHandler {
        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            if frame.is_some_and(|f| f.is_main() != 0) {
                lock(&self.c.state).url = text(url);
            }
        }

        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = text(title);
            let armed = {
                let mut s = lock(&self.c.state);
                s.title = title.clone();
                s.armed
            };
            if armed {
                self.c.emit(ViewEvent::Title { title });
            }
        }

        fn on_fullscreen_mode_change(
            &self,
            _browser: Option<&mut Browser>,
            fullscreen: ::std::os::raw::c_int,
        ) {
            let on = fullscreen != 0;
            lock(&self.c.state).fullscreen = on;
            self.c.emit(ViewEvent::FullScreen { on });
        }

        fn on_status_message(&self, _browser: Option<&mut Browser>, value: Option<&CefString>) {
            self.c.emit(ViewEvent::Status { text: text(value) });
        }
    }
}

wrap_keyboard_handler! {
    struct Keys {
        c: C,
    }

    impl KeyboardHandler {
        // A key down the page left alone: Chrome's Mac menu keys and key bindings (`status::mac_page_key`).
        fn on_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: *mut u8,
        ) -> ::std::os::raw::c_int {
            let (Some(b), Some(e)) = (browser, event) else { return 0 };
            if e.type_ != KeyEventType::RAWKEYDOWN {
                return 0;
            }
            {
                let mut s = lock(&self.c.state);
                let Some(i) = s.person_cmd_keys.iter().position(|k| *k == e.windows_key_code) else {
                    return 0;
                };
                s.person_cmd_keys.remove(i);
            }
            let Some(act) = status::mac_page_key(e.windows_key_code, e.modifiers, e.focus_on_editable_field != 0)
            else {
                return 0;
            };
            match act {
                status::MacPageKey::Back => b.go_back(),
                status::MacPageKey::Forward => b.go_forward(),
                status::MacPageKey::Edit(cmd) => {
                    let Some(f) = b.focused_frame().or_else(|| b.main_frame()) else { return 0 };
                    match cmd {
                        "copy" => f.copy(),
                        "cut" => f.cut(),
                        "paste" => f.paste(),
                        "selectAll" => f.select_all(),
                        "undo" => f.undo(),
                        _ => f.redo(),
                    }
                }
            }
            lock(&self.c.state).page_keys += 1;
            1
        }
    }
}

wrap_find_handler! {
    struct Finder {
        c: C,
    }

    impl FindHandler {
        fn on_find_result(
            &self,
            _browser: Option<&mut Browser>,
            _identifier: ::std::os::raw::c_int,
            count: ::std::os::raw::c_int,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: ::std::os::raw::c_int,
            _final_update: ::std::os::raw::c_int,
        ) {
            self.c.emit(ViewEvent::Found { count, active: active_match_ordinal });
        }
    }
}

wrap_life_span_handler! {
    struct LifeSpan {
        c: C,
    }

    impl LifeSpanHandler {
        // A popup would be a new browser with a native window: never. With `NewWindows::SameView` its address
        // loads into this view instead (the navigation wall still decides), as WebView2's `NewWindowRequested`
        // does for the web panel.
        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            user_gesture: ::std::os::raw::c_int,
            popup_features: Option<&PopupFeatures>,
            window_info: Option<&mut WindowInfo>,
            client: Option<&mut Option<Client>>,
            settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let url = text(target_url);
            let main = browser.and_then(|b| b.main_frame());
            let Some(rule) = &self.c.walls.new_window_rule else {
                lock(&self.c.state).refused.popups += 1;
                if self.c.walls.new_windows == NewWindows::SameView
                    && popup_target_allowed(&url, self.c.walls.nav.as_ref())
                    && let Some(f) = main
                {
                    f.load_url(Some(&url.as_str().into()));
                }
                return 1;
            };
            let features = popup_features
                .is_some_and(|f| f.x_set != 0 || f.y_set != 0 || f.width_set != 0 || f.height_set != 0);
            let ask = WindowAsk {
                url: url.clone(),
                name: text(target_frame_name),
                features,
                user: user_gesture != 0,
                from: main.as_ref().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default(),
            };
            match rule(&ask) {
                NewWindow::Refuse => {
                    lock(&self.c.state).refused.popups += 1;
                    1
                }
                NewWindow::SameView => {
                    lock(&self.c.state).refused.popups += 1;
                    if same_view_target_ok(&url)
                        && let Some(f) = main
                    {
                        f.load_url(Some(&url.as_str().into()));
                    }
                    1
                }
                NewWindow::Popup(spec) => {
                    let (Some(wi), Some(client), Some(settings)) = (window_info, client, settings) else {
                        (spec.made)(None);
                        lock(&self.c.state).refused.popups += 1;
                        return 1;
                    };
                    let (w, h, scale) = {
                        let s = lock(&self.c.state);
                        (s.width, s.height, s.scale)
                    };
                    let state = new_state(ViewSize { width: w, height: h, scale });
                    // CEF loads the pop-up's page itself (with the opener's name, POST and `window.opener`):
                    // nothing waits for a setup of Flare's.
                    lock(&state).armed = true;
                    let made: Slot = Arc::new(Mutex::new(Some(spec.made)));
                    let c = Arc::new(Ctx {
                        state,
                        walls: spec.walls,
                        events: Some(spec.events),
                        made: Some(Arc::clone(&made)),
                        pending: Mutex::default(),
                    });
                    self.c
                        .pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(popup_id, made);
                    // Windowless, as every view: no native window ever (the screen rule).
                    wi.windowless_rendering_enabled = 1;
                    wi.runtime_style = RuntimeStyle::ALLOY;
                    settings.windowless_frame_rate = spec.frame_rate.clamp(1, 60);
                    *client = Some(view_client(&c));
                    0
                }
            }
        }

        fn on_before_popup_aborted(&self, _browser: Option<&mut Browser>, popup_id: ::std::os::raw::c_int) {
            let made = self.c.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&popup_id);
            if let Some(f) = made.as_ref().and_then(take_made) {
                f(None);
            }
        }

        // A pop-up's browser is there: its owner takes its view.
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let (Some(slot), Some(b)) = (&self.c.made, browser) else { return };
            if let Some(f) = take_made(slot) {
                f(Some(View { browser: b.clone(), state: self.c.state.clone(), _observer: None }));
            }
        }

        // CEF asks before a browser closes: the owner's close goes through, and a pop-up's own `window.close()`
        // closes it; any other view ignores its page's `window.close()` (told, for the log), as WebView2 does.
        fn do_close(&self, browser: Option<&mut Browser>) -> ::std::os::raw::c_int {
            if self.c.made.is_some() || lock(&self.c.state).owner_closing {
                return 0;
            }
            let url = browser
                .and_then(|b| b.main_frame())
                .map(|f| CefString::from(&f.url()).to_string())
                .unwrap_or_default();
            self.c.emit(ViewEvent::CloseIgnored { url });
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            lock(&self.c.state).closed = true;
            self.c.emit(ViewEvent::Closed);
        }
    }
}

wrap_context_menu_handler! {
    struct Menu {
        c: C,
    }

    impl ContextMenuHandler {
        // A walled view's menu is emptied. The web panel's keeps Chromium's rows but Print and View Source, with
        // WebView2's link rows first and Inspect last.
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            let Some(model) = model else { return };
            if !self.c.asks() {
                model.clear();
                return;
            }
            for id in LEFT_OUT {
                model.remove(id);
            }
            let link = params.map(|p| CefString::from(&p.link_url()).to_string()).unwrap_or_default();
            if !link.is_empty() {
                model.insert_item_at(0, OPEN_LINK, Some(&"Open Link".into()));
                model.insert_item_at(1, COPY_LINK, Some(&"Copy Link".into()));
                model.insert_separator_at(2);
            }
            if self.c.walls.dev_tools {
                model.add_separator();
                model.add_item(INSPECT, Some(&"Inspect".into()));
            }
        }

        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> ::std::os::raw::c_int {
            let items = if self.c.asks() { model.map(|m| menu_items(m)).unwrap_or_default() } else { Vec::new() };
            let Some(cb) = callback else { return 1 };
            if items.is_empty() {
                lock(&self.c.state).refused.context_menus += 1;
                cb.cancel();
                return 1;
            }
            let (x, y) = params.map(|p| (p.xcoord(), p.ycoord())).unwrap_or_default();
            self.c.hold(Waiting::Menu(cb.clone()), Ask::Menu { x, y, items });
            1
        }

        fn on_context_menu_command(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            command_id: ::std::os::raw::c_int,
            _event_flags: EventFlags,
        ) -> ::std::os::raw::c_int {
            if !matches!(command_id, OPEN_LINK | COPY_LINK | INSPECT) {
                return 0;
            }
            let link = params.as_ref().map(|p| CefString::from(&p.link_url()).to_string()).unwrap_or_default();
            match command_id {
                // The web panel opens a page's new window in the same view: so does Open Link.
                OPEN_LINK if popup_target_allowed(&link, self.c.walls.nav.as_ref()) => {
                    if let Some(f) = browser.and_then(|b| b.main_frame()) {
                        f.load_url(Some(&link.as_str().into()));
                    }
                }
                COPY_LINK if !link.is_empty() => copy_text(&link),
                INSPECT if self.c.walls.dev_tools => {
                    let at = params.map(|p| Point { x: p.xcoord(), y: p.ycoord() });
                    if let Some(h) = browser.and_then(|b| b.host()) {
                        open_dev_tools(&h, at);
                    }
                }
                _ => {}
            }
            1
        }
    }
}

/// The strings of a list CEF lends a handler. (Read in place: the binding's `clone` of a lent list reads as empty.)
fn strings(list: Option<&mut CefStringList>) -> Vec<String> {
    let Some(list) = list else { return Vec::new() };
    let raw: *mut cef_dll_sys::_cef_string_list_t = list.into();
    if raw.is_null() {
        return Vec::new();
    }
    // SAFETY: CEF's list, alive for this handler call; each value is copied out into a string CEF owns until the
    // copy is read, then freed with it.
    unsafe {
        (0..cef_dll_sys::cef_string_list_size(raw))
            .filter_map(|i| {
                let mut value = std::mem::zeroed();
                (cef_dll_sys::cef_string_list_value(raw, i, &mut value) > 0).then(|| {
                    let s = CefString::from(std::ptr::from_ref(&value)).to_string();
                    cef_dll_sys::cef_string_utf16_clear(&mut value);
                    s
                })
            })
            .collect()
    }
}

/// A CEF menu's rows (sub-menus and hidden rows left out), tidied.
fn menu_items(model: &MenuModel) -> Vec<MenuItem> {
    let mut items = Vec::new();
    for i in 0..model.count() {
        let kind = model.type_at(i);
        if kind == MenuItemType::SEPARATOR {
            items.push(MenuItem {
                id: 0,
                label: String::new(),
                enabled: false,
                checked: false,
            });
            continue;
        }
        if kind == MenuItemType::SUBMENU || model.is_visible_at(i) == 0 {
            continue;
        }
        let id = model.command_id_at(i);
        if id == 0 {
            continue;
        }
        items.push(MenuItem {
            id,
            label: CefString::from(&model.label_at(i)).to_string(),
            enabled: model.is_enabled_at(i) != 0,
            checked: model.is_checked_at(i) != 0,
        });
    }
    tidy_menu(items)
}

wrap_jsdialog_handler! {
    struct Dialogs {
        c: C,
    }

    impl JsdialogHandler {
        // Answered here, never shown: `alert` returns, `confirm` is false, `prompt` is null (the answers the
        // Windows seal gives a plugin's page; a Mac window has no native dialog to borrow).
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            origin_url: Option<&CefString>,
            dialog_type: JsdialogType,
            message_text: Option<&CefString>,
            default_prompt_text: Option<&CefString>,
            callback: Option<&mut JsdialogCallback>,
            _suppress_message: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let kind = if dialog_type == JsdialogType::CONFIRM {
                "confirm"
            } else if dialog_type == JsdialogType::PROMPT {
                "prompt"
            } else {
                "alert"
            };
            // The web panel's: held for the person, as WebView2 shows its own dialog.
            if self.c.asks() && let Some(cb) = callback.as_deref() {
                let ask = Ask::Script {
                    kind,
                    message: text(message_text),
                    default: text(default_prompt_text),
                    origin: text(origin_url),
                };
                self.c.hold(Waiting::Script(cb.clone()), ask);
                return 1;
            }
            {
                let mut s = lock(&self.c.state);
                s.refused.js_dialogs += 1;
                s.dialogs.push(kind);
            }
            if let Some(cb) = callback {
                cb.cont(i32::from(kind == "alert"), None);
            }
            self.c.emit(ViewEvent::Dialog { kind });
            1
        }

        fn on_before_unload_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _message_text: Option<&CefString>,
            is_reload: ::std::os::raw::c_int,
            callback: Option<&mut JsdialogCallback>,
        ) -> ::std::os::raw::c_int {
            if self.c.asks() && let Some(cb) = callback.as_deref() {
                self.c.hold(Waiting::Script(cb.clone()), Ask::Leave { reload: is_reload != 0 });
                return 1;
            }
            lock(&self.c.state).refused.before_unload += 1;
            // The leave-page question is answered "leave", as the Windows seal does.
            if let Some(cb) = callback {
                cb.cont(1, None);
            }
            1
        }

        // The page went on (or the view is going): a held dialog is over.
        fn on_reset_dialog_state(&self, _browser: Option<&mut Browser>) {
            self.c.drop_asks(true);
        }
    }
}

wrap_dialog_handler! {
    struct Files {
        c: C,
    }

    impl DialogHandler {
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            mode: FileDialogMode,
            title: Option<&CefString>,
            default_file_path: Option<&CefString>,
            accept_filters: Option<&mut CefStringList>,
            accept_extensions: Option<&mut CefStringList>,
            _accept_descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> ::std::os::raw::c_int {
            if self.c.asks() && let Some(cb) = callback.as_deref() {
                let mode = if mode == FileDialogMode::OPEN_MULTIPLE {
                    FileMode::OpenMany
                } else if mode == FileDialogMode::OPEN_FOLDER {
                    FileMode::Folder
                } else if mode == FileDialogMode::SAVE {
                    FileMode::Save
                } else {
                    FileMode::Open
                };
                let ask = Ask::Files {
                    mode,
                    title: text(title),
                    default_path: text(default_file_path),
                    extensions: file_types(&strings(accept_filters), &strings(accept_extensions)),
                };
                self.c.hold(Waiting::Files(cb.clone()), ask);
                return 1;
            }
            lock(&self.c.state).refused.file_dialogs += 1;
            if let Some(cb) = callback {
                cb.cancel();
            }
            1
        }
    }
}

wrap_permission_handler! {
    struct Permissions {
        c: C,
    }

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> ::std::os::raw::c_int {
            lock(&self.c.state).refused.media_requests += 1;
            if let Some(cb) = callback {
                cb.cancel();
            }
            self.c.emit(ViewEvent::Permission {
                origin: text(requesting_origin),
                permissions: 0,
                media: requested_permissions,
            });
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> ::std::os::raw::c_int {
            lock(&self.c.state).refused.permission_prompts += 1;
            if let Some(cb) = callback {
                cb.cont(PermissionRequestResult::DENY);
            }
            self.c.emit(ViewEvent::Permission {
                origin: text(requesting_origin),
                permissions: requested_permissions,
                media: 0,
            });
            1
        }
    }
}

wrap_focus_handler! {
    struct Focus {
        c: C,
    }

    impl FocusHandler {
        fn on_got_focus(&self, _browser: Option<&mut Browser>) {
            let was = std::mem::replace(&mut lock(&self.c.state).focused, true);
            if !was {
                self.c.emit(ViewEvent::Focus { has: true });
            }
        }

        // Tab past the page's last control: the page gives the keyboard back.
        fn on_take_focus(&self, _browser: Option<&mut Browser>, _next: ::std::os::raw::c_int) {
            let was = std::mem::replace(&mut lock(&self.c.state).focused, false);
            if was {
                self.c.emit(ViewEvent::Focus { has: false });
            }
        }
    }
}

wrap_download_handler! {
    struct Download {
        c: C,
    }

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> ::std::os::raw::c_int {
            if self.c.walls.downloads == Downloads::Cancel {
                lock(&self.c.state).refused.downloads += 1;
                return 0;
            }
            1
        }

        // Held: CEF waits for the callback; nothing is written where the person keeps files until the owner says
        // yes (Chromium keeps the bytes in its own temporary file meanwhile, as WebView2 does under its deferral).
        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> ::std::os::raw::c_int {
            let (Some(item), Some(cb)) = (download_item, callback) else { return 1 };
            if self.c.walls.downloads == Downloads::Cancel {
                lock(&self.c.state).refused.downloads += 1;
                return 1;
            }
            let url = CefString::from(&item.url()).to_string();
            let file = text(suggested_name);
            let id = {
                let mut s = lock(&self.c.state);
                s.download_seq += 1;
                let id = s.download_seq;
                s.downloads.insert(id, Held {
                    callback: Some(cb.clone()),
                    item: item.id(),
                    item_callback: None,
                    cancel: false,
                    path: None,
                });
                id
            };
            self.c.emit(ViewEvent::Download { id, file, url });
            1
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = download_item else { return };
            let item_id = item.id();
            let done = item.is_complete() != 0;
            let failed = item.is_canceled() != 0 || item.is_interrupted() != 0;
            let mut ended = None;
            // CEF calls are made with the state unlocked: a cancel can call this handler again at once.
            let mut cancel_now = None;
            let mut gone = None;
            {
                let mut s = lock(&self.c.state);
                let Some((&id, held)) = s.downloads.iter_mut().find(|(_, h)| h.item == item_id) else {
                    return;
                };
                if let Some(cb) = callback {
                    held.item_callback = Some(cb.clone());
                    if held.cancel && !done && !failed {
                        cancel_now = Some(cb.clone());
                    }
                }
                if done || failed {
                    ended = Some((id, held.path.clone(), done && !held.cancel));
                }
                if let Some((id, _, _)) = ended {
                    gone = s.downloads.remove(&id);
                }
            }
            drop(gone);
            if let Some(cb) = cancel_now {
                cb.cancel();
            }
            if let Some((id, path, ok)) = ended
                && let Some(path) = path
            {
                self.c.emit(ViewEvent::DownloadEnded { id, path, ok });
            }
        }
    }
}

wrap_resource_handler! {
    // One answer the request wall gives itself: a refusal or a file, never the network.
    struct Served {
        status: u16,
        mime: String,
        headers: Vec<(String, String)>,
        body: Arc<Vec<u8>>,
        at: Arc<Mutex<usize>>,
    }

    impl ResourceHandler {
        fn open(
            &self,
            _request: Option<&mut Request>,
            handle_request: Option<&mut ::std::os::raw::c_int>,
            _callback: Option<&mut Callback>,
        ) -> ::std::os::raw::c_int {
            if let Some(h) = handle_request {
                *h = 1;
            }
            1
        }

        fn response_headers(
            &self,
            response: Option<&mut Response>,
            response_length: Option<&mut i64>,
            _redirect_url: Option<&mut CefString>,
        ) {
            if let Some(r) = response {
                r.set_status(i32::from(self.status));
                let reason = if self.status == 200 { "OK" } else { refusal_reason(self.status) };
                r.set_status_text(Some(&reason.into()));
                // CEF takes the media type and its charset apart (`text/html; charset=utf-8` as a whole reads as
                // no type, and the page shows as text).
                let (mime, charset) = split_mime(&self.mime);
                if !mime.is_empty() {
                    r.set_mime_type(Some(&mime.as_str().into()));
                }
                if let Some(c) = charset {
                    r.set_charset(Some(&c.as_str().into()));
                }
                for (k, v) in &self.headers {
                    if !k.eq_ignore_ascii_case("content-type") {
                        r.set_header_by_name(Some(&k.as_str().into()), Some(&v.as_str().into()), 1);
                    }
                }
            }
            if let Some(len) = response_length {
                *len = i64::try_from(self.body.len()).unwrap_or(0);
            }
        }

        fn read(
            &self,
            data_out: *mut u8,
            bytes_to_read: ::std::os::raw::c_int,
            bytes_read: Option<&mut ::std::os::raw::c_int>,
            _callback: Option<&mut ResourceReadCallback>,
        ) -> ::std::os::raw::c_int {
            let mut at = self.at.lock().unwrap_or_else(|e| e.into_inner());
            let left = self.body.len().saturating_sub(*at);
            let n = left.min(usize::try_from(bytes_to_read).unwrap_or(0));
            if n > 0 && !data_out.is_null() {
                // SAFETY: CEF hands a buffer of at least `bytes_to_read` bytes for this call; `n` is no more.
                unsafe { std::ptr::copy_nonoverlapping(self.body[*at..].as_ptr(), data_out, n) };
                *at += n;
            }
            if let Some(b) = bytes_read {
                *b = i32::try_from(n).unwrap_or(0);
            }
            i32::from(n > 0)
        }

        fn cancel(&self) {}
    }
}

/// The reason phrase of a refusal (the Windows host's).
pub fn refusal_reason(status: u16) -> &'static str {
    match status {
        403 => "Blocked by Flare",
        404 => "Not found",
        413 => "Too large",
        503 => "Busy",
        _ => "Refused",
    }
}

/// A media type and its charset: `text/html; charset=utf-8` is (`text/html`, `utf-8`).
pub fn split_mime(m: &str) -> (String, Option<String>) {
    let mut parts = m.split(';');
    let base = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let charset = parts.find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| v.trim().trim_matches('"').to_string())
    });
    (base, charset)
}

/// The handler a request of a walled view gets (CEF's IO thread): the wall's answer, served here or passed on.
fn served(answer: Answer) -> Option<ResourceHandler> {
    let (status, mime, headers, body) = match answer {
        Answer::Pass => return None,
        // A refusal is a real answer with its status, as the Windows host gives one (an empty body reads as a broken
        // response to Chromium, so it carries its reason).
        Answer::Refuse(status) => (
            status,
            "text/plain; charset=utf-8".to_string(),
            vec![("X-Content-Type-Options".to_string(), "nosniff".to_string())],
            Arc::new(refusal_reason(status).as_bytes().to_vec()),
        ),
        Answer::Serve {
            status,
            mime,
            headers,
            body,
        } => (status, mime, headers, body),
    };
    Some(Served::new(
        status,
        mime,
        headers,
        body,
        Arc::new(Mutex::new(0)),
    ))
}

wrap_resource_request_handler! {
    // The request wall of one view (or of a request context, for requests no browser makes: service workers).
    pub struct Wall {
        rule: RequestRule,
        state: Option<Shared>,
        events: Option<EventSink>,
    }

    impl ResourceRequestHandler {
        // The bindings' default answer is RV_CANCEL (0): every request would be dropped. The wall answers in
        // `resource_handler`, so the request goes on to it here.
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            ReturnValue::CONTINUE
        }

        fn resource_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            let url = request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
            let answer = (self.rule)(&url);
            if matches!(answer, Answer::Refuse(_))
                && let Some(s) = &self.state
            {
                lock(s).refused.requests += 1;
            }
            served(answer)
        }

        // The main frame's answer: a failed load's end says the server's status (rule 1790).
        fn on_resource_response(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            response: Option<&mut Response>,
        ) -> ::std::os::raw::c_int {
            if let (Some(s), Some(req), Some(resp)) = (&self.state, request, response)
                && req.resource_type() == ResourceType::MAIN_FRAME
            {
                lock(s).main_http = resp.status();
            }
            0
        }

        // A scheme that would start a program (`mailto:`, `zoommtg:`): never; the view's owner is told.
        fn on_protocol_execution(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            allow_os_execution: Option<&mut ::std::os::raw::c_int>,
        ) {
            if let Some(a) = allow_os_execution {
                *a = 0;
            }
            if let Some(s) = &self.state {
                lock(s).refused.os_launches += 1;
            }
            if let Some(sink) = &self.events {
                let url = request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
                let from = browser
                    .and_then(|b| b.main_frame())
                    .map(|f| CefString::from(&f.url()).to_string())
                    .unwrap_or_default();
                sink(ViewEvent::External { url, from });
            }
        }
    }
}

/// The request wall for a request context (requests of no browser, such as a service worker's).
pub fn context_wall(rule: RequestRule) -> ResourceRequestHandler {
    Wall::new(rule, None, None)
}

wrap_request_handler! {
    struct Requests {
        c: C,
    }

    impl RequestHandler {
        fn on_before_browse(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: ::std::os::raw::c_int,
            _is_redirect: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let Some(request) = request else { return 1 };
            let url = CefString::from(&request.url()).to_string();
            let main = frame.is_some_and(|f| f.is_main() != 0);
            let armed = lock(&self.c.state).armed;
            // The blank page a view is made on, before its own address: inert, and never reported.
            if !armed && url == "about:blank" {
                return 0;
            }
            // The page the navigation leaves (the main frame's address only changes once the new one commits).
            let from = browser
                .and_then(|b| b.main_frame())
                .map(|f| CefString::from(&f.url()).to_string())
                .unwrap_or_default();
            let allowed = self.c.walls.nav.as_ref().is_none_or(|rule| rule(&url, main, &from));
            if !allowed {
                {
                    let mut s = lock(&self.c.state);
                    s.refused.navigations += 1;
                    if main {
                        s.refused_main = Some(url.clone());
                    }
                }
                if armed || main {
                    self.c.emit(ViewEvent::Refused { url, from, main });
                }
                return 1;
            }
            if main {
                // A number of the view's own (as WebView2's `NavigationId`): CEF's request identifier is still 0 here,
                // so every navigation had the same one and a call could be answered on an earlier load's end (rule 1159).
                let nav = next_nav();
                {
                    let mut s = lock(&self.c.state);
                    s.nav = nav;
                    s.main_http = 0;
                }
                if armed {
                    self.c.emit(ViewEvent::Loading { url, nav, from });
                }
            }
            0
        }

        // A middle click or Cmd+click asks for a tab of its own: this view, or nothing.
        fn on_open_urlfrom_tab(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            target_url: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            user_gesture: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let url = text(target_url);
            let Some(b) = browser else { return 1 };
            let from = b
                .main_frame()
                .map(|f| CefString::from(&f.url()).to_string())
                .unwrap_or_default();
            let same = match &self.c.walls.new_window_rule {
                Some(rule) => {
                    let ask = WindowAsk { url: url.clone(), name: String::new(), features: false, user: user_gesture != 0, from };
                    // A tab of its own is never a pop-up: only the same view, or nothing.
                    matches!(rule(&ask), NewWindow::SameView) && same_view_target_ok(&url)
                }
                None => {
                    self.c.walls.new_windows == NewWindows::SameView
                        && popup_target_allowed(&url, self.c.walls.nav.as_ref())
                }
            };
            if same && let Some(f) = b.main_frame() {
                f.load_url(Some(&url.as_str().into()));
            }
            1
        }

        fn on_certificate_error(
            &self,
            _browser: Option<&mut Browser>,
            cert_error: Errorcode,
            request_url: Option<&CefString>,
            _ssl_info: Option<&mut Sslinfo>,
            _callback: Option<&mut Callback>,
        ) -> ::std::os::raw::c_int {
            // Noted only: 0 cancels the request, CEF's own answer, so the page shows Chromium's error page as before.
            let status = status::web_error_status(cert_error.get_raw());
            self.c.emit(ViewEvent::Cert { url: text(request_url), status });
            0
        }

        // A client certificate is never picked (CEF's default shows a picker when the system has one): the request
        // goes on with none at once, and the owner is told (rule 1781, as WebView2's `ClientCertificateRequested`).
        fn on_select_client_certificate(
            &self,
            _browser: Option<&mut Browser>,
            _is_proxy: ::std::os::raw::c_int,
            host: Option<&CefString>,
            _port: ::std::os::raw::c_int,
            _certificates: Option<&[Option<X509Certificate>]>,
            callback: Option<&mut SelectClientCertificateCallback>,
        ) -> ::std::os::raw::c_int {
            lock(&self.c.state).refused.certificates += 1;
            if let Some(cb) = callback {
                cb.select(None);
            }
            self.c.emit(ViewEvent::ClientCertificate { url: format!("https://{}/", text(host)) });
            1
        }

        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            is_navigation: ::std::os::raw::c_int,
            _is_download: ::std::os::raw::c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut ::std::os::raw::c_int>,
        ) -> Option<ResourceRequestHandler> {
            // With no request wall, a navigation still gets one that lets every request through: its launch of a
            // program is where the owner hears of a link to an app in a frame.
            let rule = match self.c.walls.requests.clone() {
                Some(rule) => rule,
                None if is_navigation != 0 => Arc::new(|_: &str| Answer::Pass),
                None => return None,
            };
            Some(Wall::new(rule, Some(self.c.state.clone()), self.c.events.clone()))
        }

        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            status: TerminationStatus,
            error_code: ::std::os::raw::c_int,
            error_string: Option<&CefString>,
        ) {
            let why = format!(
                "the page's process ended ({}, code {error_code})",
                termination_words(status)
            );
            lock(&self.c.state).gone = Some(why.clone());
            self.c.drop_asks(false);
            self.c.emit(ViewEvent::Gone {
                why,
                reason: termination_reason(status),
                code: error_code,
                what: text(error_string),
            });
        }
    }
}

/// After the first page's load ends, the blank page the view was made on leaves the history (once).
fn forget_blank(c: &C, browser: Option<&mut Browser>) {
    let due = std::mem::take(&mut lock(&c.state).reset_pending);
    if !due {
        return;
    }
    let Some(host) = browser.and_then(|b| b.host()) else {
        return;
    };
    if let Ok((_, msg)) = cdp_message(
        u64::try_from(RESET_ID).unwrap_or(0),
        "Page.resetNavigationHistory",
        &Value::Null,
    ) {
        host.send_dev_tools_message(Some(&msg));
    }
}

/// The reason of a page process's end in the words the diagnostics log uses for WebView2's (`process_reason_word`).
fn termination_reason(s: TerminationStatus) -> &'static str {
    if s == TerminationStatus::PROCESS_CRASHED {
        "crashed"
    } else if s == TerminationStatus::PROCESS_WAS_KILLED {
        "terminated"
    } else if s == TerminationStatus::PROCESS_OOM {
        "out-of-memory"
    } else if s == TerminationStatus::LAUNCH_FAILED {
        "launch-failed"
    } else {
        "unexpected"
    }
}

fn termination_words(s: TerminationStatus) -> &'static str {
    if s == TerminationStatus::PROCESS_CRASHED {
        "crashed"
    } else if s == TerminationStatus::PROCESS_WAS_KILLED {
        "killed"
    } else if s == TerminationStatus::PROCESS_OOM {
        "out of memory"
    } else if s == TerminationStatus::LAUNCH_FAILED {
        "could not start"
    } else {
        "ended abnormally"
    }
}

wrap_dev_tools_message_observer! {
    struct DevTools {
        c: C,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: ::std::os::raw::c_int,
            success: ::std::os::raw::c_int,
            result: Option<&[u8]>,
        ) {
            let body = String::from_utf8_lossy(result.unwrap_or_default()).into_owned();
            if message_id == RESET_ID {
                // The history is the page alone now: nothing to go back or forward to.
                lock(&self.c.state).history = Some((false, false));
                self.c.emit(ViewEvent::History { can_back: false, can_forward: false });
                return;
            }
            let answer = if success != 0 { Ok(body) } else { Err(cdp_error(&body)) };
            let (to_owner, setup) = {
                let mut s = lock(&self.c.state);
                let setup = s.setup.contains(&message_id);
                if setup || self.c.events.is_none() {
                    s.cdp.insert(message_id, answer.clone());
                    (false, setup)
                } else {
                    (true, false)
                }
            };
            if to_owner && let Ok(id) = u64::try_from(message_id) {
                self.c.emit(ViewEvent::Cdp { id, result: answer });
            } else if setup {
                self.c.emit(ViewEvent::SetupAnswered);
            }
        }

        fn on_dev_tools_event(
            &self,
            _browser: Option<&mut Browser>,
            method: Option<&CefString>,
            params: Option<&[u8]>,
        ) {
            let method = text(method);
            lock(&self.c.state).cdp_events += 1;
            if !matches!(
                method.as_str(),
                "Page.frameNavigated" | "Page.navigatedWithinDocument" | "Runtime.bindingCalled"
            ) {
                return;
            }
            let Ok(p) = serde_json::from_slice::<Value>(params.unwrap_or_default()) else { return };
            let event = {
                let mut s = lock(&self.c.state);
                page_event(&mut s, &method, &p)
            };
            if let Some(e) = event {
                self.c.emit(e);
            }
        }
    }
}

/// The view event a DevTools event of the page is, if any: a new document in the main frame (`Url`), a change of
/// address inside it (`SameDocument`), a call of the bridge's binding.
fn page_event(s: &mut State, method: &str, p: &Value) -> Option<ViewEvent> {
    let str_of = |v: &Value| v.as_str().unwrap_or_default().to_string();
    match method {
        "Page.frameNavigated" => {
            let f = &p["frame"];
            if f.get("parentId").is_some() {
                return None;
            }
            s.main_frame = str_of(&f["id"]);
            let url = format!("{}{}", str_of(&f["url"]), str_of(&f["urlFragment"]));
            (s.armed && url != "about:blank").then_some(ViewEvent::Url { url })
        }
        "Page.navigatedWithinDocument" => {
            (s.armed && str_of(&p["frameId"]) == s.main_frame).then(|| ViewEvent::SameDocument {
                url: str_of(&p["url"]),
            })
        }
        "Runtime.bindingCalled" => {
            let name = str_of(&p["name"]);
            (s.binding.as_deref() == Some(name.as_str())).then(|| ViewEvent::Binding {
                payload: str_of(&p["payload"]),
                url: s.url.clone(),
            })
        }
        _ => None,
    }
}

/// Every handler of a view (one field, so the client stays a small struct).
#[derive(Clone)]
struct Handlers {
    render: RenderHandler,
    load: LoadHandler,
    display: DisplayHandler,
    life: LifeSpanHandler,
    menu: ContextMenuHandler,
    dialogs: JsdialogHandler,
    files: DialogHandler,
    permissions: PermissionHandler,
    focus: FocusHandler,
    download: DownloadHandler,
    requests: RequestHandler,
    keys: KeyboardHandler,
    finder: FindHandler,
}

wrap_client! {
    struct ViewClient {
        h: Handlers,
    }

    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(self.h.render.clone())
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(self.h.load.clone())
        }
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(self.h.display.clone())
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(self.h.life.clone())
        }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(self.h.menu.clone())
        }
        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            Some(self.h.dialogs.clone())
        }
        fn dialog_handler(&self) -> Option<DialogHandler> {
            Some(self.h.files.clone())
        }
        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(self.h.permissions.clone())
        }
        fn focus_handler(&self) -> Option<FocusHandler> {
            Some(self.h.focus.clone())
        }
        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(self.h.download.clone())
        }
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(self.h.requests.clone())
        }
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(self.h.keys.clone())
        }
        fn find_handler(&self) -> Option<FindHandler> {
            Some(self.h.finder.clone())
        }
    }
}

/// The client of a view: every handler on the view's shared context.
fn view_client(c: &C) -> Client {
    ViewClient::new(Handlers {
        render: Render::new(c.clone()),
        load: Load::new(c.clone()),
        display: Display::new(c.clone()),
        life: LifeSpan::new(c.clone()),
        menu: Menu::new(c.clone()),
        dialogs: Dialogs::new(c.clone()),
        files: Files::new(c.clone()),
        permissions: Permissions::new(c.clone()),
        focus: Focus::new(c.clone()),
        download: Download::new(c.clone()),
        requests: Requests::new(c.clone()),
        keys: Keys::new(c.clone()),
        finder: Finder::new(c.clone()),
    })
}

/// A DevTools error as one sentence: Chromium's `{"code":-32000,"message":"..."}`, its message first.
pub fn cdp_error(body: &str) -> String {
    match serde_json::from_str::<Value>(body) {
        Ok(v) => match v.get("message").and_then(Value::as_str) {
            Some(m) => format!("{m} {body}"),
            None => body.to_string(),
        },
        Err(_) if body.is_empty() => "the DevTools call failed".to_string(),
        Err(_) => body.to_string(),
    }
}

/// The DevTools message `SendDevToolsMessage` takes: `{"id":..,"method":..,"params":..}`. Ids are CEF's `int`.
pub fn cdp_message(id: u64, method: &str, params: &Value) -> Result<(i32, Vec<u8>), String> {
    let id = i32::try_from(id).map_err(|_| format!("DevTools id {id} is past CEF's int"))?;
    let params = if params.is_object() {
        params.clone()
    } else {
        Value::Object(Default::default())
    };
    let msg = serde_json::json!({"id": id, "method": method, "params": params});
    Ok((id, msg.to_string().into_bytes()))
}

/// The size of a new view.
#[derive(Clone, Copy, Debug)]
pub struct ViewSize {
    pub width: i32,
    pub height: i32,
    pub scale: f32,
}

/// How a view is made ([`View::create`]).
pub struct Options {
    pub url: String,
    pub size: ViewSize,
    pub walls: Walls,
    pub events: Option<EventSink>,
    /// The request context (the profile) the view runs in; None for an in-memory one of its own.
    pub context: Option<RequestContext>,
    /// A script that runs in every document of the view before the page's own
    /// (`Page.addScriptToEvaluateOnNewDocument`): the view navigates only once it is in.
    pub init_script: Option<String>,
    /// A global function the page may call with one string (`Runtime.addBinding`), reported as
    /// [`ViewEvent::Binding`].
    pub binding: Option<String>,
    pub frame_rate: i32,
}

/// A key as CEF takes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Key {
    pub kind: KeyKind,
    /// The Windows virtual-key code (Chromium's `keyCode`).
    pub windows_code: i32,
    /// The macOS key code (`kVK_*`).
    pub native_code: i32,
    /// The UTF-16 character, for a `Char`.
    pub character: u16,
    pub unmodified: u16,
    /// CEF's event flags ([`crate::status::flags`]).
    pub modifiers: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyKind {
    #[default]
    Down,
    Up,
    Char,
}

/// A mouse button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// One windowless browser.
pub struct View {
    browser: Browser,
    state: Shared,
    _observer: Option<Registration>,
}

fn new_state(size: ViewSize) -> Shared {
    Arc::new(Mutex::new(State {
        width: size.width,
        height: size.height,
        scale: size.scale,
        ..Default::default()
    }))
}

impl View {
    /// The engine tests' plain view: windowless, Alloy style, its own in-memory request context, no walls, no
    /// event sink; it starts `url` at once.
    pub fn open(url: &str, size: ViewSize) -> Result<View, String> {
        let state = new_state(size);
        {
            let mut s = lock(&state);
            s.armed = true;
        }
        Self::make(url, state, Walls::default(), None, None, 30)
    }

    /// A view with walls and an event sink. It is made on `about:blank` and navigates to `opts.url` only when its
    /// setup (the Page domain, the script and the binding) has answered ([`View::poll`] does it;
    /// [`ViewEvent::Armed`] says so).
    pub fn create(opts: Options) -> Result<View, String> {
        let state = new_state(opts.size);
        let c = Ctx {
            state: state.clone(),
            walls: opts.walls.clone(),
            events: opts.events.clone(),
            made: None,
            pending: Mutex::default(),
        };
        {
            let mut s = lock(&state);
            s.start_url = opts.url.clone();
            s.binding = opts.binding.clone();
        }
        let view = Self::make_with("about:blank", Arc::new(c), opts.context, opts.frame_rate)?;
        let mut calls: Vec<(&str, Value)> = vec![("Page.enable", serde_json::json!({}))];
        if let Some(src) = &opts.init_script {
            calls.push((
                "Page.addScriptToEvaluateOnNewDocument",
                serde_json::json!({"source": src}),
            ));
        }
        if let Some(name) = &opts.binding {
            calls.push(("Runtime.addBinding", serde_json::json!({"name": name})));
            calls.push(("Runtime.enable", serde_json::json!({})));
        }
        for (i, (method, params)) in calls.into_iter().enumerate() {
            let id = SETUP_IDS - i32::try_from(i).unwrap_or(0);
            lock(&view.state).setup.insert(id);
            view.cdp_send(u64::try_from(id).unwrap_or(0), method, &params)?;
        }
        Ok(view)
    }

    fn make(
        url: &str,
        state: Shared,
        walls: Walls,
        events: Option<EventSink>,
        context: Option<RequestContext>,
        frame_rate: i32,
    ) -> Result<View, String> {
        let c = Arc::new(Ctx {
            state,
            walls,
            events,
            made: None,
            pending: Mutex::default(),
        });
        Self::make_with(url, c, context, frame_rate)
    }

    fn make_with(
        url: &str,
        c: C,
        context: Option<RequestContext>,
        frame_rate: i32,
    ) -> Result<View, String> {
        let state = c.state.clone();
        lock(&state).dev_tools = c.walls.dev_tools;
        let mut client = view_client(&c);
        let window_info = WindowInfo {
            windowless_rendering_enabled: 1,
            // Windowless needs the Alloy style (no Chrome UI, no window).
            runtime_style: RuntimeStyle::ALLOY,
            ..Default::default()
        };
        let settings = BrowserSettings {
            windowless_frame_rate: frame_rate.clamp(1, 60),
            ..Default::default()
        };
        // An in-memory context of the view's own unless the owner gives one: nothing is shared with another
        // view or kept on disk.
        let mut context = context.or_else(|| {
            request_context_create_context(Some(&RequestContextSettings::default()), None)
        });
        let browser = browser_host_create_browser_sync(
            Some(&window_info),
            Some(&mut client),
            Some(&url.into()),
            Some(&settings),
            None,
            context.as_mut(),
        )
        .ok_or("CEF did not create the browser")?;
        let host = browser.host().ok_or("the browser has no host")?;
        let observer = host.add_dev_tools_message_observer(Some(&mut DevTools::new(c)));
        if observer.is_none() {
            return Err("the DevTools observer was refused".to_string());
        }
        Ok(View {
            browser,
            state,
            _observer: observer,
        })
    }

    /// Takes in the setup's answers: once all came, the view navigates to its address (Ok(true)); an answer that
    /// failed is the view's end (Err). Ok(false) while waiting, and for a view already armed.
    pub fn poll(&self) -> Result<bool, String> {
        let url = {
            let mut s = lock(&self.state);
            if s.armed || s.setup.is_empty() {
                return Ok(false);
            }
            let ids: Vec<i32> = s.setup.iter().copied().collect();
            if !ids.iter().all(|id| s.cdp.contains_key(id)) {
                return Ok(false);
            }
            let mut why = None;
            for id in ids {
                if let Some(Err(e)) = s.cdp.remove(&id) {
                    why.get_or_insert(e);
                }
            }
            s.setup.clear();
            if let Some(e) = why {
                return Err(format!("the view's setup failed: {e}"));
            }
            s.armed = true;
            s.reset_pending = true;
            s.start_url.clone()
        };
        self.navigate(&url);
        Ok(true)
    }

    /// What the handlers reported so far.
    pub fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// The page's latest picture with its popup layer, if it painted.
    pub fn frame(&self) -> Option<Paint> {
        lock(&self.state).frame()
    }

    fn host(&self) -> Result<BrowserHost, String> {
        self.browser
            .host()
            .ok_or_else(|| "the browser has no host".to_string())
    }

    /// Sends one DevTools call; its answer comes to [`View::cdp_take`] (no sink) or as [`ViewEvent::Cdp`].
    pub fn cdp_send(&self, id: u64, method: &str, params: &Value) -> Result<(), String> {
        let (_, msg) = cdp_message(id, method, params)?;
        if self.host()?.send_dev_tools_message(Some(&msg)) != 1 {
            return Err(format!("CEF did not take the DevTools call {method}"));
        }
        Ok(())
    }

    /// The answer of call `id`, once it came.
    pub fn cdp_take(&self, id: u64) -> Option<Result<String, String>> {
        let id = i32::try_from(id).ok()?;
        lock(&self.state).cdp.remove(&id)
    }

    /// Loads `url` in the main frame.
    pub fn navigate(&self, url: &str) {
        if let Some(f) = self.browser.main_frame() {
            f.load_url(Some(&url.into()));
        }
    }

    pub fn back(&self) {
        self.browser.go_back();
    }

    pub fn forward(&self) {
        self.browser.go_forward();
    }

    pub fn reload(&self) {
        self.browser.reload();
    }

    pub fn stop(&self) {
        self.browser.stop_load();
    }

    /// Runs a script in the main frame (no answer; `Runtime.evaluate` is the way to read one back).
    pub fn exec(&self, js: &str) {
        if let Some(f) = self.browser.main_frame() {
            f.execute_java_script(Some(&js.into()), None, 0);
        }
    }

    /// Changes the view's size (CSS pixels) and device scale, and tells CEF.
    pub fn resize_scaled(&self, width: i32, height: i32, scale: f32) -> Result<(), String> {
        let scale_changed = {
            let mut s = lock(&self.state);
            s.width = width;
            s.height = height;
            let changed = (s.scale - scale).abs() > f32::EPSILON;
            s.scale = scale;
            changed
        };
        let h = self.host()?;
        if scale_changed {
            h.notify_screen_info_changed();
        }
        h.was_resized();
        Ok(())
    }

    /// Changes the view's size (CSS pixels) and tells CEF.
    pub fn resize(&self, width: i32, height: i32) -> Result<(), String> {
        let scale = lock(&self.state).scale;
        self.resize_scaled(width, height, scale)
    }

    /// Hidden: no paints, timers slowed (a panel that is not shown); shown again with false.
    pub fn set_hidden(&self, hidden: bool) {
        if let Ok(h) = self.host() {
            h.was_hidden(i32::from(hidden));
        }
    }

    /// Gives the page the keyboard (true) or takes it away.
    pub fn set_focus(&self, focus: bool) {
        if let Ok(h) = self.host() {
            h.set_focus(i32::from(focus));
        }
        lock(&self.state).focused = focus;
    }

    /// The browser's own zoom, as a factor (1.0 is 100 %).
    pub fn set_zoom(&self, factor: f64) {
        if let Ok(h) = self.host() {
            h.set_zoom_level(status::zoom_level(factor));
        }
    }

    /// Finds `text` in the page (`find_next`: the next match of the same search, `forward` or back); the count comes
    /// as [`ViewEvent::Found`].
    pub fn find(&self, text: &str, forward: bool, find_next: bool) {
        if let Ok(h) = self.host() {
            h.find(
                Some(&text.into()),
                i32::from(forward),
                0,
                i32::from(find_next),
            );
        }
    }

    /// Ends the find: the matches are no longer marked (the active one stays selected).
    pub fn stop_finding(&self) {
        if let Ok(h) = self.host() {
            h.stop_finding(0);
        }
    }

    pub fn zoom_level(&self) -> f64 {
        self.host().map(|h| h.zoom_level()).unwrap_or(0.0)
    }

    /// The pointer moved to (x, y), CSS pixels of the view; `leave` when it left the view.
    pub fn mouse_move(&self, x: i32, y: i32, modifiers: u32, leave: bool) {
        if let Ok(h) = self.host() {
            let e = MouseEvent { x, y, modifiers };
            h.send_mouse_move_event(Some(&e), i32::from(leave));
        }
    }

    /// A button went down or up at (x, y); `clicks` is the click count (2 for a double click).
    pub fn mouse_button(&self, x: i32, y: i32, button: Button, up: bool, clicks: i32, mods: u32) {
        if let Ok(h) = self.host() {
            let e = MouseEvent {
                x,
                y,
                modifiers: mods,
            };
            let b = match button {
                Button::Left => MouseButtonType::LEFT,
                Button::Middle => MouseButtonType::MIDDLE,
                Button::Right => MouseButtonType::RIGHT,
            };
            h.send_mouse_click_event(Some(&e), b, i32::from(up), clicks.max(1));
        }
    }

    /// A wheel or trackpad scroll at (x, y) by (dx, dy) CSS pixels (positive dy scrolls the page up, as CEF has it).
    pub fn wheel(&self, x: i32, y: i32, dx: i32, dy: i32, mods: u32) {
        if let Ok(h) = self.host() {
            let e = MouseEvent {
                x,
                y,
                modifiers: mods,
            };
            h.send_mouse_wheel_event(Some(&e), dx, dy);
        }
    }

    pub fn key(&self, k: Key) {
        let Ok(h) = self.host() else { return };
        if k.kind == KeyKind::Down && k.modifiers & status::flags::COMMAND != 0 {
            let mut s = lock(&self.state);
            if s.person_cmd_keys.len() >= 8 {
                s.person_cmd_keys.pop_front();
            }
            s.person_cmd_keys.push_back(k.windows_code);
        }
        let e = KeyEvent {
            type_: match k.kind {
                KeyKind::Down => KeyEventType::RAWKEYDOWN,
                KeyKind::Up => KeyEventType::KEYUP,
                KeyKind::Char => KeyEventType::CHAR,
            },
            modifiers: k.modifiers,
            windows_key_code: k.windows_code,
            native_key_code: k.native_code,
            character: k.character,
            unmodified_character: k.unmodified,
            ..Default::default()
        };
        h.send_key_event(Some(&e));
    }

    /// The IME's text being composed (underlined, not yet the page's), the caret at `cursor` (UTF-16 units).
    pub fn ime_compose(&self, text: &str, cursor: u32) {
        if let Ok(h) = self.host() {
            let none = Range {
                from: u32::MAX,
                to: u32::MAX,
            };
            let sel = Range {
                from: cursor,
                to: cursor,
            };
            h.ime_set_composition(Some(&text.into()), None, Some(&none), Some(&sel));
        }
    }

    /// The IME's text is chosen: it goes into the page.
    pub fn ime_commit(&self, text: &str) {
        if let Ok(h) = self.host() {
            let none = Range {
                from: u32::MAX,
                to: u32::MAX,
            };
            h.ime_commit_text(Some(&text.into()), Some(&none), 0);
        }
    }

    pub fn ime_cancel(&self) {
        if let Ok(h) = self.host() {
            h.ime_cancel_composition();
        }
    }

    /// The owner's answer to a held download: a yes saves it as `to` (never asking where), a no (None) cancels it.
    /// False for an id that is not held.
    pub fn answer_download(&self, id: u64, to: Option<&Path>) -> bool {
        // Taken out under the lock, called after it: CEF may call the download handlers back at once.
        // Even letting go of a CEF object can run CEF's work (and its handlers) at once, so the before-download
        // callback leaves the lock first and is answered or dropped after it.
        let (callback, cancel) = {
            let mut s = lock(&self.state);
            let Some(held) = s.downloads.get_mut(&id) else {
                return false;
            };
            if let Some(path) = to {
                held.path = Some(path.to_path_buf());
                (held.callback.take(), None)
            } else {
                held.cancel = true;
                (held.callback.take(), held.item_callback.clone())
            }
        };
        match (callback, to) {
            (Some(cb), Some(path)) => {
                let p = path.to_string_lossy().into_owned();
                cb.cont(Some(&p.as_str().into()), 0);
            }
            (cb, _) => drop(cb),
        }
        if let Some(cb) = cancel {
            cb.cancel();
        }
        true
    }

    /// The person's reply to a held ask ([`ViewEvent::Ask`]). False for an id that is not held (answered, or gone).
    pub fn reply(&self, id: u64, reply: Reply) -> bool {
        let Some(w) = lock(&self.state).asks.remove(&id) else {
            return false;
        };
        answer(w, reply);
        true
    }

    /// Every held ask answered no (the view is closing).
    pub fn cancel_asks(&self) {
        let ids: Vec<u64> = lock(&self.state).asks.keys().copied().collect();
        for id in ids {
            self.reply(id, Reply::No);
        }
    }

    /// The page's DevTools in a window of their own (the person asked: F12, Cmd+Option+I). Nothing for a view whose
    /// walls do not allow them ([`Walls::dev_tools`]).
    pub fn show_dev_tools(&self) {
        if !lock(&self.state).dev_tools {
            return;
        }
        if let Ok(h) = self.host() {
            open_dev_tools(&h, None);
        }
    }

    /// Every held download is cancelled (the view is closing, the window is ending).
    pub fn cancel_downloads(&self) {
        let ids: Vec<u64> = lock(&self.state).downloads.keys().copied().collect();
        for id in ids {
            self.answer_download(id, None);
        }
    }

    /// Asks for a fresh paint of the whole view.
    pub fn invalidate(&self) {
        if let Ok(h) = self.host() {
            h.invalidate(PaintElementType::VIEW);
        }
    }

    /// The main frame's address now.
    pub fn url(&self) -> String {
        self.browser
            .main_frame()
            .map(|f| CefString::from(&f.url()).to_string())
            .unwrap_or_default()
    }

    /// Closes the browser (forced: no unload question). [`ViewEvent::Closed`] follows.
    pub fn close(&self) {
        self.cancel_downloads();
        self.cancel_asks();
        lock(&self.state).owner_closing = true;
        if let Ok(h) = self.host() {
            h.close_browser(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(id: i32, label: &str) -> MenuItem {
        MenuItem {
            id,
            label: label.to_string(),
            enabled: true,
            checked: false,
        }
    }

    fn sep() -> MenuItem {
        MenuItem {
            id: 0,
            label: String::new(),
            enabled: false,
            checked: false,
        }
    }

    #[test]
    fn a_page_menu_has_no_stray_separator_and_no_mnemonic_marks() {
        let got = tidy_menu(vec![
            sep(),
            row(100, "&Back"),
            sep(),
            sep(),
            row(113, "Copy && Paste"),
            sep(),
        ]);
        assert_eq!(got, vec![row(100, "Back"), sep(), row(113, "Copy & Paste")]);
        assert!(tidy_menu(vec![sep(), sep()]).is_empty());
    }

    #[test]
    fn a_file_chooser_takes_the_pages_extensions_or_any_file() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // `accept=".png,image/jpeg"`: CEF names each filter's extensions.
        assert_eq!(
            file_types(
                &s(&[".png", "image/jpeg"]),
                &s(&[".png", ".jpg;.jpeg;.JPE"])
            ),
            s(&["png", "jpg", "jpeg", "jpe"])
        );
        // A bare extension with nothing listed for it.
        assert_eq!(file_types(&s(&[".PDF"]), &[]), s(&["pdf"]));
        assert_eq!(
            file_types(&s(&[".txt"]), &s(&[".txt;"])),
            s(&["txt"]),
            "an empty piece is skipped"
        );
        assert_eq!(file_types(&s(&[".md"]), &s(&["*.md"])), s(&["md"]));
        assert!(
            file_types(&s(&["*"]), &s(&["*"])).is_empty(),
            "a wildcard is any file"
        );
        // A type CEF could not name, or no filter at all: any file.
        assert!(file_types(&s(&["image/*", ".png"]), &s(&["", ".png"])).is_empty());
        assert!(file_types(&[], &[]).is_empty());
    }

    #[test]
    fn a_reply_of_the_wrong_kind_is_a_no_and_a_menu_skips_print_and_view_source() {
        // Print (rule 1034) and View Source are CEF's 131 and 132; the page menu's own rows are in CEF's user range.
        assert_eq!(LEFT_OUT, [131, 132]);
        for id in [OPEN_LINK, COPY_LINK, INSPECT] {
            assert!((26500..=28500).contains(&id));
        }
        assert!(sep().is_separator() && !row(1, "x").is_separator());
    }

    #[test]
    fn a_same_view_answer_loads_a_web_address_or_a_blob_and_never_a_script() {
        for bad in [
            "javascript:alert(1)",
            " JavaScript:x",
            "data:text/html,x",
            "file:///etc/hosts",
            "chrome://version",
        ] {
            assert!(!same_view_target_ok(bad), "{bad}");
        }
        for good in [
            "https://a.test/",
            "http://a.test/",
            "blob:https://a.test/1234",
        ] {
            assert!(same_view_target_ok(good), "{good}");
        }
    }

    #[test]
    fn a_popup_loads_only_a_web_address_the_navigation_rule_allows() {
        for bad in [
            "javascript:alert(document.domain)",
            " JavaScript:alert(1)",
            "data:text/html,<script>1</script>",
            "file:///etc/passwd",
            "chrome://settings",
            "devtools://devtools/bundled/inspector.html",
            "blob:https://a.test/1",
            "",
        ] {
            assert!(!popup_target_allowed(bad, None), "{bad}");
        }
        assert!(popup_target_allowed("https://example.com/", None));
        assert!(popup_target_allowed("http://example.com/", None));
        let only_a: NavRule = Arc::new(|u, main, _| main && u.starts_with("https://a.test/"));
        assert!(popup_target_allowed("https://a.test/x", Some(&only_a)));
        assert!(!popup_target_allowed("https://b.test/x", Some(&only_a)));
    }

    #[test]
    fn a_devtools_call_is_one_message_with_the_callers_id_and_an_object_for_params() {
        let (id, msg) = cdp_message(7, "DOM.focus", &json!({"backendNodeId": 12})).unwrap();
        assert_eq!(id, 7);
        let v: Value = serde_json::from_slice(&msg).unwrap();
        assert_eq!(
            v,
            json!({"id": 7, "method": "DOM.focus", "params": {"backendNodeId": 12}})
        );
        let (_, msg) = cdp_message(8, "DOM.enable", &Value::Null).unwrap();
        let v: Value = serde_json::from_slice(&msg).unwrap();
        assert_eq!(v["params"], json!({}));
    }

    #[test]
    fn an_id_past_cefs_int_is_refused_not_wrapped() {
        assert!(cdp_message(u64::from(u32::MAX), "DOM.enable", &json!({})).is_err());
        assert!(cdp_message(i32::MAX as u64, "DOM.enable", &json!({})).is_ok());
    }

    #[test]
    fn a_devtools_error_reads_as_its_message_with_chromiums_object() {
        let e = cdp_error(r#"{"code":-32603,"message":"Internal error"}"#);
        assert!(e.starts_with("Internal error "), "{e}");
        assert!(e.contains("-32603"));
        assert_eq!(cdp_error(""), "the DevTools call failed");
        assert_eq!(cdp_error("not json"), "not json");
    }

    #[test]
    fn a_pixel_is_read_from_bgra_and_outside_the_buffer_is_none() {
        let p = Paint {
            width: 2,
            height: 1,
            bgra: Arc::new(vec![0xcc, 0x66, 0x33, 0xff, 1, 2, 3, 4]),
        };
        assert_eq!(p.rgba_at(0, 0), Some((0x33, 0x66, 0xcc, 0xff)));
        assert_eq!(p.rgba_at(1, 0), Some((3, 2, 1, 4)));
        assert_eq!(p.rgba_at(2, 0), None);
        assert_eq!(p.rgba_at(0, 1), None);
    }

    #[test]
    fn a_media_type_and_its_charset_go_to_cef_apart() {
        assert_eq!(
            split_mime("text/html; charset=utf-8"),
            ("text/html".into(), Some("utf-8".into()))
        );
        assert_eq!(split_mime("image/png"), ("image/png".into(), None));
        assert_eq!(
            split_mime("Text/Plain;Charset=\"UTF-8\""),
            ("text/plain".into(), Some("UTF-8".into()))
        );
    }

    #[test]
    fn a_premultiplied_pixel_comes_out_straight_and_a_still_is_a_png() {
        let p = Paint {
            width: 2,
            height: 1,
            bgra: Arc::new(vec![0, 0, 0x80, 0x80, 0x10, 0x20, 0x30, 0xff]),
        };
        assert_eq!(p.to_rgba(), vec![0xff, 0, 0, 0x80, 0x30, 0x20, 0x10, 0xff]);
        let png = p.png().unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert!(Paint::default().png().is_none());
    }

    #[test]
    fn an_open_select_list_is_laid_over_the_page_where_chromium_put_it() {
        let mut s = State {
            paint: Some(Paint {
                width: 3,
                height: 2,
                bgra: Arc::new(vec![0; 24]),
            }),
            ..Default::default()
        };
        s.popup = Popup {
            shown: true,
            x: 2,
            y: 1,
            paint: Some(Paint {
                width: 2,
                height: 2,
                bgra: Arc::new(vec![9; 16]),
            }),
        };
        let f = s.frame().unwrap();
        // Only (2, 1) of the popup falls inside the page; the rest is cut off.
        let painted: Vec<usize> = f
            .bgra
            .chunks(4)
            .enumerate()
            .filter(|(_, p)| p[0] == 9)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(painted, vec![5]);
        s.popup.shown = false;
        assert!(s.frame().unwrap().bgra.iter().all(|b| *b == 0));
    }

    #[test]
    fn devtools_events_become_new_documents_same_document_moves_and_binding_calls() {
        let mut s = State {
            armed: true,
            binding: Some("__flarePost".into()),
            url: "https://a.example/".into(),
            ..Default::default()
        };
        let main = page_event(
            &mut s,
            "Page.frameNavigated",
            &json!({"frame": {"id": "F1", "url": "https://a.example/", "urlFragment": "#x"}}),
        );
        assert_eq!(
            main,
            Some(ViewEvent::Url {
                url: "https://a.example/#x".into()
            })
        );
        // A child frame's navigation is not the page's address.
        let child = page_event(
            &mut s,
            "Page.frameNavigated",
            &json!({"frame": {"id": "F2", "parentId": "F1", "url": "https://b.example/"}}),
        );
        assert_eq!(child, None);
        let same = page_event(
            &mut s,
            "Page.navigatedWithinDocument",
            &json!({"frameId": "F1", "url": "https://a.example/p2"}),
        );
        assert_eq!(
            same,
            Some(ViewEvent::SameDocument {
                url: "https://a.example/p2".into()
            })
        );
        let other = page_event(
            &mut s,
            "Page.navigatedWithinDocument",
            &json!({"frameId": "F2", "url": "https://b.example/#y"}),
        );
        assert_eq!(other, None);
        let call = page_event(
            &mut s,
            "Runtime.bindingCalled",
            &json!({"name": "__flarePost", "payload": "{\"t\":1}"}),
        );
        assert_eq!(
            call,
            Some(ViewEvent::Binding {
                payload: "{\"t\":1}".into(),
                url: "https://a.example/".into()
            })
        );
        let stranger = page_event(
            &mut s,
            "Runtime.bindingCalled",
            &json!({"name": "other", "payload": "x"}),
        );
        assert_eq!(stranger, None);
        // Before the view is armed (its blank page), nothing is reported.
        s.armed = false;
        let blank = page_event(
            &mut s,
            "Page.frameNavigated",
            &json!({"frame": {"id": "F1", "url": "https://a.example/"}}),
        );
        assert_eq!(blank, None);
    }
}
