//! What the window asks of a web view and what a web view tells the window: the seam between
//! `flare` (Slint, panels, the channel) and the WebView2 glue ([`crate::host::WebHost`]). A test
//! world uses [`crate::fake::FakeWeb`] behind the same trait, so the panel logic is tested without a
//! browser.
//!
//! Everything here runs on the UI thread (WebView2 is single-threaded COM). Nothing blocks: a call
//! that needs the browser starts it and the answer comes back as a [`WebEvent`], posted to the
//! window's message queue (rule 34).

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use flare_surfaces::app::AppSpec;
use flare_surfaces::page_look::PageAsk;
pub use flare_surfaces::slot::{Slot, ViewKind};
use flare_surfaces::web::{PhysRect, site_of};
#[cfg(doc)]
use flare_surfaces::web::{permission_word, process_reason_word, process_word, web_error_name};

use crate::remote::{Computer, RemoteBrowser};

/// Where events go: the window's `UiMsg` queue. Called on the UI thread, from inside the message
/// loop's dispatch of a WebView2 callback, so it must only queue.
pub type Sink = Arc<dyn Fn(WebEvent) + Send + Sync>;

/// A key the page is about to get, as the accelerator hook sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPress {
    /// The Win32 virtual-key code.
    pub vk: u32,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// Down (a key up is never a chord).
    pub down: bool,
    /// An autorepeat of a key already held (it is not a new press).
    pub repeat: bool,
}

/// Decides, at once, whether the app takes this key from the page (the chord table, the second
/// Escape). The hook cannot wait: WebView2 needs the answer before it returns.
pub type KeyFilter = Rc<dyn Fn(&KeyPress) -> bool>;

/// A move through the page's history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Back,
    Forward,
    Reload,
    Stop,
}

/// What a web view reports.
#[derive(Clone, PartialEq, Eq)]
pub enum WebEvent {
    /// Something finished in the background (the environment or a controller): ask the backend to
    /// `pump`.
    Pump,
    /// The runtime question was answered on a worker (the version, or why not): hand it to
    /// `runtime_checked`.
    Runtime(Result<String, String>),
    /// The tab's controller exists.
    Ready {
        tab: String,
    },
    /// The tab's web view cannot be made. `missing_runtime`: the Edge WebView2 Runtime is not
    /// installed (the panel shows the download link).
    Failed {
        tab: String,
        why: String,
        missing_runtime: bool,
    },
    /// A navigation began (allowed ones only). `nav` is the browser's number for it; a redirect has its own.
    Loading {
        tab: String,
        url: String,
        nav: u64,
    },
    /// A navigation ended; `nav` is the number `Loading` gave it.
    Loaded {
        tab: String,
        url: String,
        ok: bool,
        status: String,
        nav: u64,
    },
    /// The address changed (history, a script, a redirect).
    Url {
        tab: String,
        url: String,
    },
    /// The address changed inside the same document (a `#fragment`, `history.pushState`): the
    /// browser raises no navigation for it.
    SameDocument {
        tab: String,
        url: String,
    },
    /// A download is waiting for a yes: nothing is saved until `answer_download`. `file` is the name
    /// the browser proposes, `host` where it comes from.
    Download {
        tab: String,
        id: u64,
        file: String,
        host: String,
    },
    Title {
        tab: String,
        title: String,
    },
    History {
        tab: String,
        can_back: bool,
        can_forward: bool,
    },
    /// A navigation to an address that may not open here was cancelled.
    Refused {
        tab: String,
        url: String,
    },
    /// The page (or a pop-up over it) went to a link to an app (`bankid:`, `mailto:`): the browser was stopped, and the
    /// window may ask the person whether Flare opens it (rule 252). `uri` is the link as the page gave it, `scheme` its
    /// scheme in lower case (`flare_surfaces::web::external_scheme`), `site` the asking page's site ([`site_of`]).
    AppLink {
        tab: String,
        uri: String,
        scheme: String,
        site: String,
    },
    /// The page (or a pop-up over it) asked something with a dialog (`alert`, `confirm`, `prompt`, the leave-page
    /// question). The browser holds the page until [`WebBackend::answer_dialog`] (its own dialog is never shown, and
    /// nothing waits for the answer on the UI thread). `message` is the page's text, `default` a prompt's text, `site`
    /// the asking page's site.
    Dialog {
        tab: String,
        id: u64,
        kind: DialogKind,
        message: String,
        default: String,
        site: String,
    },
    /// A held dialog is over without an answer (its page, pop-up or view went).
    DialogGone {
        tab: String,
        id: u64,
    },
    /// The page (or a pop-up over it, `popup`) asked for a window of the browser's own that Flare kept from it: a
    /// client certificate (the page goes on with none), a file picker or the print preview (rule 1781). Nothing is
    /// held; the window tells the agent or the person, and prints for the person on screen (`WebBackend::show_print`).
    Withheld {
        tab: String,
        kind: DialogKind,
        site: String,
        popup: Option<u64>,
    },
    /// A still of the page (PNG), or None when it could not be taken. `token` is the caller's.
    Still {
        tab: String,
        token: u64,
        png: Option<Vec<u8>>,
    },
    /// The page had a key the app took (a chord, or the second Escape).
    Key {
        tab: String,
        key: KeyPress,
    },
    /// The page took or lost the keyboard.
    Focus {
        tab: String,
        has: bool,
    },
    /// The page put an element in full screen (a video's full-screen button, `requestFullscreen`), or left it
    /// (Escape, `exitFullscreen`). The host is to make the page cover the window while `on` holds.
    FullScreen {
        tab: String,
        on: bool,
    },
    /// macOS: the web panel's status text (a link's address under the pointer), empty when it went. WebView2 draws
    /// its own status bar.
    Status {
        tab: String,
        text: String,
    },
    /// macOS: a find in the tab's page ([`WebBackend::find`]) counted `count` matches, the `active` one selected.
    Found {
        tab: String,
        count: u32,
        active: u32,
    },
    /// The browser process of the tab ended or the controller was closed under us.
    Gone {
        tab: String,
        why: String,
    },
    /// A script the e2e started answered (JSON text, or an error).
    Script {
        id: u64,
        result: Result<String, String>,
    },
    /// A DevTools Protocol call answered: the result's JSON, or why not. `id` is the caller's.
    Cdp {
        tab: String,
        id: u64,
        result: Result<String, String>,
    },
    /// A mod's page sent a message over its bridge (`window.flare`). `json` is the text the page posted, from
    /// the mod's own address only; it is untrusted until `flare_mods::bridge::parse_page_message` has read it.
    ModMessage {
        tab: String,
        /// The host of the view that received it (the mod's own, which names the mod): a message that arrives
        /// after the tab moved on to another mod's page is told apart by it.
        host: String,
        json: String,
    },
    /// The chat's page sent a message: the text it posted, from its own address only and at most
    /// [`flare_surfaces::chatview::MESSAGE_MAX`] bytes. Untrusted until the chat has read it.
    ChatMessage {
        json: String,
    },
    /// The pop-ups over the tab's page changed (rule 249): the site of each, the one on top last (empty: none is
    /// open). Sites only ([`site_of`]), never an address or a title: the panel's strip names the top one.
    Popups {
        tab: String,
        sites: Vec<String>,
    },
    /// Something the diagnostics log keeps about a page or the browser (rule 247): sites and fixed words only,
    /// sanitised here in `flare-web`, so no address leaves it for the log.
    Note {
        tab: String,
        note: WebNote,
    },
    /// An event of a view that is not a tab's panel (a plugin's bar or background page): the event as a panel
    /// would say it (its `tab` is the slot's owner), with the slot it came from. A panel's events are never
    /// wrapped, so everything that knew only panels reads them as before. See [`addressed`].
    View {
        slot: Slot,
        event: Box<WebEvent>,
    },
}

/// What a page's dialog asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    /// `alert`: OK only.
    Alert,
    /// `confirm`: OK or Cancel.
    Confirm,
    /// `prompt`: a line of text, OK or Cancel.
    Prompt,
    /// The leave-page question (`beforeunload`): Leave or Stay.
    Leave,
    /// The site's sign-in (HTTP basic or NTLM authentication): held, answered with a user name and password
    /// (`WebBackend::answer_sign_in`) or cancelled. The browser's own sign-in window is never shown.
    SignIn,
    /// The Save As window (Control+S, the menu's Save as): held, let through only for the person's page on screen.
    SaveAs,
    /// A client certificate the site asked for: never held, the page goes on with none (`WebEvent::Withheld`).
    Certificate,
    /// A file picker (`<input type=file>`, `showOpenFilePicker`): kept from the page unless the person's page is on
    /// screen (`WebBackend::allow_native_ui`).
    File,
    /// The print preview (`window.print()`): kept from the page; Flare shows it for the person's page on screen.
    Print,
    /// The browser's "choose what to share" window (`getDisplayMedia`): refused unless the person's page is on screen.
    Share,
}

impl DialogKind {
    /// The page's word for it (what an agent is told).
    pub fn word(self) -> &'static str {
        match self {
            DialogKind::Alert => "alert",
            DialogKind::Confirm => "confirm",
            DialogKind::Prompt => "prompt",
            DialogKind::Leave => "leave-page",
            DialogKind::SignIn => "sign-in",
            DialogKind::SaveAs => "save-as",
            DialogKind::Certificate => "client-certificate",
            DialogKind::File => "file",
            DialogKind::Print => "print",
            DialogKind::Share => "screen-share",
        }
    }

    /// A script dialog (`alert`, `confirm`, `prompt`, the leave question): the agent answers it with a key.
    pub fn is_script(self) -> bool {
        matches!(
            self,
            DialogKind::Alert | DialogKind::Confirm | DialogKind::Prompt | DialogKind::Leave
        )
    }
}

/// The event of the view in `slot`: as it is for a tab's panel, wrapped in `WebEvent::View` for any other slot.
pub fn addressed(slot: &Slot, event: WebEvent) -> WebEvent {
    if slot.is_panel() {
        event
    } else {
        WebEvent::View {
            slot: slot.clone(),
            event: Box::new(event),
        }
    }
}

/// What [`WebEvent::Gone`] says when the browser process of the tab's view ended: every page of that browser went
/// with it, and the window may open the page again in a new one ([`browser_ended`]).
pub const BROWSER_ENDED: &str = "the browser's process ended";

/// What [`WebEvent::Gone`] says when only the page's own process ended.
pub const PAGE_ENDED: &str = "the page's process ended";

/// Is this `Gone` the whole browser's (not only the page's)? The hosts say [`BROWSER_ENDED`] for it and nothing else.
pub fn browser_ended(why: &str) -> bool {
    why == BROWSER_ENDED
}

/// One view's life: true from the moment its handlers are set until the view is closed or replaced. Every handler of
/// the view sends through a [`ViewSink`] that holds it, so an event the browser still delivers for a view that is gone
/// (a late `Loaded`, a late process failure) never reaches the slot's next view (rule 1787).
#[derive(Clone, Debug)]
pub struct ViewLife(Arc<AtomicU8>);

const ENDED: u8 = 0;
const ALIVE: u8 = 1;
const RESTING: u8 = 2;

impl Default for ViewLife {
    fn default() -> Self {
        Self(Arc::new(AtomicU8::new(ALIVE)))
    }
}

impl ViewLife {
    pub fn new() -> Self {
        Self::default()
    }

    /// The view is closed or replaced: nothing it says from now on is heard.
    pub fn end(&self) {
        self.0.store(ENDED, Ordering::Release);
    }

    /// The view waits behind another one of its slot (a linked computer's page behind a public one): nothing it says is
    /// heard until [`ViewLife::wake`].
    pub fn rest(&self) {
        self.turn(ALIVE, RESTING);
    }

    /// A resting view is the slot's again. An ended one stays ended.
    pub fn wake(&self) {
        self.turn(RESTING, ALIVE);
    }

    fn turn(&self, from: u8, to: u8) {
        let _ = self
            .0
            .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire);
    }

    pub fn alive(&self) -> bool {
        self.0.load(Ordering::Acquire) == ALIVE
    }

    pub fn resting(&self) -> bool {
        self.0.load(Ordering::Acquire) == RESTING
    }
}

/// Where one view's events go: the window's sink, every event addressed by the view's slot. One made
/// [`ViewSink::of_view`] is tied to the view's life and goes quiet when the view ends.
#[derive(Clone)]
pub struct ViewSink {
    sink: Sink,
    slot: Slot,
    life: Option<ViewLife>,
}

impl ViewSink {
    /// A sink for the slot, whatever view it has (the host's own words: a view that could not be made, the pop-ups).
    pub fn new(sink: &Sink, slot: &Slot) -> Self {
        Self {
            sink: Arc::clone(sink),
            slot: slot.clone(),
            life: None,
        }
    }

    /// A sink for one view of the slot: quiet once `life` has ended.
    pub fn of_view(sink: &Sink, slot: &Slot, life: &ViewLife) -> Self {
        Self {
            life: Some(life.clone()),
            ..Self::new(sink, slot)
        }
    }

    /// The view this sink speaks for is still the slot's (always true for a sink tied to no view).
    pub fn alive(&self) -> bool {
        self.life.as_ref().is_none_or(ViewLife::alive)
    }

    /// The view this sink speaks for waits behind another one of its slot.
    pub fn resting(&self) -> bool {
        self.life.as_ref().is_some_and(ViewLife::resting)
    }

    /// Sends the event `make` builds from the view's owner (the event's `tab`). Nothing is sent for a view that ended.
    pub fn send(&self, make: impl FnOnce(String) -> WebEvent) {
        if !self.alive() {
            return;
        }
        (self.sink)(addressed(&self.slot, make(self.slot.owner.clone())));
    }
}

/// What a [`WebNote`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    /// A page asked for a window of its own; the detail says where it went (`panel`, `popup`) or why it opened
    /// nothing (`refused`, `blocked`, `limit`: [`flare_surfaces::web::PopupRefusal::word`]).
    Popup,
    /// A navigation the view's rules cancelled before it began.
    NavRefused,
    /// A navigation ended with no page; the detail is the error's name ([`web_error_name`]).
    LoadFailed,
    /// A browser process failed; the detail is the process ([`process_word`]), with its reason and exit code when
    /// the browser says them.
    Process,
    /// The page called `window.close()`, which does nothing here.
    CloseIgnored,
    /// The page asked for a permission and it was denied; the detail is the permission ([`permission_word`]).
    Permission,
    /// The server's certificate was refused (logged only; the browser's own handling is unchanged); the detail is
    /// the error's name.
    Cert,
    /// A navigation began: one step of the chain of sites a page went through (verbose only).
    Nav,
    /// A browser of the host was made, kept, used again, let go, waited for or timed out (rule 1790): the detail is the
    /// step ([`WebNote::engine`]), the site the browser's kind, and the time it took when that is known. Not a page's.
    Engine,
}

/// One diagnostics note of a view. Its sites are made by [`site_of`] inside [`WebNote::new`], so a note can never
/// carry an address, a path, a query or a page's text, and every other field is a fixed word, a bool or a number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebNote {
    kind: NoteKind,
    site: String,
    from: String,
    detail: &'static str,
    user: Option<bool>,
    reason: Option<&'static str>,
    exit: Option<i32>,
    /// The HTTP status of a load that failed (0 when there was no answer).
    http: Option<i32>,
    /// The browser's own words for a failed process (its description), cut to letters, digits and a few signs.
    what: Option<String>,
    /// How long a browser step took, in milliseconds.
    ms: Option<u64>,
}

impl WebNote {
    /// A note about the address `url`, reached from the page at `from`. Only the two sites are kept; an empty
    /// address (no page yet, or the browser did not say) keeps an empty site.
    pub fn new(kind: NoteKind, url: &str, from: &str) -> Self {
        let site = |u: &str| {
            if u.is_empty() {
                String::new()
            } else {
                site_of(u)
            }
        };
        Self {
            kind,
            site: site(url),
            from: site(from),
            detail: "",
            user: None,
            reason: None,
            exit: None,
            http: None,
            what: None,
            ms: None,
        }
    }

    /// A note about a browser of the host (not a page): `step` is a fixed word (`create`, `ready`, `reuse`, `keep`,
    /// `drop`, `wait`, `ended`, `timeout`), `kind` the browser's kind (`web`, `app`, `plugin` ...), `ms` how long the
    /// step took. No address is in it.
    pub fn engine(step: &'static str, kind: &'static str, ms: Option<u64>) -> Self {
        Self {
            kind: NoteKind::Engine,
            site: kind.to_string(),
            from: String::new(),
            detail: step,
            user: None,
            reason: None,
            exit: None,
            http: None,
            what: None,
            ms,
        }
    }

    /// The HTTP status of the load.
    pub fn http(mut self, status: i32) -> Self {
        self.http = Some(status);
        self
    }

    /// The browser's description of a failed process. It names a process (`Utility: Network Service`): words with a
    /// slash, a backslash or an `@` (a path, an address, a login) are not kept at all, and of the rest only letters,
    /// digits, spaces and `: . _ -` are, 48 at most.
    pub fn described(mut self, what: &str) -> Self {
        if what.contains(['/', '\\', '@']) {
            return self;
        }
        let kept: String = what
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | ':' | '.' | '_' | '-'))
            .take(48)
            .collect();
        let kept = kept.trim().to_string();
        if !kept.is_empty() && !kept.contains("..") && !kept.contains("://") {
            self.what = Some(kept);
        }
        self
    }

    pub fn http_status(&self) -> Option<i32> {
        self.http
    }

    pub fn described_as(&self) -> Option<&str> {
        self.what.as_deref()
    }

    pub fn ms(&self) -> Option<u64> {
        self.ms
    }

    /// The note's fixed word (an error's or a permission's name, where a pop-up went).
    pub fn detail(mut self, word: &'static str) -> Self {
        self.detail = word;
        self
    }

    /// Whether the person's own click or key started it.
    pub fn user(mut self, user: bool) -> Self {
        self.user = Some(user);
        self
    }

    /// A failed process's reason ([`process_reason_word`]) and exit code.
    pub fn failure(mut self, reason: &'static str, exit: i32) -> Self {
        self.reason = Some(reason);
        self.exit = Some(exit);
        self
    }

    pub fn kind(&self) -> NoteKind {
        self.kind
    }

    pub fn site(&self) -> &str {
        &self.site
    }

    pub fn from(&self) -> &str {
        &self.from
    }

    pub fn word(&self) -> &'static str {
        self.detail
    }

    pub fn by_user(&self) -> Option<bool> {
        self.user
    }

    pub fn reason(&self) -> Option<&'static str> {
        self.reason
    }

    pub fn exit(&self) -> Option<i32> {
        self.exit
    }
}

impl WebEvent {
    /// The variant's name: what a log or a `Debug` prints (never an address or a title).
    pub fn kind(&self) -> &'static str {
        match self {
            WebEvent::Pump => "Pump",
            WebEvent::Runtime(_) => "Runtime",
            WebEvent::Ready { .. } => "Ready",
            WebEvent::Failed { .. } => "Failed",
            WebEvent::Loading { .. } => "Loading",
            WebEvent::Loaded { .. } => "Loaded",
            WebEvent::Url { .. } => "Url",
            WebEvent::SameDocument { .. } => "SameDocument",
            WebEvent::Download { .. } => "Download",
            WebEvent::Title { .. } => "Title",
            WebEvent::History { .. } => "History",
            WebEvent::Refused { .. } => "Refused",
            WebEvent::AppLink { .. } => "AppLink",
            WebEvent::Dialog { .. } => "Dialog",
            WebEvent::DialogGone { .. } => "DialogGone",
            WebEvent::Withheld { .. } => "Withheld",
            WebEvent::Still { .. } => "Still",
            WebEvent::Key { .. } => "Key",
            WebEvent::Focus { .. } => "Focus",
            WebEvent::FullScreen { .. } => "FullScreen",
            WebEvent::Status { .. } => "Status",
            WebEvent::Found { .. } => "Found",
            WebEvent::Gone { .. } => "Gone",
            WebEvent::Script { .. } => "Script",
            WebEvent::Cdp { .. } => "Cdp",
            WebEvent::ModMessage { .. } => "ModMessage",
            WebEvent::ChatMessage { .. } => "ChatMessage",
            WebEvent::Popups { .. } => "Popups",
            WebEvent::Note { .. } => "Note",
            WebEvent::View { .. } => "View",
        }
    }
}

impl std::fmt::Debug for WebEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WebEvent::{}", self.kind())
    }
}

/// What the e2e reads back of a live controller: the facts the browser itself holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ControllerProbe {
    /// `Controller.Bounds` in the parent's client pixels.
    pub bounds: PhysRect,
    pub visible: bool,
    /// The parent's child windows that belong to a web view: class name and rectangle, in the
    /// parent's client pixels.
    pub child_windows: Vec<(String, PhysRect)>,
    pub url: String,
    pub title: String,
    pub browser_pid: u32,
    /// The browser profile the view runs in (empty for the web panel's own default profile).
    pub profile: String,
    /// The profile keeps nothing on disk (a mini-app's).
    pub private: bool,
    /// The browser offers to save passwords and fills them in, and fills in forms (the web panel only).
    pub autofill: bool,
    /// The page makes no sound now (a linked computer's page while it is hidden).
    pub muted: bool,
    /// The pop-ups over the page (a tab's web panel only), the one on top last.
    pub popups: Vec<PopupProbe>,
}

/// What the e2e reads back of a pop-up's controller.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PopupProbe {
    pub bounds: PhysRect,
    pub visible: bool,
    pub url: String,
    /// The pop-up offers to save passwords and fills in forms, as the panel does.
    pub autofill: bool,
}

/// A view's latest picture, for a backend that draws its pages off screen (macOS: CEF's windowless rendering): BGRA,
/// premultiplied, `width * height` device pixels, and a number that changes with every new picture. The window
/// shows it where the page sits (on Windows the page is a child window and there is no picture).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<Vec<u8>>,
    pub serial: u64,
}

/// The modifier keys held with a pointer or key event the window forwards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Cmd on a Mac.
    pub cmd: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    Left,
    Middle,
    Right,
}

/// What the pointer did over a view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerAct {
    Move,
    /// It left the view.
    Leave,
    /// A button went down; the click count (2 for a double click).
    Down(PointerButton, u8),
    Up(PointerButton, u8),
    /// A wheel or trackpad scroll, in device pixels (positive `dy` scrolls the content down, as a wheel turned
    /// toward the person does).
    Wheel {
        dx: f32,
        dy: f32,
    },
}

/// A pointer event the window forwards to an off-screen view: where, in device pixels from the view's top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer {
    pub x: f32,
    pub y: f32,
    pub act: PointerAct,
    pub mods: Mods,
}

/// A key the window forwards to an off-screen view that has the keyboard.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyInput {
    pub down: bool,
    pub repeat: bool,
    /// The Win32 virtual-key code (Chromium's `keyCode`, and what the key filter reads).
    pub vk: u32,
    /// The macOS key code (`kVK_*`), 0 when unknown.
    pub mac_code: u16,
    /// What the key types (empty for a key that types nothing).
    pub text: String,
    pub mods: Mods,
}

/// The input method's text, forwarded to the view that has the keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeInput {
    /// Text being composed, the caret at `cursor` (UTF-16 units).
    Preedit {
        text: String,
        cursor: u32,
    },
    /// The composed text is chosen.
    Commit(String),
    Cancel,
}

/// One web view per slot: the panel of each tab with an open web panel and, for plugins, a bar beside a tab or
/// a background page (see [`Slot`]; only panels are made by the app so far). The methods that take a tab act on
/// its panel.
pub trait WebBackend {
    /// Makes the tab's view (asynchronously, the first time also the browser environment) and
    /// opens `url` in it at `bounds`. A view the tab already has is only moved and sent to `url`.
    fn open(&mut self, tab: &str, url: &str, bounds: PhysRect, visible: bool);
    /// Makes the tab's view for a mini-app (Surfaces stage 5): a view of the apps' own private profile,
    /// with the app's folder served on its host name, a navigation that may not leave the app's page, no
    /// window of its own for the page and, unless `app.allow_network`, no request that is not the app's
    /// own. A view the tab already has (of anything else) is closed first.
    fn open_app(&mut self, tab: &str, app: AppSpec, bounds: PhysRect, visible: bool) {
        self.open_view(&Slot::panel(tab), app, bounds, visible);
    }
    /// Makes the view of `slot` for a page with walls (`open_app` is this for a tab's panel). A bar or a
    /// background slot takes only a mod's or plugin's page (`app.module`); anything else is answered `Failed`
    /// and no view is made. Every mod's and plugin's view is sealed as its kind says
    /// ([`crate::seal::plugin_seal`]). A view the slot already has (of anything else) is closed first.
    fn open_view(&mut self, slot: &Slot, app: AppSpec, bounds: PhysRect, visible: bool);
    /// Makes the tab's view in the browsers of one linked computer (the web panel of a remote tab), never in the
    /// person's own. Every page of the view stays in them: one that goes from the computer's own pages to a public site
    /// or back is opened in the other of the two ([`crate::remote`]), which says `Ready` again. A view the tab already
    /// has of anything else is closed first. A host that cannot do this answers `Failed`.
    fn open_remote(
        &mut self,
        tab: &str,
        remote: &RemoteBrowser,
        url: &str,
        bounds: PhysRect,
        visible: bool,
    );
    /// The linked computer whose browser the tab's page really runs in, as the host knows it (None: the person's own,
    /// a mini-app's or a plugin's, or no page). Ask it before an action of that computer's agent.
    fn computer_of(&self, _tab: &str) -> Option<Computer> {
        None
    }
    /// Makes the window's chat view ([`Slot::chat`]) with `doc` as its document, or gives the view it has a new place.
    /// The page is on a browser and a private profile of its own, with no network and the walls of
    /// [`crate::seal::chat_seal`]. False: this backend cannot show one (nothing is made and nothing is said).
    fn open_chat(&mut self, _doc: Arc<str>, _bounds: PhysRect, _visible: bool) -> bool {
        false
    }
    /// Gives the page in `slot` the keyboard: the chat, or a tab's panel as `focus` does. A bar or a background page
    /// never takes it.
    fn focus_view(&mut self, slot: &Slot) {
        if slot.is_panel() {
            self.focus(&slot.owner);
        }
    }
    /// Takes a still of the page in `slot`, as `capture_still` of a tab's panel: the chat's answer is a
    /// `WebEvent::Still` of its slot. Nothing is said for a kind this backend takes none of.
    fn capture_view(&mut self, slot: &Slot, token: u64) {
        if slot.is_panel() {
            self.capture_still(&slot.owner, token);
        }
    }
    /// Where the hook asks whether the app takes a key from the chat's page: not the panel's filter, which gives the
    /// keys back at the second Escape.
    fn set_chat_key_filter(&mut self, _filter: KeyFilter) {}
    fn navigate(&mut self, tab: &str, url: &str);
    fn go(&mut self, tab: &str, nav: Nav);
    fn set_bounds(&mut self, tab: &str, bounds: PhysRect) {
        self.set_view_bounds(&Slot::panel(tab), bounds);
    }
    fn set_visible(&mut self, tab: &str, visible: bool) {
        self.set_view_visible(&Slot::panel(tab), visible);
    }
    fn set_view_bounds(&mut self, slot: &Slot, bounds: PhysRect);
    fn set_view_visible(&mut self, slot: &Slot, visible: bool);
    /// Lays the plain web page of the tab's panel out at a size of its own and asks it for a colour scheme
    /// ([`flare_surfaces::page_look`]); the default asks for nothing and the browser is told nothing. `set_bounds`
    /// then gives the rectangle the page's picture fills. Call it after `open`, also when the view was made again: a
    /// view keeps it until it closes, over every navigation, and a tab with no view, a mini-app's or a plugin's page
    /// takes none. A pop-up over the page is never sized.
    fn set_page(&mut self, _tab: &str, _ask: PageAsk) {}
    /// The window the pages sit in moved (or changed monitor or size): the browser must be told, or the
    /// popups it draws (a select's list, the IME's candidates, its menus) keep the old screen position.
    fn parent_moved(&mut self) {}
    /// Takes a still of the page; answered by `WebEvent::Still` with the same token.
    fn capture_still(&mut self, tab: &str, token: u64);
    /// Gives the page the keyboard.
    fn focus(&mut self, tab: &str);
    /// Closes and frees the tab's view. The browser environment goes with the last one.
    fn close(&mut self, tab: &str) {
        self.close_view(&Slot::panel(tab));
    }
    /// Closes and frees the view of `slot`, as `close` does a tab's (its pop-ups go with it).
    fn close_view(&mut self, slot: &Slot);
    /// Closes the pop-up on top of the tab's page (the strip's Close button): the next one down, or the page that
    /// opened it, shows again. Answered by `WebEvent::Popups`. Nothing happens when none is open.
    fn close_popup(&mut self, tab: &str);
    /// Closes every view and lets the browser environment go, now (the window is ending). Nothing is
    /// reported after it. Downloads still waiting for a yes are cancelled.
    fn close_all(&mut self);
    /// The yes or no a `WebEvent::Download` asked for. Unknown ids are ignored.
    fn answer_download(&mut self, id: u64, save: bool);
    /// The answer to a `WebEvent::Dialog`: `accept` is OK (or Leave), false Cancel (or Stay); `text` is a prompt's
    /// answer. The page goes on at once; unknown ids are ignored. Never waits on the page.
    fn answer_dialog(&mut self, _id: u64, _accept: bool, _text: &str) {}
    /// The person's answer to a held `DialogKind::SignIn`: the page goes on signed in with these (both empty is a
    /// cancel). The password is never logged or kept.
    fn answer_sign_in(&mut self, id: u64, _user: &str, _password: &str) {
        self.answer_dialog(id, false, "");
    }
    /// Whether the panel of `tab` (and its pop-ups) may show the browser's own file picker: only while the person's
    /// page is on screen. Off for every view at first (rule 1781).
    fn allow_native_ui(&mut self, _tab: &str, _on: bool) {}
    /// Shows the browser's print preview for the panel of `tab` (or its pop-up `popup`): the person's page on screen
    /// asked to print (`WebEvent::Withheld` with `DialogKind::Print`).
    fn show_print(&mut self, _tab: &str, _popup: Option<u64>) {}
    /// Takes in what finished in the background (answers `WebEvent::Pump`).
    fn pump(&mut self);
    /// The runtime check the first open asked for has answered (`WebEvent::Runtime`).
    fn runtime_checked(&mut self, result: Result<String, String>);
    /// How many controllers exist, including ones still being made.
    fn controllers(&self) -> usize;
    /// Where the hook asks whether the app takes a key.
    fn set_key_filter(&mut self, filter: KeyFilter);
    /// Calls a DevTools Protocol method of the tab's page (no debugging port is opened: the call goes
    /// through the controller). `params` is a JSON object; the answer is a `WebEvent::Cdp` with the
    /// caller's `id`, posted from the browser's completion and never waited for (rule 34). A tab with
    /// no view answers at once with an error.
    fn cdp(&mut self, tab: &str, id: u64, method: &str, params: &str);
    /// Posts a message to a mod's page (its bridge's `message` event). Does nothing for a view that is not a
    /// mod's or has no page yet.
    fn post_message(&mut self, tab: &str, json: &str) {
        self.post_to_view(&Slot::panel(tab), json);
    }
    /// Posts a message to the mod's or plugin's page in `slot`, as `post_message` does to a tab's, or to the chat's.
    fn post_to_view(&mut self, slot: &Slot, json: &str);
    /// The e2e only: sets the browser's own zoom of the tab's page (what Ctrl+wheel in the panel does).
    fn set_zoom(&mut self, tab: &str, factor: f64);
    /// Runs a script in the page; answered by `WebEvent::Script`. Flare's own scripts only, never text from a caller:
    /// the e2e, a plugin's approved fill, and reading the selection for the quiet context. It counts as a click of the
    /// person, save in a linked computer's page, which answers nothing when it goes away meanwhile.
    fn run_script(&mut self, tab: &str, id: u64, js: &str);
    /// The e2e only: the controller's own numbers.
    fn probe(&self, tab: &str) -> Option<ControllerProbe> {
        self.probe_view(&Slot::panel(tab))
    }
    fn probe_view(&self, slot: &Slot) -> Option<ControllerProbe>;
    /// The view's latest picture when the backend draws off screen (macOS); None on Windows, where the page is a
    /// window of its own.
    fn frame(&self, _slot: &Slot) -> Option<ViewFrame> {
        None
    }
    /// The pointer over an off-screen view (macOS). Windows' page window takes the pointer itself.
    fn pointer(&mut self, _slot: &Slot, _p: Pointer) {}
    /// A key for an off-screen view that has the keyboard (macOS). The key filter decides first, as the
    /// accelerator hook does on Windows.
    fn key(&mut self, _slot: &Slot, _k: KeyInput) {}
    /// The input method's text for an off-screen view (macOS).
    fn ime(&mut self, _slot: &Slot, _i: ImeInput) {}
    /// The window's device scale (macOS: an off-screen view is laid out in CSS pixels at it).
    fn set_scale(&mut self, _scale: f64) {}
    /// The window takes the keyboard back from the tab's page (macOS; on Windows focusing the window does it).
    fn blur(&mut self, _tab: &str) {}
    /// macOS: finds `text` in the tab's page, the next (`forward`) or the one before; `again` steps through the
    /// same search. Answered by `WebEvent::Found`. WebView2 has its own find bar.
    fn find(&mut self, _tab: &str, _text: &str, _forward: bool, _again: bool) {}
    /// macOS: ends the tab's find (the matches are no longer marked).
    fn stop_find(&mut self, _tab: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Call, FakeWeb};
    use std::sync::Mutex;

    fn collecting() -> (Sink, Arc<Mutex<Vec<WebEvent>>>) {
        let seen: Arc<Mutex<Vec<WebEvent>>> = Arc::default();
        let keep = Arc::clone(&seen);
        (Arc::new(move |e| keep.lock().unwrap().push(e)), seen)
    }

    #[test]
    fn an_event_prints_its_kind_and_never_its_data() {
        let e = WebEvent::Loaded {
            tab: "t1".into(),
            url: "https://private.example/?token=abc".into(),
            ok: true,
            status: "0".into(),
            nav: 3,
        };
        assert_eq!(format!("{e:?}"), "WebEvent::Loaded");
        let t = WebEvent::Title {
            tab: "t1".into(),
            title: "My bank".into(),
        };
        assert_eq!(format!("{t:?}"), "WebEvent::Title");
        let s = WebEvent::Still {
            tab: "t1".into(),
            token: 1,
            png: Some(vec![0; 10]),
        };
        assert_eq!(format!("{s:?}"), "WebEvent::Still");
        let r = WebEvent::Runtime(Err("no".into()));
        assert_eq!(format!("{r:?}"), "WebEvent::Runtime");
        let n = WebEvent::Note {
            tab: "t1".into(),
            note: WebNote::new(
                NoteKind::Popup,
                "https://bank.example/login?token=abc",
                "https://shop.example/pay",
            ),
        };
        assert_eq!(format!("{n:?}"), "WebEvent::Note");
        assert_eq!(n.kind(), "Note");
        let a = WebEvent::AppLink {
            tab: "t1".into(),
            uri: "bankid:///?autostarttoken=secret".into(),
            scheme: "bankid".into(),
            site: "bank.example".into(),
        };
        assert_eq!(format!("{a:?}"), "WebEvent::AppLink");
    }

    #[test]
    fn a_note_keeps_the_sites_and_never_the_addresses() {
        let n = WebNote::new(
            NoteKind::LoadFailed,
            "https://alice:pw@Bank.Example:444/acct/42?token=abc#x",
            "https://shop.example/cart?item=7",
        )
        .detail("cert-expired")
        .user(true);
        assert_eq!(n.site(), "bank.example");
        assert_eq!(n.from(), "shop.example");
        assert_eq!(n.word(), "cert-expired");
        assert_eq!(n.by_user(), Some(true));
        let all = format!("{n:?}");
        for secret in ["token", "abc", "acct", "alice", "pw", "cart", "item", "444"] {
            assert!(!all.contains(secret), "{secret} in {all}");
        }
        // No page before it: no `from`. Text that is not an address is never kept as it was.
        let first = WebNote::new(NoteKind::Nav, "my secret words", "");
        assert_eq!(first.site(), "unparsed");
        assert_eq!(first.from(), "");
        let p = WebNote::new(NoteKind::Process, "about:blank", "").failure("crashed", -1);
        assert_eq!((p.reason(), p.exit()), (Some("crashed"), Some(-1)));
    }

    #[test]
    fn the_fake_keeps_one_view_per_tab_and_frees_it_on_close() {
        let (sink, seen) = collecting();
        let mut f = FakeWeb::new(sink);
        let r = PhysRect {
            x: 1,
            y: 2,
            w: 30,
            h: 40,
        };
        f.open("a", "https://a.example/", r, false);
        f.open("b", "https://b.example/", r, true);
        assert_eq!(f.controllers(), 2);
        f.set_bounds("a", PhysRect { w: 99, ..r });
        f.set_visible("a", true);
        let p = f.probe("a").unwrap();
        assert_eq!((p.bounds.w, p.visible), (99, true));
        f.close("a");
        assert_eq!(f.controllers(), 1);
        assert!(f.probe("a").is_none());
        assert_eq!(
            seen.lock()
                .unwrap()
                .iter()
                .map(WebEvent::kind)
                .collect::<Vec<_>>(),
            ["Ready", "Ready"]
        );
        assert!(f.calls().contains(&Call::Close("a".into())));
    }

    #[test]
    fn an_app_view_and_a_page_view_replace_each_other() {
        use flare_surfaces::app::{AppSpec, PROFILE_NAME, app_host, app_url};
        let (sink, _seen) = collecting();
        let mut f = FakeWeb::new(sink);
        let r = PhysRect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
        };
        let app = |n| AppSpec {
            host: app_host(n),
            folder: "C:\\apps".into(),
            url: app_url(&app_host(n)),
            allow_network: false,
            module: None,
            source: None,
        };
        f.open("a", "https://a.example/", r, true);
        assert!(!f.probe("a").unwrap().private);
        f.open_app("a", app(1), r, true);
        let p = f.probe("a").unwrap();
        assert!(
            p.private && p.profile == PROFILE_NAME,
            "its own private profile"
        );
        assert_eq!(f.controllers(), 1);
        // The same app again only moves; another app swaps the view; a page swaps it back.
        f.open_app("a", app(1), r, true);
        f.open_app("a", app(2), r, true);
        f.open("a", "https://a.example/", r, true);
        assert!(!f.probe("a").unwrap().private);
        let closes = f
            .calls()
            .iter()
            .filter(|c| matches!(c, Call::Close(_)))
            .count();
        assert_eq!(closes, 3, "{:?}", f.calls());
        assert_eq!(f.controllers(), 1);
    }

    /// A page's size and colours belong to its view: the same page opened again keeps them, a mini-app and a plugin
    /// never get them, and a page made anew starts with none until it is asked.
    #[test]
    fn a_pages_size_stays_with_its_view_and_an_app_never_takes_one() {
        use flare_surfaces::page_look::{PageLook, PageSize, Scheme, ask, place};
        let (sink, _seen) = collecting();
        let mut f = FakeWeb::new(sink);
        let r = PhysRect {
            x: 0,
            y: 0,
            w: 400,
            h: 400,
        };
        let look = PageLook {
            size: PageSize::Phone,
            scheme: Scheme::Dark,
            ..PageLook::default()
        };
        let phone = ask(look, place(look, r, 1.0).1);
        let slot = Slot::panel("a");
        let page = |f: &FakeWeb| f.view(&slot).map(|v| v.page);
        f.set_page("a", phone);
        assert_eq!(page(&f), None, "no view yet");
        f.open("a", "https://a.example/", r, true);
        assert_eq!(page(&f), Some(PageAsk::default()));
        f.set_page("a", phone);
        f.navigate("a", "https://b.example/");
        f.open("a", "https://c.example/", r, true);
        assert_eq!(page(&f), Some(phone));
        f.open_app("a", notes(), r, true);
        f.set_page("a", phone);
        assert_eq!(page(&f), Some(PageAsk::default()));
        f.open("a", "https://a.example/", r, true);
        assert_eq!(page(&f), Some(PageAsk::default()), "a new view");
        let asked = f
            .calls()
            .into_iter()
            .filter(|c| *c == Call::Page("a".into(), phone))
            .count();
        assert_eq!(asked, 3, "every ask is recorded");
    }

    #[test]
    fn a_mods_view_has_a_profile_of_its_own_and_is_the_only_one_a_message_reaches() {
        use flare_surfaces::modview::mod_spec;
        let (sink, _seen) = collecting();
        let mut f = FakeWeb::new(sink);
        let r = PhysRect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
        };
        f.open("page", "https://a.example/", r, true);
        f.open_app(
            "mod",
            mod_spec(
                "notes",
                std::path::Path::new("C:\\mods\\notes"),
                "index.html",
            ),
            r,
            true,
        );
        let p = f.probe("mod").unwrap();
        assert_eq!(p.profile, "flare-mod-notes");
        assert!(!p.private, "a mod keeps its own storage between runs");
        f.post_message("page", "{}");
        f.post_message("mod", r#"{"t":"tool"}"#);
        f.post_message("nowhere", "{}");
        let posts: Vec<_> = f
            .calls()
            .into_iter()
            .filter(|c| matches!(c, Call::Post(..)))
            .collect();
        assert_eq!(
            posts,
            [Call::Post("mod".into(), r#"{"t":"tool"}"#.into())],
            "only the mod's view gets a message"
        );
    }

    fn notes() -> AppSpec {
        flare_surfaces::modview::mod_spec(
            "notes",
            std::path::Path::new("C:\\mods\\notes"),
            "index.html",
        )
    }

    /// Every kind of view a plugin can have is sealed by the one seal of its kind, and nothing else is.
    #[test]
    fn every_kind_of_plugin_view_is_sealed_as_its_kind_says() {
        use crate::seal::{DownloadWall, plugin_seal};
        let (sink, _seen) = collecting();
        let mut f = FakeWeb::new(sink);
        let r = PhysRect::default();
        let slots = [
            Slot::panel("t1"),
            Slot::bar("t1"),
            Slot::background("notes"),
        ];
        for s in &slots {
            f.open_view(s, notes(), r, false);
        }
        assert_eq!(f.controllers(), 3, "three slots, three views");
        for s in &slots {
            let seal = f.view(s).and_then(|v| v.seal).expect("sealed");
            assert_eq!(seal, plugin_seal(s.kind));
            assert!(!seal.script_dialogs && !seal.new_windows && !seal.permissions);
            assert!(!seal.external_uris && seal.frames_own_only && !seal.dev_tools);
        }
        let bar = f.view(&Slot::bar("t1")).unwrap().seal.unwrap();
        let bg = f.view(&Slot::background("notes")).unwrap().seal.unwrap();
        for s in [bar, bg] {
            assert!(!s.context_menu && !s.browser_keys);
            assert_eq!(s.downloads, DownloadWall::Cancel);
        }
        let panel = f.view(&Slot::panel("t1")).unwrap().seal.unwrap();
        assert!(panel.context_menu && panel.browser_keys);
        // The web panel and a mini-app are not plugin views and get no plugin seal.
        f.open("t2", "https://a.example/", r, true);
        assert_eq!(f.view(&Slot::panel("t2")).unwrap().seal, None);
    }

    #[test]
    fn a_bar_or_a_background_slot_takes_only_a_plugins_page() {
        use flare_surfaces::app::{app_host, app_url};
        let (sink, seen) = collecting();
        let mut f = FakeWeb::new(sink);
        let mini = AppSpec {
            host: app_host(1),
            folder: "C:\\apps".into(),
            url: app_url(&app_host(1)),
            allow_network: false,
            module: None,
            source: None,
        };
        f.open_view(&Slot::bar("t1"), mini.clone(), PhysRect::default(), true);
        f.open_view(&Slot::background("x"), mini, PhysRect::default(), true);
        assert_eq!(f.controllers(), 0);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen.iter().all(|e| matches!(
            e,
            WebEvent::View { event, .. } if matches!(**event, WebEvent::Failed { .. })
        )));
    }

    /// A panel's events and calls are what they always were; a bar's and a background page's name their slot,
    /// so nothing that knows only panels mistakes them for a tab's.
    #[test]
    fn a_panels_events_name_its_tab_and_other_slots_events_come_wrapped() {
        let (sink, seen) = collecting();
        let mut f = FakeWeb::new(sink);
        let r = PhysRect::default();
        f.open_app("t1", notes(), r, true);
        f.open_view(&Slot::bar("t1"), notes(), r, true);
        f.open_view(&Slot::background("notes"), notes(), r, false);
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen[0], WebEvent::Ready { tab: "t1".into() });
            assert_eq!(
                seen[1],
                WebEvent::View {
                    slot: Slot::bar("t1"),
                    event: Box::new(WebEvent::Ready { tab: "t1".into() }),
                }
            );
            assert_eq!(
                seen[2],
                WebEvent::View {
                    slot: Slot::background("notes"),
                    event: Box::new(WebEvent::Ready {
                        tab: "notes".into()
                    }),
                }
            );
            assert_eq!(seen[2].kind(), "View");
        }
        assert!(
            f.calls()
                .iter()
                .any(|c| matches!(c, Call::OpenApp { tab, .. } if tab == "t1"))
        );
        // A message reaches the slot it names, and only it.
        f.post_message("t1", "p");
        f.post_to_view(&Slot::bar("t1"), "b");
        f.post_to_view(&Slot::background("notes"), "g");
        f.post_to_view(&Slot::background("other"), "x");
        let posts: Vec<_> = f
            .calls()
            .into_iter()
            .filter(|c| matches!(c, Call::Post(..) | Call::PostView(..)))
            .collect();
        assert_eq!(
            posts,
            [
                Call::Post("t1".into(), "p".into()),
                Call::PostView(Slot::bar("t1"), "b".into()),
                Call::PostView(Slot::background("notes"), "g".into()),
            ]
        );
        // Closing the tab's panel leaves its bar and the background page; each closes on its own.
        f.close("t1");
        assert_eq!(f.controllers(), 2);
        assert!(f.probe("t1").is_none() && f.probe_view(&Slot::bar("t1")).is_some());
        f.close_view(&Slot::bar("t1"));
        f.close_all();
        assert_eq!(f.controllers(), 0);
        let closes: Vec<_> = f
            .calls()
            .into_iter()
            .filter(|c| matches!(c, Call::Close(_) | Call::CloseView(_)))
            .collect();
        assert_eq!(
            closes,
            [
                Call::Close("t1".into()),
                Call::CloseView(Slot::bar("t1")),
                Call::CloseView(Slot::background("notes")),
            ]
        );
    }

    /// Rule 1787: a view's handlers send through a sink tied to its life. Once the view is closed or replaced, what
    /// they still say reaches no one; the slot's next view is heard.
    #[test]
    fn a_closed_views_sink_is_quiet_and_the_next_views_is_heard() {
        let (sink, seen) = collecting();
        let mut f = FakeWeb::new(sink);
        let r = PhysRect::default();
        f.open("a", "https://a.example/", r, true);
        let old = f.view_sink(&Slot::panel("a")).unwrap();
        assert!(old.alive());
        f.close("a");
        f.open("a", "https://b.example/", r, true);
        let before = seen.lock().unwrap().len();
        old.send(|tab| WebEvent::Gone {
            tab,
            why: BROWSER_ENDED.into(),
        });
        assert!(!old.alive());
        assert_eq!(
            seen.lock().unwrap().len(),
            before,
            "nothing of the old view"
        );
        let new = f.view_sink(&Slot::panel("a")).unwrap();
        new.send(|tab| WebEvent::Title {
            tab,
            title: "b".into(),
        });
        assert_eq!(seen.lock().unwrap().len(), before + 1);
        // A view swapped for one of another kind ends too, and so does every view when the window ends.
        f.open_app("a", notes(), r, true);
        assert!(!new.alive());
        let app = f.view_sink(&Slot::panel("a")).unwrap();
        f.close_all();
        assert!(!app.alive());
        // The host's own words (a view that could not be made) are tied to no view and always go.
        assert!(ViewSink::new(&f_sink(), &Slot::panel("a")).alive());
        assert!(browser_ended(BROWSER_ENDED) && !browser_ended(PAGE_ENDED));
    }

    fn f_sink() -> Sink {
        Arc::new(|_e| {})
    }

    #[test]
    fn a_process_description_keeps_a_name_and_never_a_path_or_an_address() {
        let n = WebNote::new(NoteKind::Process, "", "");
        assert_eq!(
            n.clone()
                .described("Utility: Network Service")
                .described_as(),
            Some("Utility: Network Service")
        );
        for bad in [
            "C:\\Users\\alice\\x.dll",
            "https://bank.example/?token=1",
            "alice@example.com",
            "",
            "   ",
        ] {
            assert_eq!(n.clone().described(bad).described_as(), None, "{bad}");
        }
        let long = "a".repeat(100);
        assert_eq!(n.described(&long).described_as().map(str::len), Some(48));
    }

    #[test]
    fn a_failing_fake_makes_no_view() {
        let (sink, seen) = collecting();
        let mut f = FakeWeb::new(sink);
        f.state.borrow_mut().fail = Some(("nope".into(), true));
        f.open("a", "https://a.example/", PhysRect::default(), true);
        assert_eq!(f.controllers(), 0);
        assert!(matches!(
            seen.lock().unwrap().first(),
            Some(WebEvent::Failed {
                missing_runtime: true,
                ..
            })
        ));
    }

    #[test]
    fn a_still_answers_with_the_callers_token() {
        let (sink, seen) = collecting();
        let mut f = FakeWeb::new(sink);
        f.capture_still("a", 42);
        assert!(matches!(
            seen.lock().unwrap().first(),
            Some(WebEvent::Still {
                token: 42,
                png: None,
                ..
            })
        ));
    }
}

/// Flare's own window, which every view sits in. It is asked for when a view needs it and kept from the first real
/// answer: a plugin's view can start the host before the window has a handle, and a "no window" kept from then made
/// every later page of that run fail (rule 1987).
pub struct Parent {
    ask: Box<dyn Fn() -> Option<isize>>,
    held: std::cell::Cell<isize>,
}

impl Parent {
    pub fn new(ask: impl Fn() -> Option<isize> + 'static) -> Self {
        Self {
            ask: Box::new(ask),
            held: std::cell::Cell::new(0),
        }
    }

    /// The window's handle (its content view on a Mac); 0 while there is none.
    pub fn get(&self) -> isize {
        if self.held.get() == 0 {
            self.held.set((self.ask)().unwrap_or(0));
        }
        self.held.get()
    }
}

#[cfg(test)]
mod parent_tests {
    use super::Parent;
    use std::cell::Cell;
    use std::rc::Rc;

    /// Rule 1987: no window yet is never the last answer, and a window once found is not asked for again.
    #[test]
    fn a_host_made_before_the_window_finds_it_later() {
        let window = Rc::new(Cell::new(None));
        let asked = Rc::new(Cell::new(0));
        let parent = {
            let (window, asked) = (Rc::clone(&window), Rc::clone(&asked));
            Parent::new(move || {
                asked.set(asked.get() + 1);
                window.get()
            })
        };
        assert_eq!((parent.get(), parent.get()), (0, 0));
        window.set(Some(7));
        assert_eq!((parent.get(), parent.get()), (7, 7));
        assert_eq!(asked.get(), 3);
    }
}
