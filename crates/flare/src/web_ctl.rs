//! WebCtl: the web panel of each tab, and what the window shows of it (Surfaces stage 3).
//!
//! The browser itself is a [`WebBackend`] (WebView2 in production, a stand-in in the tests) made
//! only when the first web panel needs it. A tab with an open web panel has one controller; closing
//! the panel or the tab frees it, and the last one takes the browser's environment with it. Nothing
//! here waits for the browser (rule 34): a call starts the work and the answer comes back as a
//! [`WebEvent`] through the window's queue.
//!
//! The browser window is a child window above everything Slint draws (airspace). Each sync decides,
//! from the window's own numbers, whether it is live, hidden behind an overlay with a still of its
//! last frame drawn in its place, or hidden because its tab is behind (`flare_surfaces::web`). Its
//! rectangle is the slot's body as Slint lays it out, in physical pixels, after every layout change,
//! splitter move and scale change.
//!
//! Keys: when the page has the keyboard WebView2 asks, before the page sees a key, whether the app
//! wants it. The app's chords (the same table the terminal uses, less Find and the agent guard,
//! which a page has its own meaning for) are the app's; a second Escape inside 600 ms gives the keys
//! back to the terminal; everything else is the page's.
//!
//! The agent (stage 4): a call to look at the page or use it is a [`Job`] (`flare_surfaces::agent_job`),
//! a state machine that says which DevTools Protocol calls to make. The browser answers each as a
//! `WebEvent::Cdp` through the window's queue and the job goes on from there; nothing waits. The person's own key or
//! click in the page ends the job (`interrupted`): the keys are heard in the key hook, a click by looking at the
//! real mouse buttons on a timer (no hook is installed).
//!
//! The glow and the pointer are Flare Browser's (Max, 2026-12-08: "match Flare Browser's look exactly",
//! `flare_surfaces::agent_glow`). The glow shows in the tab that owns the page from the turn's first browser call on
//! that page to the turn's stop (Max, 2026-12-09: each turn starts dark and has to act on the page again; the turn is
//! the tab's hook phase, [`WebCtl::set_turns`]), or from a browser call with no turn on until a minute passes without
//! one. It grows while a call runs and shrinks back between calls; navigate and open pulse it.
//! It comes in from the right edge, spins, and fades out when the turn ends. A pointer action says where it lands
//! before its events go, and the agent's pointer (a window of Flare's own above the page, never in it) glides there
//! in 0.32 s and ripples on each press; it stays for the turn. The glow is drawn in four windows, one per edge strip,
//! painted again every frame. Both are drawn only over the page in front and live: a closed panel, a tab behind, a
//! Flare menu over the page (the still), a held splitter or a minimised window takes them off the screen (the turn
//! goes on), and the person's own input takes the pointer at once (the glow stays for the turn). A turn the hooks say
//! is on does not end for want of browser calls. The agent tick moves them on each frame, so they follow
//! the window and the splitter.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::Instant;

use flare_ctl::{CancelFlag, CtlError, code};
use flare_diag::agent_diag::DiagValue;
use flare_diag::web_diag::{WebDiag, WebLine};
use flare_surfaces::agent_cursor::AgentCursor;
use flare_surfaces::agent_glow::{self, Glow, Look, Pic, TurnGate, Turns};
use flare_surfaces::agent_job::{
    Fail, GLIDE_MAX_MS, Ids, Job, JobError, Op as AgentOp, Out as JobOut, Page, RefMap,
};
use flare_surfaces::app::{self, AppSpec};
use flare_surfaces::page_look::{self, PageAsk, PageLook, PageSize};
use flare_surfaces::web::{
    self, Act, CAPTURE_TIMEOUT_MS, DragHold, DragSettle, EscTwice, Phase, PhysRect, UrlError,
    WebShow, host_label, phys_rect, step, url_matches, web_show,
};
use flare_tabs::keymap::{ChordId, KeyContext, chord_of};
use flare_term::keys::KeyEvent;
use flare_web::{KeyFilter, KeyPress, Nav, NoteKind, Sink, WebBackend, WebEvent, WebNote};
use flare_win::agent_cursor::{
    CursorBitmap, CursorShell, GlowShell, RecordBorder, RecordCursor, label_bubble,
};
use serde_json::{Value, json};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::AppWindow;
use crate::appctl::{Post, UiMsg};

/// The page as a picture with the input handed over (macOS); inert on Windows.
#[path = "web_live.rs"]
mod live;
use crate::panel_ctl::PanelCtl;

pub mod arrows;
#[cfg(any(test, feature = "chat"))]
pub mod chat;
pub use arrows::PointReq;
pub mod dialogs;
pub use dialogs::PageDialog;
pub mod remote;
pub use remote::Place;

/// Where a person gets the WebView2 Runtime when it is missing (Microsoft's evergreen bootstrapper page).
pub const RUNTIME_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";

/// The timer that ends a capture the page never answers (`timer_registry` name).
const CAPTURE_TIMER: &str = "web.capture";
const NO_WEB_VIEW: &str = "this build has no web view";
/// The timer that gives a page its new width when a splitter drag pauses (`timer_registry` name).
pub(crate) const DRAG_TIMER: &str = "web.drag-settle";
/// How long the slot's width holds still before the page takes it: the text panel's settle (`WRAP_SETTLE_MS`).
pub(crate) const DRAG_SETTLE_MS: u64 = 120;
/// The timer that writes the web lines' held copies once their window has passed (`timer_registry` name).
const DIAG_TIMER: &str = "web.diag";
/// The timer that runs while an agent call is on a page or its hold is still on.
const AGENT_TIMER: &str = "web.agent";
/// How often that timer looks (the person's mouse, a wait, a deadline, the hold). It runs only while
/// a call is on a page or a hold is on, and is about one frame, so a quick click is seen.
const AGENT_TICK_MS: u64 = 16;
/// How long the agent counts as using the page after its call ends (`web.state`'s words). It was the ribbon's hold;
/// the panel header and its ribbon went (Max 2026-10-27). The glow and the pointer follow the turn instead.
pub const AGENT_HOLD_MS: u64 = 1_500;

/// One tab's turn glow: the model and the look of its last frame (None once it is gone).
#[derive(Debug)]
struct TurnGlow {
    glow: Glow,
    look: Option<Look>,
}

/// A download is still the agent's this long after its last call on the page: a server can take its time to answer.
pub(crate) const AGENT_DOWNLOAD_MS: u64 = 30_000;

/// The pointer's art for (the scale's bits, the tag): the arrow and the label's bubble.
pub(crate) type PointerArt = (u32, String, (Pic, i32), Option<(Pic, i32)>);

/// What the pointer last drew: the tip on the screen, the part of its picture shown and the ripples' steps.
type CursorDrawn = ((i32, i32), (i32, i32, i32, i32), Vec<u32>);
/// How long a page the agent used while it was not on screen keeps painting after the call ends: what the
/// page does in its next frames (a menu opening, a switch flipping, a banner leaving) happens before the
/// agent looks again (issue #120).
pub const PARK_AWAKE_MS: u64 = 5_000;
/// Where such a page is kept painting: far off the window's client area (a child window is clipped to it),
/// at the panel's size so its layout does not change.
pub const PARK_AT: i32 = -32_000;

/// How many times a tab's page is opened again by itself after its browser died, within [`REOPEN_WINDOW_MS`]. A browser
/// that keeps dying past that is left failed, with words that say so (rule 1786).
pub const REOPEN_MAX: usize = 2;

/// The window [`REOPEN_MAX`] counts in.
pub const REOPEN_WINDOW_MS: u64 = 60_000;

/// Makes the browser (the first time a web panel needs it).
pub type WebFactory = Box<dyn FnMut(Sink) -> Box<dyn WebBackend>>;

/// A message for the web controller.
pub enum WebMsg {
    Event(WebEvent),
    /// A still, decoded on a worker.
    Decoded {
        tab: String,
        token: u64,
        image: Option<SharedPixelBuffer<Rgba8Pixel>>,
    },
    /// The person pressed a key in the page (or, for the e2e, stands in for a click): an agent call on
    /// the page in front ends.
    UserInput,
    /// The agent timer: waits, deadlines, the person's mouse and the hold.
    AgentTick,
    /// A splitter drag paused: the page takes the slot's width.
    DragSettled,
    /// The ssh that a linked computer's page waited for is up, or why not (`web_ctl::remote`).
    DoorOpen {
        tab: String,
        token: u64,
        result: Result<(), String>,
    },
    /// The web lines' gate has held copies whose window has passed.
    DiagTick,
    /// Escape reached the page while the person draws an arrow: the draw mode ends.
    DrawCancel,
    /// The picture of the chat's page, decoded on a worker; none when it never came.
    #[cfg(any(test, feature = "chat"))]
    ChatStill {
        token: u64,
        image: Option<SharedPixelBuffer<Rgba8Pixel>>,
    },
    /// The chat's page had its time to start.
    #[cfg(any(test, feature = "chat"))]
    ChatStartOver,
    /// The chat's page ended, and it is time for a new one.
    #[cfg(any(test, feature = "chat"))]
    ChatBack,
    /// The clipboard of a paste into the chat was read on a worker.
    #[cfg(any(test, feature = "chat"))]
    ChatPaste {
        id: u64,
        text: String,
    },
    /// Something moved the keyboard: the window looks where it belongs (the sync after every message does it).
    #[cfg(any(test, feature = "chat"))]
    ChatSettle,
}

/// A `WebMsg` that can sit in a `UiMsg` (which is `Debug`): it prints its kind only, never an
/// address, a title or a picture.
pub struct WebMsgBox(pub WebMsg);

impl std::fmt::Debug for WebMsgBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            WebMsg::Event(e) => write!(f, "WebMsg::{}", e.kind()),
            WebMsg::Decoded { .. } => f.write_str("WebMsg::Decoded"),
            WebMsg::UserInput => f.write_str("WebMsg::UserInput"),
            WebMsg::AgentTick => f.write_str("WebMsg::AgentTick"),
            WebMsg::DragSettled => f.write_str("WebMsg::DragSettled"),
            WebMsg::DoorOpen { .. } => f.write_str("WebMsg::DoorOpen"),
            WebMsg::DiagTick => f.write_str("WebMsg::DiagTick"),
            WebMsg::DrawCancel => f.write_str("WebMsg::DrawCancel"),
            #[cfg(any(test, feature = "chat"))]
            WebMsg::ChatStill { .. } => f.write_str("WebMsg::ChatStill"),
            #[cfg(any(test, feature = "chat"))]
            WebMsg::ChatStartOver => f.write_str("WebMsg::ChatStartOver"),
            #[cfg(any(test, feature = "chat"))]
            WebMsg::ChatBack => f.write_str("WebMsg::ChatBack"),
            #[cfg(any(test, feature = "chat"))]
            WebMsg::ChatPaste { .. } => f.write_str("WebMsg::ChatPaste"),
            #[cfg(any(test, feature = "chat"))]
            WebMsg::ChatSettle => f.write_str("WebMsg::ChatSettle"),
        }
    }
}

/// What a finished navigation says to the channel call that waited for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settled {
    pub url: String,
    pub title: String,
    pub loaded: bool,
    pub status: String,
}

/// What the controller asks the window to do after a message.
pub enum WebOut {
    /// A waiting channel call is answered.
    Settle {
        reply: Sender<Result<Value, CtlError>>,
        tab: String,
        result: Result<Settled, CtlError>,
    },
    /// The page of a tab moved: the panel points at the new address.
    Address { tab: String, url: String },
    /// The page's title changed (the panel is named by it for the channel).
    Title { tab: String, title: String },
    /// The app took a key from the page.
    Key(KeyPress),
    /// The page took (true) or gave up (false) the keyboard.
    PageFocus(bool),
    /// The app took a key from the chat's page.
    #[cfg(any(test, feature = "chat"))]
    ChatKey(KeyPress),
    /// The person clicked in the chat's page: the keys are its, whoever had them.
    #[cfg(any(test, feature = "chat"))]
    ChatClicked,
    /// The tab's browser is gone for good (the panel should say so).
    Changed,
    /// The browser for a link the person clicked could not start: the link is the system browser's.
    LinkFailed { url: String },
    /// A page started a download: nothing is saved until the person has answered.
    Download {
        tab: String,
        id: u64,
        file: String,
        host: String,
    },
    /// A page's dialog for the person came or went (rule 1781): the window shows `WebCtl::person_dialog` on its
    /// dialog, or takes it down.
    PageDialog,
    /// The person's page went to a link to an app: the window asks whether to open it (rule 252). Never sent while an
    /// agent uses the page.
    AppLink {
        tab: String,
        uri: String,
        scheme: String,
        site: String,
    },
    /// A mod's page sent a message over its bridge (stage 8).
    ModMessage {
        tab: String,
        /// The mod whose page sent it (named by the host of the view that received it).
        mod_id: String,
        json: String,
    },
    /// A mod's page began loading (`ready` false) or finished loading well (true): it can be spoken to only
    /// while it is ready.
    ModPage { tab: String, ready: bool },
    /// A mod's page, or the browser it ran in, is gone.
    ModLost { tab: String },
    /// A plugin's background page sent a message over its bridge (plugins phase 3).
    BgMessage { plugin: String, json: String },
    /// A plugin's background page began loading (`ready` false) or finished loading well (true).
    BgPage { plugin: String, ready: bool },
    /// A plugin's background page, or the browser it ran in, is gone (a failed load included).
    BgLost { plugin: String },
    /// A plugin's bar page under a tab's terminal sent a message over its bridge (plugins phase 6).
    BarMessage {
        tab: String,
        plugin: String,
        json: String,
    },
    /// A plugin's bar page began loading (`ready` false) or finished loading well (true).
    BarPage {
        tab: String,
        plugin: String,
        ready: bool,
    },
    /// A plugin's bar page, or the browser it ran in, is gone (a failed load included).
    BarLost { tab: String, plugin: String },
    /// A plugin's fill script answered (the `fill` permission): the kinds of field it filled, as JSON, or why not.
    Filled {
        id: u64,
        result: Result<String, String>,
    },
    /// The page answered a read of its selection for the quiet context (rule 1268) with the text, already decoded, or
    /// why not. A page that navigated since says nothing at all.
    AskSelection {
        /// The read's id, as [`WebCtl::ask_selection`] gave it.
        id: u64,
        /// On a markdown view's page, the file it was made from.
        file: Option<String>,
        /// On a plain web page, the address and title the answering document gave; None on a mini-app or plugin page,
        /// whose address means nothing to an agent.
        page: Option<crate::ask_agent::PageRef>,
        result: Result<String, String>,
    },
    /// The person drew an arrow on the page (rule 255): its frame (`ask_agent::frame_arrow`), typed at the tab's prompt
    /// unsent when the tab is still in front and its agent has no hooks to hear it quietly (rule 1268).
    ArrowDrawn { tab: String, text: String },
}

/// Where the person's kept arrow is ([`WebCtl::kept_arrow_place`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeptArrowPlace {
    /// A markdown view's page: the file it was made from.
    File(String),
    /// A plain web page: its address and title as the tab knows them.
    Page { title: String, url: String },
    /// A page Flare made (a mini-app).
    Other,
}

/// One read of a page's selection for the quiet context, while it is out.
struct SelectionAsk {
    tab: String,
    /// The document the read was made on ([`TabWeb::doc`]); an answer from any other is dropped.
    doc: u64,
}

/// A view closed since the click: no document matches this, so its late answer is dropped.
const NO_DOC: u64 = u64::MAX;

/// A tab's bar as the window wants it (plugins phase 6): the plugin whose bar the tab shows, and its page.
#[derive(Clone, Debug)]
pub struct BarWant {
    pub tab: String,
    pub plugin: String,
    pub spec: AppSpec,
}

/// What [`WebCtl::sync_bars`] did to the bar views: the window binds a page to an opened one and lets a closed one go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BarChange {
    Opened { tab: String, plugin: String },
    Closed { tab: String, plugin: String },
}

/// A plugin's bar view under a tab's terminal: whose page, its host (a message from any other is not its), the
/// navigation that counts as its load, what the browser was last told and when it was last on screen.
struct BarView {
    plugin: String,
    host: String,
    started_nav: Option<u64>,
    visible: bool,
    bounds: Option<PhysRect>,
    seen: u64,
}

/// A plugin's background page as the controller knows it: the host it was opened on (a message from any other is
/// not its) and the navigation that counts as its load.
struct BgView {
    host: String,
    started_nav: Option<u64>,
}

struct Pending {
    reply: Sender<Result<Value, CtlError>>,
    deadline: Instant,
    /// The address the call sent the page to ("" for back, forward and reload): the first load that
    /// counts as its own is the one for this address.
    url: String,
    /// The navigation this call waits for: the browser's number for the latest one that began after
    /// the call was made (a redirect rebinds it). A load that finishes before any has begun, or one
    /// that is not this one, is not the answer.
    nav: Option<u64>,
    /// A diagram: once the page has loaded, the page is asked whether the drawing worked, and the call
    /// is answered with that.
    diagram: bool,
    /// The address the page was on when the call began: a same-document entry answers a call with no
    /// address only when it moved the page off this one.
    from: String,
    /// The page's sign-in was cancelled: the words the call ends with, and when at the latest
    /// ([`dialogs::SIGN_IN_END_MS`]). It waits for the cancelled navigation to end first.
    told: Option<(String, u64)>,
    /// The agent that made the call, by its label; `None` for a mod's or a plugin's call, whose page is not the agent's.
    agent: Option<String>,
}

/// A diagram page that has loaded: its tab, the call waiting and what the load said.
type DiagramAsk = (String, Sender<Result<Value, CtlError>>, Settled);

/// The question put to a diagram page after it loaded (`app::diagram_result` reads the answer).
struct Probe {
    id: u64,
    reply: Sender<Result<Value, CtlError>>,
    settled: Settled,
}

/// An agent call in flight on a tab's page.
struct AgentCall {
    job: Job,
    reply: Sender<Result<Value, CtlError>>,
    /// Who is using the page ("Claude"), for `web.state` and the cursor's tag.
    label: String,
    /// Which document the page was showing when the call began (`TabWeb::doc`).
    doc: u64,
    /// Raised when the call's client has gone: the agent timer ends the job.
    cancel: CancelFlag,
}

fn ctl_error(e: JobError) -> CtlError {
    let c = match e.fail {
        Fail::BadParams => code::BAD_PARAMS,
        Fail::NotFound => code::NOT_FOUND,
        Fail::Unavailable => code::UNAVAILABLE,
        Fail::Timeout => code::TIMEOUT,
        Fail::Interrupted => code::INTERRUPTED,
        Fail::Internal => code::INTERNAL,
        Fail::Covered => code::COVERED,
    };
    CtlError::new(c, e.message)
}

/// Who is using the page: the tab's agent by name, else the plain word.
pub fn agent_label(k: flare_agent::kinds::DetectedAgent) -> String {
    use flare_agent::kinds::DetectedAgent as D;
    match k {
        D::Claude => "Claude",
        D::Codex => "Codex",
        D::Agy => "Antigravity",
        D::Other => "An agent",
    }
    .to_string()
}

/// "Claude is using this page", for `web.state`.
pub fn using_words(label: &str) -> String {
    format!("{label} is using this page")
}

/// The cursor's tag: the agent's name ("Claude", "Codex"), else "Agent".
pub fn cursor_tag(label: &str) -> String {
    if label == "An agent" {
        "Agent".to_string()
    } else {
        label.to_string()
    }
}

/// Where the client area of Flare's window starts on the screen.
#[cfg(windows)]
fn client_origin(hwnd: isize) -> (i32, i32) {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: a plain read of where Flare's own window is; `p` is a valid in/out value.
    if unsafe { ClientToScreen(hwnd as *mut _, &mut p) } == 0 {
        return (0, 0);
    }
    (p.x, p.y)
}

/// macOS: phase 5 of the port plan (the window's content origin). The screen's corner until then.
#[cfg(not(windows))]
fn client_origin(_hwnd: isize) -> (i32, i32) {
    (0, 0)
}

/// macOS: phase 5 of the port plan. Never minimized until then.
#[cfg(not(windows))]
fn window_minimized(_hwnd: isize) -> bool {
    false
}

/// macOS: phase 5 of the port plan (the person's input through NSEvent). Nothing to flush until then.
#[cfg(not(windows))]
fn flush_button_edges() {}

/// macOS: phase 5 of the port plan. No key is seen until then.
#[cfg(not(windows))]
fn real_key_pressed() -> bool {
    false
}

/// macOS: phase 5 of the port plan. No click is seen until then.
#[cfg(not(windows))]
fn real_button_down_over(_hwnd: isize, _r: &PhysRect) -> bool {
    false
}

/// Is a point inside a rectangle (client pixels).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn point_in(r: &PhysRect, x: i32, y: i32) -> bool {
    x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
}

/// Is Flare's window minimized (nothing paints).
#[cfg(windows)]
fn window_minimized(hwnd: isize) -> bool {
    // SAFETY: a plain read of the state of Flare's own window.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(hwnd as *mut _) != 0 }
}

/// The same rectangle off the window ([`PARK_AT`]): where a page paints for the agent while it is not on screen.
fn parked_at(r: PhysRect) -> PhysRect {
    PhysRect {
        x: PARK_AT,
        y: PARK_AT,
        ..r
    }
}

/// Forgets the mouse presses so far: `real_button_down_over` also sees a press that came and went since
/// the last look, and a call starting must not count one from before it.
#[cfg(windows)]
fn flush_button_edges() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
    };
    for k in [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON] {
        // SAFETY: a plain read of a key state; it also clears the "pressed since" bit.
        unsafe {
            GetAsyncKeyState(i32::from(k));
        }
    }
    for vk in TYPING_KEYS {
        // SAFETY: as above, for the keyboard.
        unsafe {
            GetAsyncKeyState(i32::from(vk));
        }
    }
}

/// The keys that count as the person typing: every key but the mouse buttons and the modifiers alone
/// (a held Shift or Ctrl is not typing; the key pressed with it is).
#[cfg_attr(not(windows), allow(dead_code))]
const TYPING_KEYS: std::ops::RangeInclusive<u8> = 0x08..=0xFE;

/// Tab and Escape hand the keyboard back, the F-keys, the media and browser keys and the IME packet are
/// not text either; none of them is the person typing at the page.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_typing_key(vk: u8) -> bool {
    TYPING_KEYS.contains(&vk)
        && !matches!(
            vk,
            0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5 | 0x14 | 0x90 | 0x91
                | 0x09 | 0x1B | 0x70..=0x87 | 0xA6..=0xB7 | 0xE7
        )
}

/// Was a real key pressed (down now, or since the last look)? WebView2 hands the host only chords and
/// non-character keys, so plain typing in the page never reaches the key filter: the keyboard is read here.
/// The agent's own keys are browser events and press nothing.
#[cfg(windows)]
fn real_key_pressed() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let down = |vk: u8| {
        // SAFETY: a plain read of a key state.
        (unsafe { GetAsyncKeyState(i32::from(vk)) } as u16) & 0x8000 != 0
    };
    // A chord with Alt or Win (Alt+Tab, a panel chord) is the shell's, not typing.
    if down(0x12) || down(0x5B) || down(0x5C) {
        return false;
    }
    TYPING_KEYS.filter(|vk| is_typing_key(*vk)).any(|vk| {
        // SAFETY: a plain read of a key state.
        (unsafe { GetAsyncKeyState(i32::from(vk)) } as u16) & 0x8001 != 0
    })
}

/// Is a real mouse button down, or was one pressed since the last look, with the pointer over `r`
/// (client pixels of `hwnd`)? The agent's own clicks are browser events and move neither the pointer
/// nor a button, so this is the person. The "pressed since" bit catches a click that began and ended
/// between two looks.
#[cfg(windows)]
fn real_button_down_over(hwnd: isize, r: &PhysRect) -> bool {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetCursorPos, WindowFromPoint,
    };
    // SAFETY: plain reads of the pointer, the button state and the window under the pointer; `p` is a
    // valid out value and `hwnd` is Flare's own window.
    unsafe {
        let down = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
            .iter()
            .any(|k| (GetAsyncKeyState(i32::from(*k)) as u16) & 0x8001 != 0);
        if !down {
            return false;
        }
        let mut p = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut p) == 0 {
            return false;
        }
        // The pointer must be over Flare's own window, not another window that covers the page.
        if GetAncestor(WindowFromPoint(p), GA_ROOT) != hwnd as *mut _ {
            return false;
        }
        if ScreenToClient(hwnd as *mut _, &mut p) == 0 {
            return false;
        }
        point_in(r, p.x, p.y)
    }
}

#[derive(Default)]
struct TabWeb {
    /// The address the panel shows: the one asked for from the moment a navigation is sent, then the page's own.
    url: String,
    /// The address of the document the page shows now (its last commit): what a look reports (rule 1789). Empty
    /// until the first one commits.
    committed: String,
    /// A navigation sent or begun that has not committed or ended yet: where the page is going.
    going: Option<String>,
    /// When the view was asked for (the agent's clock): "the browser is starting" says how long ago.
    opened_at: u64,
    title: String,
    loading: bool,
    can_back: bool,
    can_forward: bool,
    ready: bool,
    /// Why the browser cannot be shown, and whether the runtime is simply missing.
    failed: Option<(String, bool)>,
    /// The failure is a page that was there and went (its process, its browser, or on a Mac its page closing), not
    /// one that could not be made: a call is told `open_page` brings it back.
    lost: bool,
    /// A navigation the address field or a caller refused or the page was sent away from.
    notice: String,
    pending: Option<Pending>,
    /// The last finished navigation, for a call that arrives after it.
    last: Option<Settled>,
    /// The agent call on this page, if one is running (one at a time).
    agent: Option<AgentCall>,
    /// Raised each time the page starts a navigation: a look that began on an earlier document does not
    /// leave its element names behind.
    doc: u64,
    /// The element names of the agent's last look; they last until the next look or page load.
    refs: RefMap,
    /// Who used the page and the moment the hold ends, after a call that has ended.
    hold: Option<(String, u64)>,
    /// When an agent last did something on the page (the agent's clock).
    agent_at: Option<u64>,
    /// The host of the mini-app this view shows (None for a plain web page): a view is closed and made
    /// again when the panel's app is not the one it was made for.
    app_host: Option<String>,
    /// The file a markdown view's page was made from (None for any other page): the quiet context names it.
    source: Option<String>,
    /// A diagram's "did it draw" question, while it is out.
    probe: Option<Probe>,
    /// The browser's number of the last navigation the host allowed (one it cancelled never has its own).
    started_nav: Option<u64>,
    /// The page keeps painting until then after an agent call (see [`PARK_AWAKE_MS`]).
    awake_until: u64,
    /// The page is not on screen but kept painting off the window for the agent: shown to the browser at
    /// [`PARK_AT`]. A hidden page paints no frames, so what a page does in its next frame never happens,
    /// and a click there looks like it did nothing (issue #120).
    parked: bool,
    /// The web link the person clicked that this view was asked to show, until the browser is up: one that never
    /// comes up gives it to the system browser.
    link: Option<String>,
    /// The sites of the pop-ups over the page, the one on top last (rule 249): the strip names the top one, and the
    /// agent's input calls wait for the person while any is open (rule 250).
    popups: Vec<String>,
    /// The agent's arrow over the page (`browser.point`, rule 254), while it is up.
    point: Option<arrows::AgentPoint>,
    /// The person's arrow, kept for the agent's next look (rule 255).
    user_arrow: Option<arrows::UserArrow>,
    /// The page's dialogs the browser holds for an answer, the one asked now first (rule 1781).
    dialogs: Vec<PageDialog>,
    /// A dialog of the page is the agent's until then (its last call or answer, `dialogs::AGENT_OWNS_MS`), unless the
    /// person uses the page first; and who that agent was.
    agent_owns_until: u64,
    agent_label: Option<String>,
    /// What the backend was last told of the browser's own file picker on this page (`dialogs::sync_native_ui`).
    native_ok: bool,
    /// What Flare kept from the page while the agent had it and no call was there to hear it: the agent's next look
    /// is told, once (rule 1781).
    agent_note: Option<String>,
    /// The size and the colours the page was last laid out with, and the window's scale then.
    look: PageLook,
    look_scale: f32,
    /// The page is a linked computer's (None: the person's own browser's, or Flare's own page).
    remote: Option<remote::RemotePage>,
    /// What the browser was last told of them. The default is never sent to a new page: it asks for nothing.
    asked: PageAsk,
}

/// What the agent's input calls answer while a pop-up is open over the page (rule 250).
pub const POPUP_OPEN: &str = "a pop-up is open, the person must finish it";
/// What an agent's call hears while another one runs on the same page.
pub const AGENT_RUNS: &str = "another browser call is still running on this page; wait for it";

/// What the bar says when its buttons or address are used while a pop-up is open over the page (rule 251).
pub const POPUP_FIRST: &str = "Close the pop-up first";

/// The bar's words for a pop-up that opened nothing because no click of the person's asked for it.
pub const POPUP_BLOCKED: &str = "Pop-up blocked";

/// The bar's words for a pop-up past the limits (`flare_surfaces::web::POPUPS_PER_TAB`, `POPUPS_IN_ALL`).
pub const POPUP_LIMIT: &str = "Pop-up blocked: too many open";

/// The words of the strip over a pop-up: Flare's own, naming the site and never the page's title.
pub fn popup_strip(site: &str) -> String {
    format!("Pop-up from {site}")
}

/// Is this agent call one that acts on the page (a click, typing, a key, a scroll, a script)? Those wait for the
/// person while a pop-up is open; a look and a wait only read (rule 250).
pub fn agent_acts(op: &AgentOp) -> bool {
    !matches!(op, AgentOp::Look { .. } | AgentOp::Wait { .. })
}

/// The state the key hook reads (it runs inside a WebView2 callback and may not borrow the window).
struct KeyState {
    ctx: Cell<KeyContext>,
    esc: RefCell<EscTwice>,
    clock: Instant,
    /// An agent call is running on a page: a key the person presses ends it.
    job_active: Cell<bool>,
    /// The agent's key press is in flight: the browser may report its events to the key hook, and they
    /// are neither the person's nor the app's chords.
    agent_keys: Cell<bool>,
    /// How many times the key hook was asked about a key while the agent's own press was in flight (it
    /// says whether the browser reports DevTools key events to the hook; the e2e reads it).
    agent_heard: Cell<u32>,
    /// The person is drawing an arrow on the page: Escape there ends it.
    drawing: Cell<bool>,
}

pub struct WebCtl {
    post: Post,
    /// A dialog held for the agent went to the person (`dialogs::person_takes_dialogs`): the window hears of it after
    /// the message.
    dialogs_moved: bool,
    /// The page's picture in the page box and the input over it (macOS: the backend draws off screen).
    live: live::Live,
    factory: Option<WebFactory>,
    backend: Option<Box<dyn WebBackend>>,
    tabs: HashMap<String, TabWeb>,
    /// The tab whose browser window is shown (live, behind an overlay or being captured), if any.
    shown_tab: Option<String>,
    phase: Phase,
    /// macOS: nobody can see the window (rule 1816): it is wholly covered by other windows, or minimised.
    occluded: bool,
    /// The page in front is hidden for that alone (set by every sync): it would be live in a window in sight.
    resting: bool,
    token: u64,
    /// The rectangle of the page in front: the panel's box, or the part of it a page with a size of its own takes. The
    /// pointer, the glow, the arrows and the person's click are placed by it.
    bounds: Option<(String, PhysRect)>,
    /// The web panel's box when it was last on screen with a web page in front: where a page that is not in front is
    /// laid out.
    slot_rect: Option<PhysRect>,
    /// The width of the box the page in front was last laid out in: what a held splitter holds (the page itself can be
    /// narrower, [`PageLook`]).
    held_box: Option<(String, i32)>,
    /// The size and the colours chosen for each tab's web page, read at each sync; a tab with none is not here.
    looks: HashMap<String, PageLook>,
    /// The splitter is held (read at each sync): the glow is off the screen, not rebuilt at every step.
    splitting: bool,
    /// The page in front while the splitter is held: its width stands still (`DragHold`).
    drag_hold: Option<(String, DragHold)>,
    keys: Rc<KeyState>,
    has_focus: bool,
    scripts: HashMap<u64, Result<String, String>>,
    script_seq: u64,
    /// The scripts that fill a plugin's login into a page (the `fill` permission): their answer goes to the window as
    /// [`WebOut::Filled`], never into `scripts` (which the e2e reads).
    fills: std::collections::HashSet<u64>,
    /// The selection reads for the quiet context still out, by script id.
    selection_asks: HashMap<u64, SelectionAsk>,
    /// The last id given to a DevTools call (unique across the window).
    call_ids: u64,
    /// The still of the shown tab while an overlay hides its window.
    still: Option<Image>,
    /// The capture the still answers.
    still_token: u64,
    /// The capture that was ended without a picture (the timeout, or a page that could not take one):
    /// a picture that still arrives for it, while the window is hidden for the same overlay, is drawn.
    ended_capture: Option<u64>,
    /// Flare's window, for handing the Windows keyboard focus back (set by every sync).
    hwnd: Option<isize>,
    /// The window is ending: the browser is closed and never made again.
    closed: bool,
    /// The tab whose page has an element in full screen (a video's full-screen button), until the page leaves it.
    full: Option<String>,
    /// That page covers the whole window now: its tab is in front with its panel shown (set by every sync). The
    /// app makes the window full screen while it holds.
    covers: bool,
    /// The app made the window full screen for the page (it was not already), so it leaves full screen with it.
    window_follows: bool,
    /// The window's size the page last covered (set by every sync while it covers).
    covered: Option<(u32, u32)>,
    /// The window's size at the last sync while no page covered it.
    uncovered: Option<(u32, u32)>,
    /// The plugins' background pages (plugins phase 3), by plugin: hidden views tied to no tab, which never take
    /// the keyboard and are never shown.
    backgrounds: HashMap<String, BgView>,
    /// The plugins' bar views (plugins phase 6), by tab: shown under the terminal while their tab is in front, hidden
    /// behind, never given the keyboard.
    bars: HashMap<String, BarView>,
    /// Counts the syncs that put a bar on screen (a bar view's `seen`).
    bar_clock: u64,
    /// The page left full screen and the window is on its way back: the page keeps covering the window until the
    /// window's size changes, so it moves into the panel once, at the window's new size, not first into a panel
    /// laid out for the full-screen window (the tab, and the size it covered).
    hold: Option<(String, (u32, u32))>,
    /// The agent's pointer: its state, the shell that draws it (a recording one until the real window is
    /// handed in), the tab and the name it is drawn for.
    cursor: AgentCursor,
    cursor_shell: Box<dyn CursorShell>,
    cursor_tab: Option<String>,
    cursor_label: String,
    /// The pointer's art for (the scale's bits, the tag): the arrow and the label's bubble, made once per scale.
    pointer_art: Option<PointerArt>,
    /// The pointer's whole picture for the art and the ripples' steps (60 a ripple), and where its tip is in it.
    pointer_pic: Option<(Vec<u32>, Pic, (i32, i32))>,
    /// What was last drawn: the tip on the screen, the part of the picture shown and the ripples' steps.
    cursor_last: Option<CursorDrawn>,
    /// The tip in client pixels, while drawn (the e2e reads it).
    cursor_client: Option<(i32, i32)>,
    /// The glow of each tab's agent turn (Flare Browser's model): from the turn's first browser call to the stop (the
    /// hooks), or from a browser call with no turn on to [`agent_glow::IDLE_END_S`] without one; grown while a call
    /// runs.
    glows: HashMap<String, TurnGlow>,
    /// The tabs whose agent is in a turn, as the hooks last said ([`WebCtl::set_turns`]), and whether each turn has
    /// acted on its page yet (Max, 2026-12-09: dark until it does).
    gate: TurnGate,
    /// The glow's shell, the tab it is drawn for, whether it was handed a frame since its last hide, whether it
    /// shows, and the page's rectangle in client pixels while it does.
    border_shell: Box<dyn GlowShell>,
    border_tab: Option<String>,
    border_up: bool,
    border_shown: bool,
    border_client: Option<PhysRect>,
    /// Windows' animation effects switch, read once per agent call (tests pin it).
    motion: Rc<dyn Fn() -> bool>,
    /// The window's scale at the last sync.
    scale: f32,
    /// Added to the agent's clock: a test moves time on without waiting.
    clock_skew: u64,
    /// The clock stands at this time (tests).
    #[cfg(test)]
    clock_held: Option<u64>,
    /// The web kinds of the diagnostics log and their gate (rule 247).
    web_diag: WebDiag,
    /// Ends the process's web engine at `close_all` and says how long its shutdown took, if it was up (rule 1964:
    /// the Mac's; a test's own stands in for it).
    end_engine: fn() -> Option<u64>,
    /// The arrows over the page and the person's draw mode (rules 254 to 256).
    arrows: arrows::Arrows,
    /// When each tab's page was last opened again by itself after its browser died (the agent's clock), kept apart
    /// from the tab's state, which the reopening replaces (rule 1786).
    reopens: HashMap<String, Vec<u64>>,
    /// The linked computers, for the pages of remote tabs.
    remote: remote::Remote,
    /// The chat's page in the place of the main grid.
    #[cfg(any(test, feature = "chat"))]
    chat: chat::ChatView,
}

/// The keys WebView2 reports in Win32 virtual-key codes, as the chord table knows them.
pub fn key_event_of(k: &KeyPress) -> Option<KeyEvent> {
    let (key, code) = match k.vk {
        0x41..=0x5A => {
            let c = char::from_u32(k.vk)?;
            (c.to_ascii_lowercase().to_string(), format!("Key{c}"))
        }
        0x30..=0x39 => {
            let c = char::from_u32(k.vk)?;
            (c.to_string(), format!("Digit{c}"))
        }
        0x70..=0x7B => {
            let n = k.vk - 0x6F;
            (format!("F{n}"), format!("F{n}"))
        }
        0x09 => ("Tab".to_string(), "Tab".to_string()),
        0x21 => ("PageUp".to_string(), "PageUp".to_string()),
        0x22 => ("PageDown".to_string(), "PageDown".to_string()),
        0x20 => (" ".to_string(), "Space".to_string()),
        0xBC => (",".to_string(), "Comma".to_string()),
        0x1B => ("Escape".to_string(), "Escape".to_string()),
        // The Mac's zoom keys and its tab keys (Cmd+Shift+[ and ]) as the page's view hands them over; no Windows
        // chord has these keys.
        0xBB => ("=".to_string(), "Equal".to_string()),
        0xBD => ("-".to_string(), "Minus".to_string()),
        0xDB => ("[".to_string(), "BracketLeft".to_string()),
        0xDD => ("]".to_string(), "BracketRight".to_string()),
        _ => return None,
    };
    Some(KeyEvent {
        pressed: k.down,
        key,
        code,
        text: None,
        ctrl: k.ctrl,
        shift: k.shift,
        alt: k.alt,
        meta: false,
        repeat: k.repeat,
    })
}

/// The key the chord table reads for a key the page was about to get, in the keymap's own words: on a Mac the
/// backend's `ctrl` carries Cmd, the app's key (rule 1006), so it is the event's `meta` there. Windows' keys are
/// [`key_event_of`]'s.
pub fn key_event_for(k: &KeyPress, ctx: &KeyContext) -> Option<KeyEvent> {
    let mut ev = key_event_of(k)?;
    if ctx.os.is_mac() {
        ev.meta = ev.ctrl;
        ev.ctrl = false;
    }
    Some(ev)
}

/// Does the app take this key from the page? The chord table, less the two chords whose key a page
/// has its own use for: Ctrl+F (the page's find) and Ctrl+D / Ctrl+C of the agent guard. On a Mac Cmd+F is the
/// app's too: the page has no find bar of its own there, so Flare draws one over it.
pub fn app_takes(k: &KeyPress, ctx: &KeyContext) -> bool {
    let Some(ev) = key_event_for(k, ctx) else {
        return false;
    };
    match chord_of(&ev, ctx) {
        Some(ChordId::AgentGuard) => false,
        Some(ChordId::Find) => ev.shift || ctx.os.is_mac(),
        Some(_) => true,
        None => false,
    }
}

/// What the window does when it loses the keyboard while a web panel may hold it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusLoss {
    /// The window is not the one in use: dictation, the walk, tips and menus let go now.
    Now,
    /// The window is still the foreground window: that is the keyboard moving into the page, or a
    /// switch to another app that Windows has not finished. Ask again one turn later.
    Check,
    /// The page has the keyboard: the window is still the one in use.
    Skip,
}

/// Decides on where the keyboard went, not on which window is in front at the instant of the
/// kill-focus (at that instant a real switch to another app can still look like the window staying).
pub fn focus_loss(
    has_backend: bool,
    page_has_focus: bool,
    window_is_foreground: bool,
) -> FocusLoss {
    if !has_backend {
        FocusLoss::Now
    } else if page_has_focus {
        FocusLoss::Skip
    } else if window_is_foreground {
        FocusLoss::Check
    } else {
        FocusLoss::Now
    }
}

/// One row of [`WEB_LINES`]: a note of this kind (with this word, when `when` is set) is written as `line`, its word
/// under `field` (none when empty), or `word` in its place.
struct WebLineRow {
    note: NoteKind,
    when: Option<&'static str>,
    line: &'static str,
    field: &'static str,
    word: Option<&'static str>,
}

/// How a view's note becomes a diagnostics line (rule 247). The first row that fits wins.
const WEB_LINES: &[WebLineRow] = &[
    WebLineRow {
        note: NoteKind::Popup,
        when: Some("refused"),
        line: "web-refused",
        field: "why",
        word: Some("popup"),
    },
    WebLineRow {
        note: NoteKind::Popup,
        when: Some("blocked"),
        line: "web-refused",
        field: "why",
        word: Some("popup-blocked"),
    },
    WebLineRow {
        note: NoteKind::Popup,
        when: Some("limit"),
        line: "web-refused",
        field: "why",
        word: Some("popup-limit"),
    },
    WebLineRow {
        note: NoteKind::Popup,
        when: None,
        line: "web-popup",
        field: "to",
        word: None,
    },
    WebLineRow {
        note: NoteKind::NavRefused,
        when: None,
        line: "web-refused",
        field: "why",
        word: None,
    },
    WebLineRow {
        note: NoteKind::LoadFailed,
        when: None,
        line: "web-load-failed",
        field: "error",
        word: None,
    },
    WebLineRow {
        note: NoteKind::Process,
        when: None,
        line: "web-process",
        field: "process",
        word: None,
    },
    WebLineRow {
        note: NoteKind::CloseIgnored,
        when: None,
        line: "web-close-ignored",
        field: "",
        word: None,
    },
    WebLineRow {
        note: NoteKind::Permission,
        when: None,
        line: "web-permission",
        field: "permission",
        word: None,
    },
    WebLineRow {
        note: NoteKind::Cert,
        when: None,
        line: "web-cert",
        field: "error",
        word: None,
    },
    WebLineRow {
        note: NoteKind::Nav,
        when: None,
        line: "web-nav",
        field: "",
        word: None,
    },
    WebLineRow {
        note: NoteKind::Engine,
        when: None,
        line: "web-engine",
        field: "step",
        word: None,
    },
];

/// The diagnostics line of a note of `tab`'s view (`web`, `app` or `mod`): the tab, the view, the site, the site it
/// came from, and the note's fixed words. Sites and words only: a note carries nothing else (rule 110).
pub fn web_line(tab: &str, view: &'static str, note: &WebNote) -> Option<WebLine> {
    let row = WEB_LINES
        .iter()
        .find(|r| r.note == note.kind() && r.when.is_none_or(|w| w == note.word()))?;
    let word = row.word.unwrap_or(note.word());
    let mut fields = vec![
        ("id", DiagValue::Str(tab.to_string())),
        ("view", DiagValue::Str(view.to_string())),
        ("site", DiagValue::Str(note.site().to_string())),
    ];
    if !note.from().is_empty() {
        fields.push(("from", DiagValue::Str(note.from().to_string())));
    }
    if !row.field.is_empty() && !word.is_empty() {
        fields.push((row.field, DiagValue::Str(word.to_string())));
    }
    if let Some(user) = note.by_user() {
        fields.push(("user", DiagValue::Bool(user)));
    }
    if let Some(reason) = note.reason() {
        fields.push(("reason", DiagValue::Str(reason.to_string())));
    }
    if let Some(exit) = note.exit() {
        // A Windows exit code is a DWORD: an NTSTATUS such as 0xC0000005 reads as itself, not as a negative number.
        fields.push(("exit", DiagValue::Num(u64::from(exit as u32))));
    }
    // Rule 1790: the server's status of a failed load, the browser's name for a failed process, a browser step's time.
    if let Some(http) = note.http_status() {
        fields.push(("http", DiagValue::Num(u64::from(http.max(0) as u32))));
    }
    if let Some(what) = note.described_as() {
        fields.push(("described", DiagValue::Str(what.to_string())));
    }
    if let Some(ms) = note.ms() {
        fields.push(("ms", DiagValue::Num(ms)));
    }
    Some(WebLine {
        kind: row.line,
        site: note.site().to_string(),
        detail: word,
        fields,
    })
}

/// Ends the process's web engine, if it is up (only the Mac's outlives its host), and says how long its shutdown took:
/// by the host's `close_all` just before, or here with no host left.
fn end_engine_timed() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        flare_web::host::end_engine();
        flare_web::host::take_engine_end()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

fn epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl WebCtl {
    /// Why an agent call cannot use the tab's page now, or None when it can (rule 1789: why, and for how long).
    fn not_usable(&self, tab: &str, now: u64) -> Option<String> {
        let Some(t) = self.tabs.get(tab) else {
            // The tab has a web panel (the caller checked) but its page is not made: its tab is behind.
            return Some(
                "the page is not made yet (its tab is behind); try again in a moment".into(),
            );
        };
        if let Some((why, missing)) = &t.failed {
            return Some(t.failed_words(why, *missing));
        }
        if !t.ready {
            let secs = now.saturating_sub(t.opened_at) / 1000;
            return Some(format!(
                "the page is not ready yet: the browser is starting ({secs} s); try again in a moment"
            ));
        }
        None
    }
}

impl TabWeb {
    /// What a call on a page that failed answers: the runtime's link, or why the page is not there and what brings it
    /// back.
    fn failed_words(&self, why: &str, missing: bool) -> String {
        if missing {
            format!("the WebView2 Runtime is not installed ({RUNTIME_URL})")
        } else if why.contains("open_page") {
            why.to_string()
        } else if self.lost {
            format!("{why}; open_page opens the page again")
        } else {
            format!("{}: {why}", self.not_shown())
        }
    }

    /// What went wrong when a page did not come up: the web view, or the way to a linked computer before it.
    fn not_shown(&self) -> &'static str {
        if self.remote.as_ref().is_some_and(|r| r.unreached()) {
            "the page could not be shown"
        } else {
            "the web view could not be made"
        }
    }
}

fn runtime_missing_note() -> String {
    format!(
        "Flare shows web pages with the Microsoft Edge WebView2 Runtime, and this PC does not have it. Install it from {RUNTIME_URL}, then open the page again."
    )
}

impl WebCtl {
    pub fn new(post: Post) -> Self {
        Self {
            post,
            dialogs_moved: false,
            live: live::Live::default(),
            factory: None,
            backend: None,
            tabs: HashMap::new(),
            shown_tab: None,
            phase: Phase::Hidden,
            occluded: false,
            resting: false,
            token: 0,
            bounds: None,
            slot_rect: None,
            held_box: None,
            looks: HashMap::new(),
            splitting: false,
            drag_hold: None,
            full: None,
            covers: false,
            window_follows: false,
            covered: None,
            uncovered: None,
            backgrounds: HashMap::new(),
            bars: HashMap::new(),
            bar_clock: 0,
            hold: None,
            keys: Rc::new(KeyState {
                ctx: Cell::new(KeyContext::default()),
                esc: RefCell::new(EscTwice::default()),
                clock: Instant::now(),
                job_active: Cell::new(false),
                agent_keys: Cell::new(false),
                agent_heard: Cell::new(0),
                drawing: Cell::new(false),
            }),
            has_focus: false,
            scripts: HashMap::new(),
            fills: std::collections::HashSet::new(),
            selection_asks: HashMap::new(),
            script_seq: 0,
            call_ids: 0,
            still: None,
            still_token: 0,
            ended_capture: None,
            hwnd: None,
            closed: false,
            cursor: AgentCursor::default(),
            cursor_shell: Box::new(RecordCursor),
            cursor_tab: None,
            cursor_label: String::new(),
            pointer_art: None,
            pointer_pic: None,
            cursor_last: None,
            cursor_client: None,
            glows: HashMap::new(),
            gate: TurnGate::default(),
            border_shell: Box::new(RecordBorder::default()),
            border_tab: None,
            border_up: false,
            border_shown: false,
            border_client: None,
            motion: Rc::new(crate::e2e::animations_enabled),
            scale: 1.0,
            clock_skew: 0,
            #[cfg(test)]
            clock_held: None,
            web_diag: WebDiag::new(crate::diag_ctl::agent_sink()),
            end_engine: end_engine_timed,
            arrows: arrows::Arrows::default(),
            reopens: HashMap::new(),
            remote: remote::Remote::default(),
            #[cfg(any(test, feature = "chat"))]
            chat: chat::ChatView::default(),
        }
    }

    /// What draws the agent's cursor: the real window once Flare's has a handle (never under `--e2e`).
    pub fn set_cursor_shell(&mut self, shell: Box<dyn CursorShell>) {
        self.cursor_shell.hide();
        self.cursor_shell = shell;
        self.cursor_last = None;
        self.update_cursor();
    }

    /// What draws the border round the page while the agent uses it (as [`WebCtl::set_cursor_shell`]).
    pub fn set_border_shell(&mut self, shell: Box<dyn GlowShell>) {
        self.border_shell.hide();
        self.border_shell = shell;
        self.border_up = false;
        self.border_shown = false;
        self.update_cursor();
    }

    /// Where Windows' animation effects switch is read (tests pin it).
    pub fn set_motion(&mut self, f: Rc<dyn Fn() -> bool>) {
        self.motion = f;
    }

    /// How the browser is made (startup; tests hand a stand-in).
    pub fn set_factory(&mut self, f: WebFactory) {
        self.factory = Some(f);
        self.backend = None;
    }

    fn sink(&self) -> Sink {
        let post = std::sync::Arc::clone(&self.post);
        std::sync::Arc::new(move |e| post(UiMsg::Web(WebMsgBox(WebMsg::Event(e)))))
    }

    fn key_filter(&self) -> KeyFilter {
        let keys = Rc::clone(&self.keys);
        let post = std::sync::Arc::clone(&self.post);
        Rc::new(move |k: &KeyPress| {
            if !k.down {
                return false;
            }
            // The agent's own key press is the page's whole business.
            if keys.agent_keys.get() {
                keys.agent_heard.set(keys.agent_heard.get() + 1);
                return false;
            }
            // Escape while the person draws an arrow ends the draw mode, and is not the page's (rule 256).
            if keys.drawing.get() && k.vk == 0x1B && !k.ctrl && !k.shift && !k.alt {
                post(UiMsg::Web(WebMsgBox(WebMsg::DrawCancel)));
                return true;
            }
            // A key of the person's own, while an agent call runs on the page: they have taken over.
            if keys.job_active.get() {
                post(UiMsg::Web(WebMsgBox(WebMsg::UserInput)));
            }
            if k.vk == 0x1B && !k.ctrl && !k.shift && !k.alt {
                // A held Escape is one press: its autorepeats are neither the second Escape nor a reset.
                if k.repeat {
                    return false;
                }
                let now = u64::try_from(keys.clock.elapsed().as_millis()).unwrap_or(u64::MAX);
                return keys.esc.borrow_mut().escape(now);
            }
            keys.esc.borrow_mut().other_key();
            app_takes(k, &keys.ctx.get())
        })
    }

    /// The browser, made now if it is not (None: this build cannot make one).
    fn backend(&mut self) -> Option<&mut Box<dyn WebBackend>> {
        if self.closed {
            return None;
        }
        if self.backend.is_none() {
            let sink = self.sink();
            let filter = self.key_filter();
            #[cfg(any(test, feature = "chat"))]
            let chat_filter = self.chat_key_filter();
            let f = self.factory.as_mut()?;
            let mut b = f(sink);
            b.set_key_filter(filter);
            #[cfg(any(test, feature = "chat"))]
            b.set_chat_key_filter(chat_filter);
            self.backend = Some(b);
        }
        self.backend.as_mut()
    }

    /// How many controllers exist (0 while no web panel is open).
    pub fn controllers(&self) -> usize {
        self.backend.as_ref().map_or(0, |b| b.controllers())
    }

    /// True once the browser object exists (it is made by the first web panel).
    pub fn has_backend(&self) -> bool {
        self.backend.is_some()
    }

    pub fn has_focus(&self) -> bool {
        self.has_focus
    }

    /// Any page of the window has the keyboard: the web panel's or the chat's.
    pub fn any_focus(&self) -> bool {
        // Only what the page said: one that was asked and never answers must not hide the window's own loss.
        #[cfg(any(test, feature = "chat"))]
        if self.chat_said_focus() {
            return true;
        }
        self.has_focus
    }

    pub fn tab_url(&self, tab: &str) -> Option<&str> {
        self.tabs.get(tab).map(|t| t.url.as_str())
    }

    /// Gives the page of the tab's open web panel the keys.
    pub fn focus_page(&mut self, tab: &str) -> bool {
        if !self.tabs.get(tab).is_some_and(|t| t.ready) {
            return false;
        }
        #[cfg(any(test, feature = "chat"))]
        self.chat_yields_to_panel(tab);
        match self.backend() {
            Some(b) => {
                b.focus(tab);
                true
            }
            None => false,
        }
    }

    /// The window gets the keyboard back from the page (a click on the terminal, the chord, Escape).
    pub fn release_focus(&mut self, hwnd: Option<isize>) {
        #[cfg(any(test, feature = "chat"))]
        self.chat_unfocus(hwnd);
        #[cfg(not(windows))]
        let _ = hwnd;
        if !self.has_focus {
            return;
        }
        self.has_focus = false;
        // macOS: the page's view lets the keyboard go (on Windows focusing the window does it).
        if let (Some(tab), Some(b)) = (self.shown_tab.clone(), self.backend.as_mut()) {
            b.blur(&tab);
        }
        #[cfg(windows)]
        if let Some(h) = hwnd {
            // SAFETY: SetFocus on Flare's own live window, from its own thread.
            unsafe {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(h as *mut _);
            }
        }
    }

    /// The window is ending (rule 28): every call still waiting is answered, every view is closed and
    /// the browser's environment is let go now, while the window and the COM apartment are still up,
    /// so no browser callback lands during the teardown. Nothing opens again afterwards.
    pub fn close_all(&mut self) {
        self.closed = true;
        crate::timer_registry::clear(CAPTURE_TIMER);
        crate::timer_registry::clear(AGENT_TIMER);
        self.end_drag_hold();
        for (_, t) in self.tabs.drain() {
            if let Some(p) = t.probe {
                let _ = p
                    .reply
                    .send(Err(CtlError::new(code::UNAVAILABLE, "Flare is closing")));
            }
            if let Some(p) = t.pending {
                let _ = p
                    .reply
                    .send(Err(CtlError::new(code::UNAVAILABLE, "Flare is closing")));
            }
            if let Some(a) = t.agent {
                let _ = a
                    .reply
                    .send(Err(CtlError::new(code::UNAVAILABLE, "Flare is closing")));
            }
        }
        self.remote.tunnels.clear();
        self.keys.job_active.set(false);
        self.keys.agent_keys.set(false);
        self.cursor.hide();
        self.cursor_off();
        self.glows.clear();
        self.border_off();
        self.arrows_off();
        self.backgrounds.clear();
        self.bars.clear();
        #[cfg(any(test, feature = "chat"))]
        self.chat_ends();
        if let Some(mut b) = self.backend.take() {
            b.close_all();
        }
        // A browser kept for reuse or still closing goes with the window (rule 1788).
        flare_web::host::drop_engines();
        // The Mac's engine is the process's and outlives an idle host: it shuts down here even with no host left
        // (rule 1156). Its shutdown time is written into the log now, straight through the gate: a note sent on as a
        // message would land after the log's last line (rule 1964).
        if let Some(ms) = (self.end_engine)() {
            let ended = WebNote::engine("ended", "engine", Some(ms));
            if let Some(line) = web_line("", "web", &ended) {
                self.web_diag.log(line, epoch_ms());
            }
        }
        self.shown_tab = None;
        self.phase = Phase::Hidden;
        self.still = None;
        self.bounds = None;
        self.has_focus = false;
    }

    /// The person's answer to a download question.
    pub fn answer_download(&mut self, id: u64, save: bool) {
        if let Some(b) = self.backend.as_mut() {
            b.answer_download(id, save);
        }
    }

    /// The tab's page cannot be shown: its window is taken off the screen (a page that crashed would
    /// draw its own sad face over the note) and the keyboard goes back to Flare.
    fn fail_view(&mut self, tab: &str) {
        if self.has_focus && self.shown_tab.as_deref() == Some(tab) {
            let hwnd = self.hwnd;
            self.release_focus(hwnd);
        }
        self.hide(tab);
    }

    /// The window is occluded, as a minimised one is too (macOS, rule 1816). The next sync hides the page and the bar.
    /// The one word for both: a "minimised" kept beside it could be left behind by a restore, and the page would stay
    /// at rest in front of the person.
    pub fn set_occluded(&mut self, on: bool) {
        self.occluded = on;
    }

    // ---- the window's properties ---------------------------------------------------------------

    /// Follows the window: opens, moves, shows, hides and closes the tab's browser, and pushes what
    /// the web panel shows into the window's properties. `front` is the front shell tab.
    pub fn sync(
        &mut self,
        app: &AppWindow,
        panels: &PanelCtl,
        front: Option<&str>,
        key_ctx: KeyContext,
    ) {
        self.keys.ctx.set(key_ctx);
        self.hwnd = crate::window::hwnd_of(app);
        self.looks = panels.page_looks();
        // A tab whose web panel is closed (or gone) has no browser.
        let stale: Vec<String> = self
            .tabs
            .keys()
            .filter(|t| panels.page_target(t).is_none())
            .cloned()
            .collect();
        for t in stale {
            self.close_tab(&t);
        }
        // A tab whose panel now shows a different mini-app (or a page where an app was, or the other way
        // round) has a view made for the wrong thing: its page is replaced in the same browser.
        let replaced: Vec<(String, String)> = self
            .tabs
            .iter()
            .filter(|(t, w)| w.app_host.as_deref() != panels.app_spec(t).map(|a| a.host.as_str()))
            .filter_map(|(t, _)| panels.page_target(t).map(|u| (t.clone(), u)))
            .collect();
        for (t, url) in replaced {
            self.replace_tab(&t, &url, panels.app_spec(&t).cloned());
        }
        let front_web = front.filter(|t| panels.page_target(t).is_some());
        if front_web.is_some() && app.get_panel_kind() != 3 {
            // The bar is part of the head of a web panel: the page's rectangle is known only once it is.
            app.set_panel_kind(3);
        }
        if let Some(tab) = front_web {
            // So is the strip over a pop-up: read before it comes or goes, the page's rectangle would be the old one,
            // and a page with a size of its own would be laid out for it once more.
            app.set_panel_web_popup(self.popup_strip_of(tab).into());
        }
        let shown = app.get_panel_shown();
        let overlay = app.get_overlay_open();
        self.splitting = shown && app.get_panel_splitting();
        // A Flare menu or dialog over a page in full screen ends the full screen: the page goes back into its
        // panel (where its still is drawn) and the window back to what it was, not a whole-window frame
        // squashed into the panel's box under the menu.
        if overlay && shown && self.full.is_some() && self.full.as_deref() == front_web {
            self.leave_full();
        }
        let scale = app.get_scale();
        self.scale = scale;
        if let Some(b) = self.backend.as_mut() {
            b.set_scale(f64::from(scale));
        }
        let rect = phys_rect(
            app.get_panel_web_x(),
            app.get_panel_web_y(),
            app.get_panel_web_w(),
            app.get_panel_web_h(),
            scale,
        );
        // A page in full screen covers the whole window while its tab is in front and its panel shows: its
        // rectangle is the window's client area, not the panel's. A tab behind keeps its state, and covers the
        // window again when it comes back to the front.
        self.covers = shown
            && self.full.is_some()
            && self.full.as_deref() == front_web
            && self
                .tabs
                .contains_key(self.full.as_deref().unwrap_or_default());
        let size = slint::ComponentHandle::window(app).size();
        let size = (size.width, size.height);
        if self.covers {
            self.covered = Some(size);
        } else {
            self.covered = None;
            self.uncovered = Some(size);
        }
        // A hold ends once the window has its new size, a Flare overlay opens, or its tab is no longer on screen.
        if let Some((tab, at)) = &self.hold
            && (!shown || overlay || front_web != Some(tab.as_str()) || *at != size)
        {
            self.hold = None;
        }
        let rect = if self.covers || self.hold.is_some() {
            PhysRect {
                x: 0,
                y: 0,
                w: i32::try_from(size.0).unwrap_or(i32::MAX),
                h: i32::try_from(size.1).unwrap_or(i32::MAX),
            }
        } else {
            rect
        };
        if front_web.is_some() && shown && !rect.is_empty() {
            self.slot_rect = Some(rect);
        }

        // The tab in front gets its browser the first time it has a place to be.
        if let (Some(tab), true) = (front_web, shown && !rect.is_empty())
            && !self.tabs.contains_key(tab)
            && let Some(url) = panels.page_target(tab)
        {
            self.open_tab(tab, &url, rect, false, panels.app_spec(tab).cloned());
        }

        // Which tab's window is on the screen.
        let want_tab = front_web.filter(|t| self.tabs.contains_key(*t));
        if self.shown_tab.as_deref() != want_tab {
            if let Some(old) = self.shown_tab.take() {
                // The page that had the keyboard goes out of sight: the window takes it back.
                if self.has_focus {
                    self.release_focus(self.hwnd);
                }
                self.hide(&old);
            }
            self.phase = Phase::Hidden;
            self.drop_still(app);
            self.shown_tab = want_tab.map(str::to_string);
        }
        // A page that failed has its window off the screen: the note is what shows. A linked computer's page that waits
        // for its ssh has none yet.
        let none = |w: &TabWeb| {
            w.failed.is_some()
                || w.remote
                    .as_ref()
                    .is_some_and(remote::RemotePage::has_no_view)
        };
        let want = match &self.shown_tab {
            Some(t) if !self.tabs.get(t).is_some_and(none) => web_show(true, shown, overlay),
            _ => WebShow::Hidden,
        };
        // Rule 1816: a window nobody can see rests its page. A page under a menu is hidden already and keeps its still.
        self.resting = want == WebShow::Live && self.occluded;
        let want = if self.resting { WebShow::Hidden } else { want };
        if let Some(tab) = self.shown_tab.clone() {
            let boxed = self.drag_rect(&tab, rect);
            if self.covers || self.hold.is_some() {
                self.held_box = None;
            } else if !boxed.is_empty() {
                self.held_box = Some((tab.clone(), boxed.w));
            }
            let sized = |c: &Self| c.tabs.get(&tab).is_some_and(|t| t.asked.size.is_some());
            let was_sized = sized(&*self);
            let layout = |c: &Self| c.tabs.get(&tab).map(|t| (t.look.size, t.look.rotated));
            let old_layout = layout(&*self);
            let at = self.fit_page(&tab, boxed);
            let sized = was_sized || sized(&*self);
            if want == WebShow::Still && layout(&*self) != old_layout {
                self.outdate_still(app, &tab);
            }
            // The window follows the slot: only a change is sent.
            if !at.is_empty() && self.bounds.as_ref() != Some(&(tab.clone(), at)) {
                self.bounds = Some((tab.clone(), at));
                let parked = self.tabs.get(&tab).is_some_and(|t| t.parked);
                // No browser is made for it: a linked computer's page that waits has none.
                if let Some(b) = self.backend.as_mut() {
                    if !parked {
                        b.set_bounds(&tab, at);
                    } else if sized {
                        // A parked page stays off the window (it is put back here when it stops being parked), but one
                        // that has, or just had, a size of its own has its new fit's rectangle there too.
                        b.set_bounds(&tab, parked_at(at));
                    }
                }
            }
            self.push_page_box(app, &tab, rect, at);
            self.token += 1;
            let (phase, acts) = step(self.phase, want, self.token);
            self.phase = phase;
            for a in acts {
                self.act(app, &tab, a);
            }
        } else {
            self.bounds = None;
            self.held_box = None;
            self.end_drag_hold();
            app.set_panel_web_sized(false);
        }
        self.refit_behind();
        self.update_parked();
        self.push(app, panels, front_web);
        self.update_cursor();
        self.show_live_frame(app);
    }

    /// Where the page in front goes for the slot `slot`. Only a held splitter changes that: the page keeps its width
    /// (rule 230) until the pointer pauses or the splitter is let go. Anything else ends the hold, so the very next
    /// rectangle sent is the slot's: a release, a cancelled grab, a closed panel, a full-screen page.
    fn drag_rect(&mut self, tab: &str, slot: PhysRect) -> PhysRect {
        if !self.splitting || self.covers || self.hold.is_some() || slot.is_empty() {
            self.end_drag_hold();
            return slot;
        }
        let mut drag = match self.drag_hold.take() {
            Some((t, d)) if t == tab => d,
            _ => DragHold::new(match &self.held_box {
                Some((t, w)) if t == tab => *w,
                _ => slot.w,
            }),
        };
        let (rect, settle) = drag.step(slot);
        self.drag_hold = Some((tab.to_string(), drag));
        match settle {
            DragSettle::Keep => {}
            DragSettle::Cancel => crate::timer_registry::clear(DRAG_TIMER),
            DragSettle::Restart => {
                let post = std::sync::Arc::clone(&self.post);
                crate::timer_registry::set(DRAG_TIMER, DRAG_SETTLE_MS, false, move || {
                    post(UiMsg::Web(WebMsgBox(WebMsg::DragSettled)));
                });
            }
        }
        rect
    }

    // ---- the page's size and colours -------------------------------------------------------------

    /// The box a page that is not in front is laid out in: the panel's as it last was on screen.
    fn last_box(&self) -> PhysRect {
        self.slot_rect.unwrap_or(PhysRect {
            x: 0,
            y: 0,
            w: 800,
            h: 600,
        })
    }

    /// What the tab's page shows with, where it goes in the box `slot` and what the browser is told of it. The size is
    /// off while the page is in full screen: it then has the whole window.
    fn placed(&self, tab: &str, slot: PhysRect) -> (PageLook, PhysRect, PageAsk) {
        // Only a plain web page: the view may still be a mini-app's when the tab's panel has moved on.
        let plain = self.tabs.get(tab).is_some_and(|t| t.app_host.is_none());
        let look = self
            .looks
            .get(tab)
            .copied()
            .filter(|_| plain)
            .unwrap_or_default();
        let whole =
            self.full.as_deref() == Some(tab) || self.hold.as_ref().is_some_and(|(t, _)| t == tab);
        let (rect, laid) = if whole {
            (slot, None)
        } else {
            page_look::place(look, slot, self.scale)
        };
        (look, rect, page_look::ask(look, laid))
    }

    /// Lays the tab's page out for the box `slot`: tells the browser its size and colours when they changed and gives
    /// the page's rectangle, for the caller to send after. A pop-up over the page takes the whole box, and the page
    /// behind it stays as it was laid out.
    fn fit_page(&mut self, tab: &str, slot: PhysRect) -> PhysRect {
        if slot.is_empty() || self.popup_open(tab) {
            return slot;
        }
        let (look, rect, ask) = self.placed(tab, slot);
        let scale = self.scale;
        let Some(t) = self.tabs.get_mut(tab) else {
            return slot;
        };
        let laid_out_anew = (t.look.size, t.look.rotated) != (look.size, look.rotated);
        t.look = look;
        t.look_scale = scale;
        let tell = t.asked != ask;
        t.asked = ask;
        if laid_out_anew {
            // The arrows on the old layout point at nothing now.
            self.arrows_new_doc(tab);
        }
        if tell && let Some(b) = self.backend.as_mut() {
            b.set_page(tab, ask);
        }
        rect
    }

    /// Lays out again the pages that are not in front (or not on screen) whose size or colours were changed, or whose
    /// size of their own was fitted at another window scale or was off for a full screen that has ended since: an agent
    /// looks at them where they are.
    fn refit_behind(&mut self) {
        let scale = self.scale;
        let changed: Vec<(String, PageSize, bool)> = self
            .tabs
            .iter()
            .filter(|(_, t)| t.app_host.is_none() && t.popups.is_empty())
            .filter(|(tab, t)| {
                let look = self.looks.get(*tab).copied().unwrap_or_default();
                let whole = self.full.as_deref() == Some(tab.as_str())
                    || self.hold.as_ref().is_some_and(|(t, _)| t == *tab);
                let sized = look.size != PageSize::Fit && !whole;
                t.look != look
                    || t.asked.size.is_some() != sized
                    || (look.size != PageSize::Fit && t.look_scale != scale)
            })
            .map(|(tab, t)| (tab.clone(), t.look.size, t.parked))
            .collect();
        for (tab, was, parked) in changed {
            let at = self.fit_page(&tab, self.last_box());
            let now = self.tabs.get(&tab).map_or(was, |t| t.look.size);
            if was == PageSize::Fit && now == PageSize::Fit {
                // New colours alone move nothing.
                continue;
            }
            if let Some((_, r)) = self.bounds.as_mut().filter(|(t, _)| *t == tab) {
                *r = at;
            }
            if let Some(b) = self.backend.as_mut() {
                b.set_bounds(&tab, if parked { parked_at(at) } else { at });
            }
        }
    }

    /// Tells the window which part of the panel's box the page takes: its still, its picture (macOS) and the input over
    /// it are there. `slot` is the box as drawn, `at` the page's rectangle.
    fn push_page_box(&self, app: &AppWindow, tab: &str, slot: PhysRect, at: PhysRect) {
        if slot.is_empty() {
            return;
        }
        let sized = self
            .tabs
            .get(tab)
            .is_some_and(|t| t.asked.size.is_some() && t.popups.is_empty());
        if sized {
            let css = |px: i32| px as f32 / self.scale;
            app.set_panel_web_page_x(css(at.x - slot.x));
            app.set_panel_web_page_y(css(at.y - slot.y));
            app.set_panel_web_page_w(css(at.w));
            app.set_panel_web_page_h(css(at.h));
        }
        app.set_panel_web_sized(sized);
    }

    /// How far the tab's page is scaled down to fit its panel (1 when it has no size of its own).
    pub fn page_scale(&self, tab: &str) -> f64 {
        self.tabs
            .get(tab)
            .and_then(|t| t.asked.size)
            .map_or(1.0, |l| l.k)
    }

    /// The splitter is no longer held, or the page it was held for has gone.
    fn end_drag_hold(&mut self) {
        if self.drag_hold.take().is_some() {
            crate::timer_registry::clear(DRAG_TIMER);
        }
    }

    /// Keeps the pages the agent is using while they are not on screen painting, off the window, and puts
    /// each back once it is on screen again or the agent has left it for [`PARK_AWAKE_MS`] (issue #120: a
    /// hidden page paints no frames, so a menu, switch or banner that changes in the page's next frame never
    /// did, and a click looked like it did nothing). The page keeps the panel's size, so nothing reflows.
    fn update_parked(&mut self) {
        let now = self.now_ms();
        // The page in front stays where it is while it is live or its still is being taken: a menu opened over it
        // keeps the page in its panel until the still is there (no blank panel), and the hide that follows hands
        // the keyboard back to the window (a hidden WebView2 gives its focus to its parent; a parked one would
        // keep it, off the screen).
        let on_screen = self
            .shown_tab
            .clone()
            .filter(|_| matches!(self.phase, Phase::Live | Phase::Capturing(_)));
        let moves: Vec<(String, bool)> = self
            .tabs
            .iter_mut()
            .filter_map(|(tab, t)| {
                let want = on_screen.as_deref() != Some(tab.as_str())
                    && t.ready
                    && t.failed.is_none()
                    && (t.agent.is_some() || now < t.awake_until);
                (want != t.parked).then(|| {
                    t.parked = want;
                    (tab.clone(), want)
                })
            })
            .collect();
        if self.tabs.values().any(|t| t.parked) {
            // The agent timer puts the page back when its time is up.
            self.ensure_agent_timer();
        }
        let shown = self.shown_tab.clone();
        let phase = self.phase;
        // Each page's own rectangle: off the window, or back where the window wants it. That is the page in front's in
        // the panel, and any other's own fit in the panel's box (sent again when it comes to the front, since the
        // window's `bounds` are another tab's).
        let slot = self.last_box();
        let moves: Vec<(String, bool, PhysRect)> = moves
            .into_iter()
            .map(|(tab, park)| {
                let at = match &self.bounds {
                    Some((t, r)) if !park && *t == tab => *r,
                    _ => self.fit_page(&tab, slot),
                };
                (tab, park, at)
            })
            .collect();
        // The browser's own file picker only for the person's page on screen (rule 1781).
        self.sync_native_ui();
        let Some(b) = self.backend.as_mut() else {
            return;
        };
        for (tab, park, at) in moves {
            if park {
                b.set_bounds(&tab, parked_at(at));
                b.set_visible(&tab, true);
                continue;
            }
            // Live when it is the page in front, hidden otherwise.
            let front = shown.as_deref() == Some(tab.as_str());
            b.set_bounds(&tab, at);
            b.set_visible(&tab, front && phase == Phase::Live);
        }
    }

    /// Makes the tab's page for the panel's box `slot`: at its own place there and with its own size and colours from
    /// its first load on.
    fn open_tab(
        &mut self,
        tab: &str,
        url: &str,
        slot: PhysRect,
        visible: bool,
        app: Option<AppSpec>,
    ) {
        if self.closed {
            return;
        }
        let opened_at = self.now_ms();
        self.tabs.insert(
            tab.to_string(),
            TabWeb {
                url: url.to_string(),
                going: Some(url.to_string()),
                opened_at,
                app_host: app.as_ref().map(|a| a.host.clone()),
                source: app.as_ref().and_then(|a| a.source.clone()),
                ..TabWeb::default()
            },
        );
        let (look, rect, ask) = self.placed(tab, slot);
        let look_scale = self.scale;
        if let Some(t) = self.tabs.get_mut(tab) {
            t.look = look;
            t.look_scale = look_scale;
            t.asked = ask;
        }
        if app.is_none()
            && let Some(place) = self.place_of(tab)
        {
            self.open_linked(tab, url, place);
            return;
        }
        // A page opened in a turn is dark until the agent acts on it (its own open pulses the glow, `agent_pulse`).
        match self.backend() {
            Some(b) => {
                match app {
                    Some(a) => b.open_app(tab, a, rect, visible),
                    None => b.open(tab, url, rect, visible),
                }
                if ask != PageAsk::default() {
                    b.set_page(tab, ask);
                }
            }
            None => {
                if let Some(t) = self.tabs.get_mut(tab) {
                    t.failed = Some((NO_WEB_VIEW.to_string(), false));
                }
            }
        }
    }

    fn act(&mut self, app: &AppWindow, tab: &str, a: Act) {
        match a {
            Act::Show => {
                if let Some(b) = self.backend() {
                    b.set_visible(tab, true);
                }
            }
            Act::Hide => self.hide(tab),
            Act::Capture(token) => {
                // A page that is busy or hung never answers: the timeout stands in for the answer (a
                // still of nothing), so its window cannot stay on top of the overlay.
                let (post, name) = (std::sync::Arc::clone(&self.post), tab.to_string());
                crate::timer_registry::set(CAPTURE_TIMER, CAPTURE_TIMEOUT_MS, false, move || {
                    post(UiMsg::Web(WebMsgBox(WebMsg::Event(WebEvent::Still {
                        tab: name.clone(),
                        token,
                        png: None,
                    }))));
                });
                if let Some(b) = self.backend() {
                    b.capture_still(tab, token);
                }
            }
            Act::DropStill => self.drop_still(app),
        }
    }

    /// Takes the tab's page off the screen. A parked page is already off the window and keeps painting.
    fn hide(&mut self, tab: &str) {
        if self.tabs.get(tab).is_some_and(|t| t.parked) {
            return;
        }
        if let Some(b) = self.backend.as_mut() {
            b.set_visible(tab, false);
        }
    }

    fn drop_still(&mut self, app: &AppWindow) {
        if self.still.take().is_some() {
            app.set_panel_web_still(Image::default());
        }
        app.set_panel_web_has_still(false);
        self.ended_capture = None;
    }

    /// The page was laid out anew under an open overlay: a picture of the old layout, shown or on its way, does not
    /// fit its new rectangle. The page stays hidden with nothing drawn for it until the overlay closes.
    fn outdate_still(&mut self, app: &AppWindow, tab: &str) {
        match self.phase {
            Phase::Capturing(_) => {
                crate::timer_registry::clear(CAPTURE_TIMER);
                self.hide(tab);
                self.phase = Phase::Still;
            }
            Phase::Still => {}
            Phase::Live | Phase::Hidden => return,
        }
        self.drop_still(app);
        // No capture has token 0, so a decode that ends late is not shown.
        self.still_token = 0;
    }

    /// Pushes what the web panel shows. Only the front tab's web panel owns the window's `panel-*`
    /// properties; a front tab with any other panel leaves them to `PanelCtl`.
    fn push(&mut self, app: &AppWindow, panels: &PanelCtl, front_web: Option<&str>) {
        let Some(tab) = front_web else {
            if app.get_panel_kind() == 3 {
                app.set_panel_kind(0);
                app.set_panel_title("".into());
                app.set_panel_note("".into());
            }
            app.set_panel_web_app(false);
            app.set_panel_web_url("".into());
            app.set_panel_web_loading(false);
            app.set_panel_web_can_back(false);
            app.set_panel_web_can_forward(false);
            app.set_panel_web_missing_runtime(false);
            app.set_panel_web_popup("".into());
            return;
        };
        let target = panels.page_target(tab).unwrap_or_default();
        let t = self.tabs.get(tab);
        let url = t.map_or(target.as_str(), |t| {
            if t.url.is_empty() {
                target.as_str()
            } else {
                t.url.as_str()
            }
        });
        // A mini-app is named by the agent's title (its page's own is not the panel's name).
        let title = if panels.is_app(tab) {
            panels.snap(tab).map(|s| s.title).unwrap_or_default()
        } else {
            t.map(|t| t.title.as_str())
                .filter(|s| !s.is_empty())
                .map_or_else(|| host_label(url), str::to_string)
        };
        app.set_panel_kind(3);
        app.set_panel_web_app(panels.is_app(tab));
        app.set_panel_title(title.into());
        app.set_panel_sub(t.map_or("", |t| t.notice.as_str()).into());
        let (note, missing) = match t.and_then(|t| t.failed.as_ref()) {
            Some((_, true)) => (runtime_missing_note(), true),
            Some((why, false)) => (format!("The page could not be shown: {why}"), false),
            None => (String::new(), false),
        };
        app.set_panel_note(note.into());
        app.set_panel_web_missing_runtime(missing);
        app.set_panel_web_url(url.into());
        app.set_panel_web_loading(t.is_some_and(|t| t.loading));
        app.set_panel_web_can_back(t.is_some_and(|t| t.can_back));
        app.set_panel_web_can_forward(t.is_some_and(|t| t.can_forward));
        app.set_panel_web_popup(self.popup_strip_of(tab).into());
    }

    /// The strip over the tab's pop-up ("" with none): its height is taken from the page's box, so the pop-up sits
    /// below it (rule 249).
    fn popup_strip_of(&self, tab: &str) -> String {
        self.tabs
            .get(tab)
            .and_then(|t| t.popups.last())
            .map(|site| popup_strip(site))
            .unwrap_or_default()
    }

    /// Forgets what is known of the tab's page and answers every call that waited on it. True when the
    /// tab had a page (its browser view is the caller's to close).
    fn forget_tab(&mut self, tab: &str) -> bool {
        self.arrows_tab_gone(tab);
        // Its page's dialogs are let go (the window's dialog follows at its next refresh).
        self.drop_dialogs(tab);
        let Some(t) = self.tabs.remove(tab) else {
            return false;
        };
        // A page opened here later starts with no file picker of the browser's own, as `TabWeb::native_ok` does (the
        // agent may be the one that opens it, rule 1781).
        if t.native_ok
            && let Some(b) = self.backend.as_mut()
        {
            b.allow_native_ui(tab, false);
        }
        // Kept, not removed: the browser may still answer, and that answer has to be dropped here too.
        for ask in self.selection_asks.values_mut() {
            if ask.tab == tab {
                ask.doc = NO_DOC;
            }
        }
        if self.full.as_deref() == Some(tab) {
            self.full = None;
        }
        if self.hold.as_ref().is_some_and(|(t, _)| t == tab) {
            self.hold = None;
        }
        if self.drag_hold.as_ref().is_some_and(|(t, _)| t == tab) {
            self.end_drag_hold();
        }
        if self.cursor_tab.as_deref() == Some(tab) {
            self.cursor.hide();
            self.cursor_off();
        }
        self.glows.remove(tab);
        self.gate.forget(tab);
        if self.border_tab.as_deref() == Some(tab) {
            self.border_off();
        }
        if let Some(p) = t.probe {
            let _ = p.reply.send(Err(CtlError::new(
                code::UNAVAILABLE,
                "the panel was closed before the diagram was drawn",
            )));
        }
        if let Some(p) = t.pending {
            let _ = p.reply.send(Err(CtlError::new(
                code::UNAVAILABLE,
                "the page was closed before it finished loading",
            )));
        }
        if let Some(a) = t.agent {
            let _ = a.reply.send(Err(CtlError::new(
                code::UNAVAILABLE,
                "the page was closed while the call was running",
            )));
        }
        self.refresh_key_flags();
        true
    }

    /// The tab's panel now shows something of another kind (a mini-app where a page was, another
    /// mini-app, a page where an app was): its page is replaced in the same browser. The browser view is
    /// not closed here (the host swaps it itself and keeps its environment, so a mini-app updated again
    /// and again does not restart the browser), but everything known of the old page goes and the
    /// window's phase starts again for the new one. Only an app's view on a remote tab is closed here: the page after
    /// it can wait for ssh, or have no browser at all, and nothing else would take the app off the screen.
    pub fn replace_tab(&mut self, tab: &str, url: &str, app: Option<AppSpec>) {
        let app_goes = app.is_none()
            && self.place_of(tab).is_some()
            && self.tabs.get(tab).is_some_and(|t| t.app_host.is_some());
        if self.shown_tab.as_deref() == Some(tab) && self.has_focus {
            let hwnd = self.hwnd;
            self.release_focus(hwnd);
            self.hide(tab);
        }
        self.forget_tab(tab);
        if self.shown_tab.as_deref() == Some(tab) {
            self.shown_tab = None;
            self.phase = Phase::Hidden;
            self.still = None;
            crate::timer_registry::clear(CAPTURE_TIMER);
        }
        if app_goes && let Some(b) = self.backend.as_mut() {
            b.close(tab);
        }
        self.open_tab(tab, url, self.last_box(), false, app);
    }

    /// Frees the tab's browser.
    pub fn close_tab(&mut self, tab: &str) {
        // The page that has the keyboard is closed under it: Windows would leave the focus nowhere
        // (every key then goes to the active window as a system key and the terminal types nothing).
        // The window takes it back first, and the window comes off the screen before it is closed.
        if self.shown_tab.as_deref() == Some(tab) && self.has_focus {
            let hwnd = self.hwnd;
            self.release_focus(hwnd);
            self.hide(tab);
        }
        if self.forget_tab(tab)
            && let Some(b) = self.backend.as_mut()
        {
            b.close(tab);
        }
        if self.shown_tab.as_deref() == Some(tab) {
            self.shown_tab = None;
            self.phase = Phase::Hidden;
            self.still = None;
            crate::timer_registry::clear(CAPTURE_TIMER);
        }
        if self.tabs.is_empty() {
            // No web panel is open: the browser goes (it is made again by the next one), unless a plugin's
            // background page still runs in it.
            self.has_focus = false;
            self.bounds = None;
            self.drop_idle_backend();
        }
    }

    /// The browser goes when no view of any kind is left in it.
    fn drop_idle_backend(&mut self) {
        #[cfg(any(test, feature = "chat"))]
        if !self.chat_idle() {
            return;
        }
        if self.tabs.is_empty() && self.backgrounds.is_empty() && self.bars.is_empty() {
            self.backend = None;
        }
    }

    // ---- plugins' bars ------------------------------------------------------------------------------------------

    /// Makes the bar views agree with the bars the tabs show (`wanted`) and puts the front tab's on screen in the
    /// window's bar row (its rectangle is the layout's `bar-web-*`), hidden while a Flare overlay is open or the grid is
    /// not in front, or while nobody can see the window (rule 1816). A view is made the first time its tab is in front
    /// with a bar (lazily), hidden while its tab is behind, closed when its tab no longer shows that plugin's bar, and
    /// an older one behind is closed past
    /// [`crate::plugin_bar::LIVE_PER_PLUGIN`] a plugin and past [`crate::plugin_bar::MAX_VIEWS`] plugin views in all.
    /// Only a change is sent to the browser.
    pub fn sync_bars(
        &mut self,
        app: &AppWindow,
        wanted: &[BarWant],
        front: Option<&str>,
    ) -> Vec<BarChange> {
        let mut out = Vec::new();
        let stale: Vec<String> = self
            .bars
            .iter()
            .filter(|(t, v)| !wanted.iter().any(|w| w.tab == **t && w.plugin == v.plugin))
            .map(|(t, _)| t.clone())
            .collect();
        for t in stale {
            if let Some(c) = self.close_bar(&t) {
                out.push(c);
            }
        }
        let scale = app.get_scale();
        let rect = phys_rect(
            app.get_bar_web_x(),
            app.get_bar_web_y(),
            app.get_bar_web_w(),
            app.get_bar_web_h(),
            scale,
        );
        let on_screen =
            app.get_bar_shown() && !app.get_overlay_open() && !rect.is_empty() && !self.occluded;
        let shown = front
            .filter(|_| on_screen)
            .and_then(|t| wanted.iter().find(|w| w.tab == t));
        if let Some(w) = shown
            && !self.bars.contains_key(&w.tab)
            && !self.closed
        {
            self.bars.insert(
                w.tab.clone(),
                BarView {
                    plugin: w.plugin.clone(),
                    host: w.spec.host.clone(),
                    started_nav: None,
                    visible: true,
                    bounds: Some(rect),
                    seen: 0,
                },
            );
            match self.backend() {
                Some(b) => {
                    b.open_view(&flare_web::Slot::bar(&w.tab), w.spec.clone(), rect, true);
                    out.push(BarChange::Opened {
                        tab: w.tab.clone(),
                        plugin: w.plugin.clone(),
                    });
                }
                None => {
                    self.bars.remove(&w.tab);
                }
            }
        }
        let shown_tab = shown.map(|w| w.tab.clone());
        if shown_tab.is_some() {
            self.bar_clock += 1;
        }
        let clock = self.bar_clock;
        let mut acts: Vec<(String, Option<bool>, Option<PhysRect>)> = Vec::new();
        for (t, v) in &mut self.bars {
            let visible = shown_tab.as_deref() == Some(t.as_str());
            let vis = (v.visible != visible).then_some(visible);
            v.visible = visible;
            let bounds = (visible && v.bounds != Some(rect)).then_some(rect);
            if bounds.is_some() {
                v.bounds = Some(rect);
            }
            if visible {
                v.seen = clock;
            }
            if vis.is_some() || bounds.is_some() {
                acts.push((t.clone(), vis, bounds));
            }
        }
        if let Some(b) = self.backend.as_mut() {
            for (t, vis, bounds) in acts {
                let slot = flare_web::Slot::bar(&t);
                // Moved before it shows, so it never flashes at its old place.
                if let Some(r) = bounds {
                    b.set_view_bounds(&slot, r);
                }
                if let Some(v) = vis {
                    b.set_view_visible(&slot, v);
                }
            }
        }
        let live: Vec<(String, String, u64)> = self
            .bars
            .iter()
            .map(|(t, v)| (t.clone(), v.plugin.clone(), v.seen))
            .collect();
        for t in crate::plugin_bar::surplus(&live, shown_tab.as_deref()) {
            if let Some(c) = self.close_bar(&t) {
                out.push(c);
            }
        }
        // Then the total of every plugin view (design 13): the panels of mods and plugins and the background pages
        // stay, an older bar behind goes.
        let live: Vec<(String, String, u64)> = self
            .bars
            .iter()
            .map(|(t, v)| (t.clone(), v.plugin.clone(), v.seen))
            .collect();
        for t in
            crate::plugin_bar::over_total(&live, shown_tab.as_deref(), self.other_plugin_views())
        {
            if let Some(c) = self.close_bar(&t) {
                out.push(c);
            }
        }
        if self.bars.is_empty() && !out.is_empty() {
            self.drop_idle_backend();
        }
        out
    }

    /// The plugin views that are not bars: the tabs whose panel shows a mod's or a plugin's page, and the background
    /// pages.
    fn other_plugin_views(&self) -> usize {
        let panels = self
            .tabs
            .values()
            .filter(|t| {
                t.app_host
                    .as_deref()
                    .is_some_and(|h| flare_surfaces::modview::mod_of_host(h).is_some())
            })
            .count();
        panels + self.backgrounds.len()
    }

    /// Closes the tab's bar view, if it has one.
    fn close_bar(&mut self, tab: &str) -> Option<BarChange> {
        let v = self.bars.remove(tab)?;
        if let Some(b) = self.backend.as_mut() {
            b.close_view(&flare_web::Slot::bar(tab));
        }
        Some(BarChange::Closed {
            tab: tab.to_string(),
            plugin: v.plugin,
        })
    }

    /// Speaks to the tab's bar page (its bridge's `message` event).
    pub fn post_to_bar(&mut self, tab: &str, json: &str) {
        if self.bars.contains_key(tab)
            && let Some(b) = self.backend.as_mut()
        {
            b.post_to_view(&flare_web::Slot::bar(tab), json);
        }
    }

    /// The tabs whose bar has a view, sorted, with the plugin and whether it is on screen.
    pub fn bar_views(&self) -> Vec<(String, String, bool)> {
        let mut v: Vec<(String, String, bool)> = self
            .bars
            .iter()
            .map(|(t, b)| (t.clone(), b.plugin.clone(), b.visible))
            .collect();
        v.sort();
        v
    }

    /// What a bar page's view said, for the window: its messages, its load and its end. The keyboard it took by a
    /// click goes back to the window at once (a bar never keeps it); anything else of it is nobody's business.
    fn on_bar_event(&mut self, tab: &str, e: WebEvent) -> Option<WebOut> {
        let v = self.bars.get_mut(tab)?;
        let plugin = v.plugin.clone();
        match e {
            WebEvent::Loading { nav, .. } => {
                v.started_nav = Some(nav);
                Some(WebOut::BarPage {
                    tab: tab.to_string(),
                    plugin,
                    ready: false,
                })
            }
            WebEvent::Loaded { ok, nav, .. } if v.started_nav == Some(nav) => Some(if ok {
                WebOut::BarPage {
                    tab: tab.to_string(),
                    plugin,
                    ready: true,
                }
            } else {
                self.close_bar(tab);
                WebOut::BarLost {
                    tab: tab.to_string(),
                    plugin,
                }
            }),
            WebEvent::Failed { .. } | WebEvent::Gone { .. } => {
                self.close_bar(tab);
                Some(WebOut::BarLost {
                    tab: tab.to_string(),
                    plugin,
                })
            }
            WebEvent::ModMessage { host, json, .. } if host == v.host => Some(WebOut::BarMessage {
                tab: tab.to_string(),
                plugin,
                json,
            }),
            WebEvent::Focus { has: true, .. } => {
                // macOS: phase 5 of the port plan gives the keyboard back to the window.
                #[cfg(windows)]
                if let Some(h) = self.hwnd {
                    // SAFETY: SetFocus on Flare's own live window, from its own thread.
                    unsafe {
                        windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(h as *mut _);
                    }
                }
                None
            }
            _ => None,
        }
    }

    // ---- plugins' background pages ------------------------------------------------------------------------------

    /// Opens the plugin's background page: a hidden view in the plugins' browser and the plugin's own profile, tied
    /// to no tab, sealed as a background page by the host. A page it already has is opened again (a restart).
    pub fn open_background(&mut self, plugin: &str, spec: AppSpec) {
        if self.closed {
            return;
        }
        self.backgrounds.insert(
            plugin.to_string(),
            BgView {
                host: spec.host.clone(),
                started_nav: None,
            },
        );
        let slot = flare_web::Slot::background(plugin);
        match self.backend() {
            Some(b) => b.open_view(&slot, spec, PhysRect::default(), false),
            None => {
                self.backgrounds.remove(plugin);
            }
        }
    }

    /// Closes the plugin's background page, if it has one.
    pub fn close_background(&mut self, plugin: &str) {
        self.close_background_keeping(plugin, false);
    }

    /// [`WebCtl::close_background`]; `keep` holds on to the browser even when no view is left (the page is opened
    /// again right after).
    pub fn close_background_keeping(&mut self, plugin: &str, keep: bool) {
        if self.backgrounds.remove(plugin).is_some()
            && let Some(b) = self.backend.as_mut()
        {
            b.close_view(&flare_web::Slot::background(plugin));
        }
        if !keep {
            self.drop_idle_backend();
        }
    }

    /// Speaks to the plugin's background page (its bridge's `message` event).
    pub fn post_to_background(&mut self, plugin: &str, json: &str) {
        if self.backgrounds.contains_key(plugin)
            && let Some(b) = self.backend.as_mut()
        {
            b.post_to_view(&flare_web::Slot::background(plugin), json);
        }
    }

    /// The plugins whose background page has a view, sorted.
    pub fn background_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = self.backgrounds.keys().cloned().collect();
        v.sort();
        v
    }

    /// Forgets the plugin's background page and closes its view, as `close_bar` does for a bar. A failed load or a
    /// crashed page leaves the view in the host, and `close_background_keeping` closes only a page it still knows,
    /// so without this the hidden view stayed while anything else kept the browser up (rule 1355). The browser
    /// itself is let go by `close_background_keeping` when the plugin's end is handled.
    fn drop_background_view(&mut self, plugin: &str) {
        if self.backgrounds.remove(plugin).is_some()
            && let Some(b) = self.backend.as_mut()
        {
            b.close_view(&flare_web::Slot::background(plugin));
        }
    }

    /// What a background page's view said, for the window: its messages, its load and its end. Anything else of
    /// it (a title, a focus) is nobody's business.
    fn on_background_event(&mut self, plugin: &str, e: WebEvent) -> Option<WebOut> {
        let v = self.backgrounds.get_mut(plugin)?;
        match e {
            WebEvent::Loading { nav, .. } => {
                v.started_nav = Some(nav);
                Some(WebOut::BgPage {
                    plugin: plugin.to_string(),
                    ready: false,
                })
            }
            // Only the load of the navigation that began counts (a refused one ends with a failed load too).
            WebEvent::Loaded { ok, nav, .. } if v.started_nav == Some(nav) => Some(if ok {
                WebOut::BgPage {
                    plugin: plugin.to_string(),
                    ready: true,
                }
            } else {
                self.drop_background_view(plugin);
                WebOut::BgLost {
                    plugin: plugin.to_string(),
                }
            }),
            WebEvent::Failed { .. } | WebEvent::Gone { .. } => {
                self.drop_background_view(plugin);
                Some(WebOut::BgLost {
                    plugin: plugin.to_string(),
                })
            }
            WebEvent::ModMessage { host, json, .. } if host == v.host => Some(WebOut::BgMessage {
                plugin: plugin.to_string(),
                json,
            }),
            _ => None,
        }
    }

    // ---- what the user and the channel ask ---------------------------------------------------------

    /// A page whose renderer died (not one that could never start) is let go, so the next sync makes it
    /// again at the panel's address. True when there was one: the caller refreshes. Without this the dead
    /// page stayed, hidden behind its note, still driven by Reload and the address bar.
    pub fn recover(&mut self, tab: &str) -> bool {
        let lost = self
            .tabs
            .get(tab)
            .and_then(|t| t.failed.as_ref())
            .is_some_and(|(_, missing)| !missing);
        if lost {
            self.close_tab(tab);
        }
        lost
    }

    /// The address field was submitted: an address opens, anything else is a Google search
    /// ([`web::address_or_search`]). The error is the words to show.
    pub fn submit(&mut self, tab: &str, text: &str) -> Result<String, UrlError> {
        let url = web::address_or_search(text)?;
        self.go_to(tab, &url);
        Ok(url)
    }

    /// Sends the tab's page to `url` (already normalised). Never while a pop-up is open over it (rule 251): the
    /// pop-up's link back is to the page as it is.
    pub fn go_to(&mut self, tab: &str, url: &str) {
        if self.popup_open(tab) {
            return;
        }
        if let Some(t) = self.tabs.get_mut(tab) {
            t.notice.clear();
            t.url = url.to_string();
            t.going = Some(url.to_string());
        }
        if self.go_linked(tab, url) {
            return;
        }
        if self.tabs.contains_key(tab)
            && let Some(b) = self.backend()
        {
            b.navigate(tab, url);
        }
    }

    /// A line for the header: why the last thing asked of the page did not happen.
    pub fn notice(&mut self, tab: &str, text: &str) {
        if let Some(t) = self.tabs.get_mut(tab) {
            t.notice = text.to_string();
        }
    }

    /// The window moved or changed size or monitor: every live page is told where its parent is now.
    pub fn parent_moved(&mut self) {
        if !self.tabs.is_empty()
            && let Some(b) = self.backend.as_mut()
        {
            b.parent_moved();
        }
        self.update_cursor();
    }

    /// A step through the page's history, a reload or a stop. Never while a pop-up is open over it (rule 251).
    pub fn nav(&mut self, tab: &str, nav: Nav) {
        if self.popup_open(tab) || self.step_linked(tab, nav) {
            return;
        }
        if let Some(b) = self.backend.as_mut() {
            b.go(tab, nav);
        }
    }

    pub fn can_go(&self, tab: &str, nav: Nav) -> bool {
        self.tabs.get(tab).is_some_and(|t| match nav {
            Nav::Back => t.can_back,
            Nav::Forward => t.can_forward,
            Nav::Reload | Nav::Stop => true,
        })
    }

    /// A channel call waits for the tab's next finished navigation. A call that was waiting is told
    /// it was replaced.
    pub fn wait_for_load(
        &mut self,
        tab: &str,
        reply: Sender<Result<Value, CtlError>>,
        deadline: Instant,
        url: &str,
        agent: Option<String>,
    ) {
        self.wait_for_load_then(tab, reply, deadline, url, false, agent);
    }

    /// [`WebCtl::wait_for_load`], and for a `diagram` the answer is the page's own word on whether the
    /// drawing worked (its error text when it did not), asked once the page has loaded.
    pub fn wait_for_load_then(
        &mut self,
        tab: &str,
        reply: Sender<Result<Value, CtlError>>,
        deadline: Instant,
        url: &str,
        diagram: bool,
        agent: Option<String>,
    ) {
        let Some(t) = self.tabs.get_mut(tab) else {
            let _ = reply.send(Err(CtlError::new(
                code::UNAVAILABLE,
                "there is no web page in this tab",
            )));
            return;
        };
        let pending = Pending {
            reply,
            deadline,
            url: url.to_string(),
            nav: None,
            diagram,
            from: t.url.clone(),
            told: None,
            agent,
        };
        if let Some(old) = t.pending.replace(pending) {
            let _ = old.reply.send(Err(CtlError::new(
                code::UNAVAILABLE,
                "another call sent the page somewhere else",
            )));
        }
        t.last = None;
    }

    /// The tab has a browser that is up (or on its way) and has not failed.
    /// A page in full screen covers the window now (its tab in front, its panel shown): the window is to be full
    /// screen while it holds.
    pub fn covers_window(&self) -> bool {
        self.covers
    }

    /// The page in full screen is asked to leave it, and is treated as having left at once (its own word that it
    /// has is then nothing new). The window goes back with the next sync.
    pub fn leave_full(&mut self) {
        let Some(tab) = self.full.take() else { return };
        self.covers = false;
        self.hold = None;
        self.bounds = None;
        if let Some(b) = self.backend() {
            // Id 0 is no script anyone waits for.
            b.run_script(
                &tab,
                0,
                "document.fullscreenElement && document.exitFullscreen(); 0",
            );
        }
    }

    /// The app made the window full screen for the page (true), or it was full screen already (false).
    pub fn set_window_follows(&mut self, on: bool) {
        self.window_follows = on;
    }

    pub fn has_tab(&self, tab: &str) -> bool {
        self.tabs.contains_key(tab)
    }

    /// A pop-up is open over the tab's page (rule 250: the agent's input calls wait for the person).
    pub fn popup_open(&self, tab: &str) -> bool {
        self.tabs.get(tab).is_some_and(|t| !t.popups.is_empty())
    }

    /// The strip's Close: the pop-up on top of the tab's page closes and the next one down, or the page, shows again.
    pub fn close_popup(&mut self, tab: &str) {
        if self.popup_open(tab)
            && let Some(b) = self.backend.as_mut()
        {
            b.close_popup(tab);
        }
    }

    /// Makes the browser of a tab that is behind, hidden, because an agent call needs its page (only the
    /// front tab gets one otherwise). It takes the place of the last page shown, and is put right when its
    /// tab comes to the front.
    pub fn ensure_hidden(&mut self, tab: &str, url: &str, app: Option<AppSpec>) {
        if self.closed || self.tabs.contains_key(tab) {
            return;
        }
        self.open_tab(tab, url, self.last_box(), false, app);
    }

    /// The page of `tab` was sent to a link the person clicked (`url` as the link gave it). Kept only while the browser
    /// is still starting, which can fail after this. Never for a remote tab: its failure is a line in the panel.
    pub fn link_sent(&mut self, tab: &str, url: &str) {
        if let Some(t) = (self.tabs.get_mut(tab)).filter(|t| !t.ready && t.remote.is_none()) {
            t.link = Some(url.to_string());
        }
    }

    /// What the line of [`WebCtl::failure`] starts with for a call whose page did not come up.
    pub fn not_shown(&self, tab: &str) -> &'static str {
        self.tabs
            .get(tab)
            .map_or("the web view could not be made", TabWeb::not_shown)
    }

    pub fn failure(&self, tab: &str) -> Option<(String, bool)> {
        self.tabs.get(tab).and_then(|t| t.failed.clone())
    }

    /// What the tab's page is, for a call that has nothing to wait for.
    pub fn snapshot(&self, tab: &str) -> Settled {
        self.tabs.get(tab).map_or(
            Settled {
                url: String::new(),
                title: String::new(),
                loaded: false,
                status: String::new(),
            },
            |t| Settled {
                url: t.url.clone(),
                title: t.title.clone(),
                loaded: !t.loading,
                status: String::new(),
            },
        )
    }

    // ---- the agent (stage 4) ---------------------------------------------------------------------------

    fn now_ms(&self) -> u64 {
        #[cfg(test)]
        if let Some(at) = self.clock_held {
            return at.saturating_add(self.clock_skew);
        }
        u64::try_from(self.keys.clock.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .saturating_add(self.clock_skew)
    }

    /// Moves the agent's clock on by `ms` (a test's glide, hold and fade pass without waiting).
    #[cfg(test)]
    pub fn skip_clock(&mut self, ms: u64) {
        self.clock_skew += ms;
    }

    /// Stops the agent's clock: from here only `skip_clock` moves it, so a slow PC sees the same picture as a fast one.
    #[cfg(test)]
    pub fn hold_clock(&mut self) {
        self.clock_held = Some(self.now_ms().saturating_sub(self.clock_skew));
    }

    /// Who is using the tab's page, in words (`web.state`): while an agent call runs on it and for a moment after.
    pub fn using_text(&self, tab: &str) -> String {
        let Some(t) = self.tabs.get(tab) else {
            return String::new();
        };
        if let Some(a) = &t.agent {
            return using_words(&a.label);
        }
        match &t.hold {
            Some((label, until)) if self.now_ms() < *until => using_words(label),
            _ => String::new(),
        }
    }

    /// True while an agent call runs on any page.
    pub fn agent_busy(&self) -> bool {
        self.tabs.values().any(|t| t.agent.is_some())
    }

    /// The operation of the agent call on the tab's page, if one runs.
    pub fn agent_op(&self, tab: &str) -> Option<&'static str> {
        self.tabs.get(tab)?.agent.as_ref().map(|a| a.job.op())
    }

    /// How many element names the agent's last look left on the tab's page (for the e2e).
    pub fn agent_refs(&self, tab: &str) -> usize {
        self.tabs.get(tab).map_or(0, |t| t.refs.len())
    }

    /// How many keys the hook heard while the agent's own press was in flight (for the e2e).
    pub fn agent_keys_heard(&self) -> u32 {
        self.keys.agent_heard.get()
    }

    /// How many agent calls run, how many holds are on and whether the person draws an arrow: when this is the same
    /// before and after a message, the window's properties need no new sync (a DevTools answer or a timer turn alone).
    pub fn agent_shape(&self) -> (usize, usize, bool) {
        (
            self.tabs.values().filter(|t| t.agent.is_some()).count(),
            self.tabs.values().filter(|t| t.hold.is_some()).count(),
            self.arrows.drawing_any(),
        )
    }

    fn refresh_key_flags(&self) {
        self.keys.job_active.set(self.agent_busy());
        self.keys.agent_keys.set(
            self.tabs
                .values()
                .any(|t| t.agent.as_ref().is_some_and(|a| a.job.op() == "press")),
        );
    }

    fn ensure_agent_timer(&self) {
        if crate::timer_registry::running(AGENT_TIMER) {
            return;
        }
        let post = std::sync::Arc::clone(&self.post);
        crate::timer_registry::set(AGENT_TIMER, AGENT_TICK_MS, true, move || {
            post(UiMsg::Web(WebMsgBox(WebMsg::AgentTick)));
        });
    }

    /// An agent call on the tab's page (`browser.look`, `click`, ...). The answer goes to `reply` when the
    /// work is done, the person takes over, the deadline passes or the page goes. `label` names the agent
    /// for `web.state` and the cursor's tag.
    pub fn start_agent(
        &mut self,
        tab: &str,
        op: AgentOp,
        label: &str,
        reply: Sender<Result<Value, CtlError>>,
        cancel: CancelFlag,
    ) {
        let say = |m: &str| {
            let _ = reply.send(Err(CtlError::new(code::UNAVAILABLE, m.to_string())));
        };
        let now = self.now_ms();
        // The cursor is drawn only where `cursor_on` lets it (the page live in front, its place known):
        // elsewhere nothing waits for its glide. With animation effects off nothing glides or fades.
        let on_screen = self.cursor_on(tab);
        let still = !(self.motion)();
        self.cursor.set_still(still);
        // A dialog on the page: the call answers it, or is told about it, at once (rule 1781).
        if self.agent_meets_dialog(tab, &op, &reply) {
            return;
        }
        // Control+P and Control+Shift+P open the browser's print window, which nothing could answer (rule 1781).
        if dialogs::prints(&op) {
            say(dialogs::PRINT_AGENT);
            return;
        }
        if let Some(why) = self.not_usable(tab, now) {
            say(&why);
            return;
        }
        let Some(t) = self.tabs.get_mut(tab) else {
            return;
        };
        if t.agent.is_some() {
            say(AGENT_RUNS);
            return;
        }
        // A pop-up (a card's check, a sign-in) is the person's: the agent cannot reach it, and acting on the page
        // behind it would act unseen (rule 250). Reading still works.
        if !t.popups.is_empty() && agent_acts(&op) {
            say(POPUP_OPEN);
            return;
        }
        // A page that is not on screen (its tab is behind, a Flare menu covers it) paints nothing, so no
        // picture of it can be taken; its list can.
        let op = match op {
            AgentOp::Look { .. } => AgentOp::Look {
                // Only a page that is painting has a picture: not one collapsed, covered by a menu or
                // in a minimized window (each would wait out the whole picture budget).
                // A page behind a pop-up is hidden too: its list is read, never the pop-up (rule 250).
                // One that only rests (rule 1816) paints for this call, so it still has its picture.
                picture: self.shown_tab.as_deref() == Some(tab)
                    && (self.resting || matches!(self.phase, Phase::Live | Phase::Capturing(_)))
                    && !self.hwnd.is_some_and(window_minimized)
                    && t.popups.is_empty(),
            },
            other => other,
        };
        let (job, out) = Job::start(op, &t.refs, now, &mut Ids(&mut self.call_ids));
        let Some(mut job) = job else {
            // Refused before it began (a bad ref, a bad point): nothing was sent to the page.
            if let JobOut::Done(r) = out {
                let _ = reply.send(r.map_err(ctl_error));
            }
            return;
        };
        // The longest glide until the cursor says how long this one is (`drive`).
        job.set_glide_ms(if on_screen && !still { GLIDE_MAX_MS } else { 0 });
        t.agent = Some(AgentCall {
            job,
            reply,
            label: label.to_string(),
            doc: t.doc,
            cancel,
        });
        t.hold = None;
        flush_button_edges();
        self.refresh_key_flags();
        // The call is part of a turn (one starts if none is on), and the glow grows while it runs.
        self.glow_request(tab, now, false);
        self.ensure_agent_timer();
        // A page that is not on screen paints while the agent works on it (issue #120).
        self.update_parked();
        self.drive(tab, out);
    }

    /// Carries out what a job asked, and moves the cursor to where it acts: the job's events wait as long
    /// as the cursor's glide takes.
    fn drive(&mut self, tab: &str, out: JobOut) {
        let now = self.now_ms();
        let mut out = out;
        let point = self
            .tabs
            .get_mut(tab)
            .and_then(|t| t.agent.as_mut())
            .and_then(|a| a.job.take_point().map(|p| (p, a.label.clone())));
        if let Some((p, label)) = point {
            let mut glide = 0;
            if self.cursor_on(tab) {
                if self.cursor_tab.as_deref() != Some(tab) {
                    self.cursor.hide();
                }
                self.cursor_tab = Some(tab.to_string());
                self.cursor_label = label;
                glide = self.cursor.point(p, now);
            }
            if let Some(a) = self.tabs.get_mut(tab).and_then(|t| t.agent.as_mut())
                && a.job.glide_for(glide, now)
                && out == JobOut::Idle
            {
                // No glide after all: the held events go now.
                out = a.job.on_tick(now, &mut Ids(&mut self.call_ids));
            }
        }
        match out {
            JobOut::Idle => {}
            JobOut::Calls(calls) => {
                for c in calls {
                    // A button going down ripples at the tip.
                    if c.method == "Input.dispatchMouseEvent"
                        && c.params["type"] == "mousePressed"
                        && self.cursor_tab.as_deref() == Some(tab)
                    {
                        self.cursor.press(now);
                    }
                    let params = c.params.to_string();
                    if let Some(b) = self.backend.as_mut() {
                        b.cdp(tab, c.id, &c.method, &params);
                    }
                }
            }
            JobOut::Done(r) => self.finish_agent(tab, r),
        }
        self.update_cursor();
    }

    /// Can the cursor be drawn over the tab's page: in front, live (no still for a menu), the window not
    /// minimised, its place known.
    fn cursor_on(&self, tab: &str) -> bool {
        self.shown_tab.as_deref() == Some(tab)
            && self.phase == Phase::Live
            && !self.hwnd.is_some_and(window_minimized)
            && self
                .bounds
                .as_ref()
                .is_some_and(|(t, r)| t == tab && !r.is_empty())
    }

    /// The cursor's window comes off the screen (its state is the caller's).
    fn cursor_off(&mut self) {
        if self.cursor_last.take().is_some() {
            self.cursor_shell.hide();
        }
        self.cursor_client = None;
        if !self.cursor.shown() {
            self.cursor_tab = None;
        }
    }

    /// The glow's windows come off the screen (the turn's state stays).
    fn border_off(&mut self) {
        if std::mem::take(&mut self.border_up) {
            self.border_shell.hide();
        }
        self.border_shown = false;
        self.border_client = None;
        self.border_tab = None;
    }

    /// Seconds on the agent's clock, the glow's.
    fn glow_now(now_ms: u64) -> f64 {
        now_ms as f64 / 1000.0
    }

    /// A browser call on the tab's page (`instant`: one answered at once, navigate or open): the glow comes in (the
    /// turn's first call lights it, Max 2026-12-09; with no turn on, one starts), and it grows while the call runs, or
    /// pulses for a moment.
    fn glow_request(&mut self, tab: &str, now: u64, instant: bool) {
        self.gate.act(tab, now);
        if let Some(t) = self.tabs.get_mut(tab) {
            t.agent_at = Some(now);
        }
        let reduced = !(self.motion)();
        let busy = self.tabs.get(tab).is_some_and(|t| t.agent.is_some());
        let s = Self::glow_now(now);
        let g = self
            .glows
            .entry(tab.to_string())
            .or_insert_with(|| TurnGlow {
                glow: Glow::new(reduced),
                look: None,
            });
        g.glow.set_reduced(reduced);
        g.glow.request(s, instant);
        g.look = g.glow.frame(s, busy);
    }

    /// `browser.open` or `browser.navigate` reached the tab's page: the glow pulses (a turn starts if none is on).
    pub fn agent_pulse(&mut self, tab: &str) {
        let now = self.now_ms();
        self.glow_request(tab, now, true);
        self.ensure_agent_timer();
        self.update_cursor();
    }

    /// A download that starts now is the agent's: its turn is using the page, or did so a moment ago (rule 2233).
    pub fn agent_downloads(&self, tab: &str) -> bool {
        let now = self.now_ms();
        self.glows.get(tab).is_some_and(|g| g.glow.on())
            || (self.tabs.get(tab).and_then(|t| t.agent_at))
                .is_some_and(|at| now.saturating_sub(at) < AGENT_DOWNLOAD_MS)
    }

    /// `browser_state` from the agent: a look at the panel, not an action on the page. It pulses a glow already on
    /// and never lights a dark one (Max, 2026-12-09: the turn has to act on the page).
    pub fn agent_glance(&mut self, tab: &str) {
        if self.glows.get(tab).is_some_and(|g| g.glow.on()) {
            self.agent_pulse(tab);
        }
    }

    /// The tabs whose agent is in a turn, as the hub says (the prompt to the stop). Max, 2026-12-09: a turn starts
    /// dark (a glow still on from a call with no turn leaves), its first browser call on the page lights the glow
    /// ([`WebCtl::glow_request`]), and the stop takes it out. Only the changes count.
    pub fn set_turns(&mut self, turns: &Turns) {
        let now = self.now_ms();
        let change = self.gate.set(now, turns);
        if change == Default::default() {
            return;
        }
        let s = Self::glow_now(now);
        for tab in &change.ended {
            if let Some(g) = self.glows.get_mut(tab) {
                g.glow.turn_stop(s, "stop");
            }
        }
        let reduced = !(self.motion)();
        for tab in &change.began {
            if self.gate.lit(tab, now) {
                // The turn has already acted (it is back after a gap, or its call came just before the prompt).
                let g = self.glows.entry(tab.clone()).or_insert_with(|| TurnGlow {
                    glow: Glow::new(reduced),
                    look: None,
                });
                g.glow.turn_start(s);
            } else if let Some(g) = self.glows.get_mut(tab) {
                g.glow.turn_stop(s, "turn");
            }
        }
        self.step_glows(now);
        if self.glows.values().any(|g| g.glow.visible()) {
            self.ensure_agent_timer();
        }
        self.update_cursor();
    }

    /// One frame of every tab's glow: each moves on (grown while its tab's call runs); a glow that is gone is let go,
    /// and the pointer goes with its turn.
    fn step_glows(&mut self, now: u64) {
        let s = Self::glow_now(now);
        // A turn held after it left the hub's set with no stop said ends when its hold runs out.
        for tab in self.gate.expire(now) {
            if let Some(g) = self.glows.get_mut(&tab) {
                g.glow.turn_stop(s, "stop");
            }
        }
        let mut gone = Vec::new();
        for (tab, g) in self.glows.iter_mut() {
            // A turn the hooks still say is on does not end for a minute with no browser call (the agent may code for
            // longer); the idle end is for a turn no hook tells of.
            if self.gate.in_turn(tab, now) && g.glow.on() {
                g.glow.turn_start(s);
            }
            let busy = self.tabs.get(tab).is_some_and(|t| t.agent.is_some());
            g.look = g.glow.frame(s, busy);
            if g.look.is_none() {
                gone.push(tab.clone());
            }
        }
        for tab in gone {
            self.glows.remove(&tab);
        }
        if let Some(t) = &self.cursor_tab
            && !self.glows.get(t).is_some_and(|g| g.glow.on())
        {
            self.cursor.hide();
        }
    }

    /// Is the agent using the tab's page: a call on it, or the hold after one.
    fn agent_active(&self, tab: &str, now: u64) -> bool {
        self.tabs.get(tab).is_some_and(|t| {
            t.agent.is_some() || t.hold.as_ref().is_some_and(|(_, until)| now < *until)
        })
    }

    /// Draws the glow round the page in front for its tab's turn, a new frame of it each tick (Flare Browser's
    /// look); off the screen while the page is not live in front or the splitter is held.
    fn update_border(&mut self, now: u64) {
        let place = match (&self.shown_tab, &self.bounds) {
            (Some(t), Some((bt, r))) if t == bt && self.cursor_on(t) => Some((t.clone(), *r)),
            _ => None,
        };
        let Some((tab, rect)) = place else {
            self.border_off();
            return;
        };
        let Some(look) = self.glows.get(&tab).and_then(|g| g.look) else {
            self.border_off();
            return;
        };
        if self.splitting {
            // The person is moving the splitter: a glow painted for every step would cost the drag its frames. It is
            // back, at the page's new size, once the splitter is let go and the size settles.
            self.border_off();
            return;
        }
        let (ox, oy) = self.hwnd.map_or((0, 0), client_origin);
        self.border_up = true;
        let shown = self.border_shell.frame(
            (ox + rect.x, oy + rect.y),
            (rect.w, rect.h),
            self.scale,
            &look,
            Self::glow_now(now),
        );
        self.border_shown = shown;
        self.border_client = shown.then_some(rect);
        self.border_tab = Some(tab);
    }

    /// Draws the pointer as it is now, where the page is now, cut to the page; a frame that is the same as the last is
    /// not drawn again. It shows while its tab's turn is on.
    fn update_cursor(&mut self) {
        let now = self.now_ms();
        // A glow that rested while its page was out of sight moves again once the page is back in front, caught up
        // to the clock first (a turn that ended meanwhile is not drawn for one frame).
        if self.glow_needs_tick() && !crate::timer_registry::running(AGENT_TIMER) {
            self.step_glows(now);
            self.ensure_agent_timer();
        }
        self.update_arrows();
        self.update_border(now);
        let place = match &self.cursor_tab {
            Some(t) if self.cursor_on(t) && self.glows.get(t).is_some_and(|g| g.glow.on()) => {
                self.bounds.as_ref().map(|(t, r)| (t.clone(), *r))
            }
            _ => None,
        };
        let Some((_, rect)) = place else {
            self.cursor_off();
            return;
        };
        let Some(f) = self.cursor.frame(now) else {
            self.cursor_off();
            return;
        };
        // CSS pixels of the viewport onto the page's rectangle (its zoom included), then onto the screen.
        let dx = (f.at.x * f64::from(rect.w) / f.at.vp_w.max(1.0)).round() as i32;
        let dy = (f.at.y * f64::from(rect.h) / f.at.vp_h.max(1.0)).round() as i32;
        let (cx, cy) = (rect.x + dx, rect.y + dy);
        self.cursor_client = Some((cx, cy));
        let scale = self.scale;
        let tag = cursor_tag(&self.cursor_label);
        if self
            .pointer_art
            .as_ref()
            .is_none_or(|(b, t, _, _)| *b != scale.to_bits() || *t != tag)
        {
            let arrow = agent_glow::arrow(scale);
            let chip = label_bubble(scale, &tag);
            self.pointer_art = Some((scale.to_bits(), tag, arrow, chip));
            self.pointer_pic = None;
            self.cursor_last = None;
        }
        // The ripples in 60 steps each: as smooth as the frames, and an unchanged step is not drawn again.
        let steps: Vec<u32> = f
            .ripples
            .iter()
            .map(|k| (k.clamp(0.0, 1.0) * 60.0).round() as u32)
            .collect();
        if self
            .pointer_pic
            .as_ref()
            .is_none_or(|(s, _, _)| *s != steps)
        {
            let Some((_, _, arrow, chip)) = self.pointer_art.as_ref() else {
                return;
            };
            let ks: Vec<f64> = steps.iter().map(|s| f64::from(*s) / 60.0).collect();
            let (pic, tip) = agent_glow::pointer_pic_with(scale, arrow, chip.as_ref(), &ks);
            self.pointer_pic = Some((steps.clone(), pic, tip));
        }
        let Some((_, pic, tip)) = self.pointer_pic.as_ref() else {
            return;
        };
        // The picture's corner from the page's corner, and the part of it inside the page (the pointer near an edge
        // would show over the terminal panel or outside the window).
        let rel = (dx - tip.0, dy - tip.1);
        let Some(crop) = agent_glow::clip_to_area(rel, (pic.w, pic.h), (rect.w, rect.h)) else {
            if self.cursor_last.take().is_some() {
                self.cursor_shell.hide();
            }
            return;
        };
        let (ox, oy) = self.hwnd.map_or((0, 0), client_origin);
        let (sx, sy) = (ox + cx, oy + cy);
        let key = ((sx, sy), crop, steps);
        if self.cursor_last.as_ref() == Some(&key) {
            return;
        }
        let part = pic.crop(crop.0, crop.1, crop.2, crop.3);
        let bmp = CursorBitmap::from_pic(part, (tip.0 - crop.0, tip.1 - crop.1));
        let shown = self.cursor_shell.show_at(sx, sy, &bmp, 255);
        self.cursor_last = shown.then_some(key);
    }

    /// The agent's pointer as the e2e reads it: drawn or not, its tip in client pixels, its tag, how many presses it
    /// showed and points it went to, and the glow round the page (drawn or not, its rectangle in client pixels, its
    /// opacity and level 0..255, whether the turn is on, how many turns began and why the last one ended).
    pub fn cursor_probe(&self) -> Value {
        let rec = flare_win::agent_cursor::recorded();
        let brec = flare_win::agent_cursor::recorded_border();
        let tab = self.shown_tab.as_deref().unwrap_or_default();
        let g = self.glows.get(tab);
        let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        json!({
            "shown": self.cursor_last.is_some(),
            "client": self.cursor_client.map(|(x, y)| json!([x, y])),
            "tag": self.cursor_tab.as_ref().map(|_| cursor_tag(&self.cursor_label)),
            "presses": self.cursor.presses(),
            "moves": self.cursor.moves(),
            "recorded": {"shown": rec.shown, "x": rec.x, "y": rec.y, "alpha": rec.alpha, "draws": rec.draws},
            "border": {
                "shown": self.border_shown,
                "client": self.border_client.map(|r| json!([r.x, r.y, r.w, r.h])),
                "alpha": g.and_then(|g| g.look).map(|l| byte(l.opacity)),
                "level": g.and_then(|g| g.look).map(|l| byte(l.level)),
                "on": g.is_some_and(|g| g.glow.on()),
                "turns": g.map_or(0, |g| g.glow.turns()),
                "ended": g.map(|g| g.glow.ended()),
                "recorded": {"shown": brec.shown, "w": brec.w, "h": brec.h, "alpha": brec.alpha, "level": brec.level, "draws": brec.draws},
                "windows": self.border_shell.facts(),
            },
        })
    }

    /// The call is over: its answer is sent, a look's element names are kept, the hold keeps the glow and cursor a moment.
    fn finish_agent(&mut self, tab: &str, result: Result<Value, JobError>) {
        let now = self.now_ms();
        let Some(t) = self.tabs.get_mut(tab) else {
            return;
        };
        let Some(mut a) = t.agent.take() else {
            return;
        };
        // The names of a look are kept only when the page is still the document the look read (a
        // navigation that began meanwhile has cleared them already, and they belong to the old page).
        if let Some(refs) = a.job.take_refs()
            && a.doc == t.doc
        {
            t.refs = refs;
        }
        // A press the call was cut short in is let go of, so the page does not think a button is held (and the
        // element a refused click held for its hit test goes too).
        if result.is_err() {
            for c in a.job.release_calls(&mut Ids(&mut self.call_ids)) {
                if let Some(b) = self.backend.as_mut() {
                    b.cdp(tab, c.id, &c.method, &c.params.to_string());
                }
            }
        }
        let interrupted = matches!(&result, Err(e) if e.fail == Fail::Interrupted);
        if interrupted {
            // The page is the person's now: what the agent last saw may no longer be there.
            t.refs = RefMap::default();
            t.hold = None;
            if self.cursor_tab.as_deref() == Some(tab) {
                self.cursor.hide();
            }
            t.agent_owns_until = 0;
        } else {
            t.hold = Some((a.label.clone(), now + AGENT_HOLD_MS));
            t.agent_owns_until = now + dialogs::AGENT_OWNS_MS;
            t.agent_label = Some(a.label.clone());
        }
        // What the page does next (in its next frames) still happens if it is not on screen.
        t.awake_until = now + PARK_AWAKE_MS;
        // A look gets the person's arrow, once (rule 255).
        let mut result = result;
        if a.job.op() == "look"
            && let Ok(v) = result.as_mut()
        {
            // A navigation that has not committed: the look read the old document, and says where the page is going.
            if let Some(to) = self
                .tabs
                .get(tab)
                .and_then(|t| t.going.clone())
                .filter(|to| v["url"].as_str() != Some(to.as_str()))
                && let Some(o) = v.as_object_mut()
            {
                o.insert("navigating_to".into(), Value::String(to));
            }
            self.look_gets_arrow(tab, v);
            // What Flare kept from the page meanwhile (rule 1781), once.
            if let Some(note) = self.tabs.get_mut(tab).and_then(|t| t.agent_note.take())
                && let Some(o) = v.as_object_mut()
            {
                o.insert("flare_note".into(), json!(note));
            }
        }
        let _ = a.reply.send(result.map_err(ctl_error));
        self.refresh_key_flags();
    }

    /// The person pressed a key or a button in the page in front: an agent call there ends, `interrupted`.
    pub fn user_input(&mut self) {
        let Some(tab) = self.shown_tab.clone() else {
            return;
        };
        if self.tabs.get(&tab).is_some_and(|t| t.agent.is_some()) {
            self.finish_agent(&tab, Err(Job::interrupted()));
        } else if let Some(t) = self.tabs.get_mut(&tab) {
            t.hold = None;
        }
        // A dialog held for the agent is the person's now (rule 1781).
        self.person_takes_dialogs(&tab);
        // The person's own input takes the pointer and the agent's arrow away at once, and ends the hold. The turn's
        // glow stays (Flare Browser's: only the turn's end takes it), back at rest now that no call runs; the pointer
        // comes in again with the agent's next call.
        self.arrows_user_input(&tab);
        if self.cursor_tab.as_deref() == Some(tab.as_str()) {
            self.cursor.hide();
        }
        self.update_cursor();
        self.sync_native_ui();
    }

    /// One turn of the agent timer. False when nothing is left for it to watch.
    fn agent_tick(&mut self) -> bool {
        let now = self.now_ms();
        // The person's mouse: a button down over the page in front while the agent is working there. Not while
        // the splitter is held: the page's edge trails the pointer, which is then over the page with its button
        // down, and resizing the panel is not taking the page over.
        if let (Some(hwnd), Some((tab, rect)), false) =
            (self.hwnd, self.bounds.clone(), self.splitting)
            && self.tabs.get(&tab).is_some_and(|t| t.agent.is_some())
            && self.shown_tab.as_deref() == Some(tab.as_str())
            && self.phase == Phase::Live
            && real_button_down_over(hwnd, &rect)
        {
            self.user_input();
        }
        // The person's keyboard: a key typed while the page has the keys and the agent is working in it.
        if self.has_focus
            && let Some(tab) = self.shown_tab.clone()
            && self.tabs.get(&tab).is_some_and(|t| t.agent.is_some())
            && self.phase == Phase::Live
            && real_key_pressed()
        {
            self.user_input();
        }
        // The person's click or key on a page frozen by a dialog held for the agent: it is the person's to answer.
        if let (Some(hwnd), Some((tab, rect)), false) =
            (self.hwnd, self.bounds.clone(), self.splitting)
            && self
                .tabs
                .get(&tab)
                .is_some_and(|t| t.agent.is_none() && t.dialogs.first().is_some_and(|d| d.agent))
            && self.shown_tab.as_deref() == Some(tab.as_str())
            && self.phase == Phase::Live
            && (real_button_down_over(hwnd, &rect) || (self.has_focus && real_key_pressed()))
        {
            self.user_input();
        }
        // A call whose client has gone (a cancel, a dropped connection) ends here: a press it was cut short in is
        // let go of, and later calls on this page do not wait behind it.
        let abandoned: Vec<String> = self
            .tabs
            .iter()
            .filter(|(_, t)| t.agent.as_ref().is_some_and(|a| a.cancel.is_set()))
            .map(|(k, _)| k.clone())
            .collect();
        for tab in abandoned {
            self.finish_agent(&tab, Err(Job::cancelled()));
        }
        let busy: Vec<String> = self
            .tabs
            .iter()
            .filter(|(_, t)| t.agent.is_some())
            .map(|(k, _)| k.clone())
            .collect();
        for tab in busy {
            let out = self.tabs.get_mut(&tab).and_then(|t| {
                t.agent
                    .as_mut()
                    .map(|a| a.job.on_tick(now, &mut Ids(&mut self.call_ids)))
            });
            if let Some(out) = out {
                self.drive(&tab, out);
            }
        }
        for t in self.tabs.values_mut() {
            if t.hold.as_ref().is_some_and(|(_, until)| now >= *until) {
                t.hold = None;
            }
        }
        self.arrows_tick(now);
        let dialogs = self.dialogs_tick(now);
        self.update_parked();
        self.step_glows(now);
        self.update_cursor();
        dialogs
            || self.agent_busy()
            || self.arrows_busy()
            || self.tabs.values().any(|t| t.hold.is_some() || t.parked)
            || self.cursor.needs_tick(now)
            || self.glow_needs_tick()
    }

    /// Does a glow need the timer: the one of the page in front while it can be drawn (live, the window not
    /// minimised, the splitter not held), or one still fading out. A glow out of sight rests: its model works the
    /// frame out from the clock, so it catches up when its page is back in front (`update_cursor` starts the timer
    /// again then). A long turn with Flare minimised or the page behind no longer wakes the UI thread every frame.
    fn glow_needs_tick(&self) -> bool {
        let front = self
            .shown_tab
            .as_deref()
            .is_some_and(|t| !self.splitting && self.cursor_on(t) && self.glows.contains_key(t));
        front
            || self
                .glows
                .values()
                .any(|g| !g.glow.on() && g.glow.visible())
    }

    /// A DevTools call answered.
    fn on_cdp(&mut self, tab: &str, id: u64, result: Result<String, String>) {
        let now = self.now_ms();
        let Some(t) = self.tabs.get_mut(tab) else {
            return;
        };
        // A look reports the document the page shows, not an address it is still on its way to (rule 1789).
        let url = if t.committed.is_empty() {
            t.url.clone()
        } else {
            t.committed.clone()
        };
        let title = t.title.clone();
        let Some(a) = t.agent.as_mut() else {
            return;
        };
        let page = Page {
            url: &url,
            title: &title,
        };
        let out = a
            .job
            .on_reply(id, result, page, now, &mut Ids(&mut self.call_ids));
        self.drive(tab, out);
    }

    // ---- the e2e's seams -------------------------------------------------------------------------------

    /// Sets the browser's zoom of the tab's page (the e2e's seam).
    pub fn set_zoom(&mut self, tab: &str, factor: f64) {
        if let Some(b) = self.backend() {
            b.set_zoom(tab, factor);
        }
    }

    /// Starts a script in the tab's page; the answer is read with [`WebCtl::script_result`].
    pub fn start_script(&mut self, tab: &str, js: &str) -> u64 {
        self.script_seq += 1;
        let id = self.script_seq;
        self.scripts.remove(&id);
        match self.backend() {
            Some(b) => b.run_script(tab, id, js),
            None => {
                self.scripts.insert(id, Err("no web view".to_string()));
            }
        }
        id
    }

    /// Runs a plugin's fill script in the tab's page (the `fill` permission). Its answer comes back as
    /// [`WebOut::Filled`] with the id given here; None when there is no browser to run it in.
    pub fn start_fill(&mut self, tab: &str, js: &str) -> Option<u64> {
        if !self.tabs.contains_key(tab) || self.backend().is_none() {
            return None;
        }
        self.script_seq += 1;
        let id = self.script_seq;
        self.fills.insert(id);
        if let Some(b) = self.backend() {
            b.run_script(tab, id, js);
        }
        Some(id)
    }

    /// The quiet context (rule 1268): reads the selection of the tab's page; the answer comes back as
    /// [`WebOut::AskSelection`] with the id this returns, or not at all if the page navigates first. None when there is
    /// no page to ask.
    pub fn ask_selection(&mut self, tab: &str) -> Option<u64> {
        let doc = self.tabs.get(tab).map(|t| t.doc)?;
        self.backend()?;
        self.script_seq += 1;
        let id = self.script_seq;
        self.selection_asks.insert(
            id,
            SelectionAsk {
                tab: tab.to_string(),
                doc,
            },
        );
        if let Some(b) = self.backend() {
            b.run_script(tab, id, crate::ask_agent::SELECTION_SCRIPT);
        }
        Some(id)
    }

    /// The page answered a selection read. Only the document the read was made on is believed, and the source is the
    /// address that document gave with its text: `t.url` is already the next page's from the moment a navigation
    /// starts, while the old page still shows and answers. The page reference comes from that same answer, never from
    /// the tab's address or title, and only on a plain web page. A plain page whose answer is not in the script's shape
    /// names no page, so it is a failed read.
    fn selection_answered(
        &self,
        id: u64,
        ask: SelectionAsk,
        result: Result<String, String>,
    ) -> Option<WebOut> {
        let t = self.tabs.get(&ask.tab).filter(|t| t.doc == ask.doc)?;
        let plain = t.app_host.is_none();
        let (answer, result) = match result.map(|json| crate::ask_agent::page_answer(&json)) {
            Ok(Some(a)) if plain && a.address.is_empty() => {
                (None, Err("the page gave no address".to_string()))
            }
            Ok(Some(a)) => {
                let text = a.text.clone();
                (Some(a), Ok(text))
            }
            Ok(None) => (None, Err("the answer is too long".to_string())),
            Err(why) => (None, Err(why)),
        };
        // A markdown view: the file the page was made from.
        let file = t.source.clone();
        let page = answer
            .filter(|_| plain && file.is_none())
            .map(|a| crate::ask_agent::PageRef {
                address: a.address,
                title: a.title,
            });
        Some(WebOut::AskSelection {
            id,
            file,
            page,
            result,
        })
    }

    /// Where the person's kept arrow is on the tab's page, for the quiet context (rule 1268): the markdown file a view
    /// was made from, else the page's address and title (a plain page), else a page Flare made. None when no arrow is
    /// kept: none was drawn, a look saw it, the page moved on or its time ran out.
    pub fn kept_arrow_place(&self, tab: &str) -> Option<KeptArrowPlace> {
        let now = self.now_ms();
        let t = self.tabs.get(tab)?;
        t.user_arrow.as_ref().filter(|u| u.kept_on(t.doc, now))?;
        Some(if let Some(file) = &t.source {
            KeptArrowPlace::File(file.clone())
        } else if t.app_host.is_none() {
            KeptArrowPlace::Page {
                title: t.title.clone(),
                url: t.url.clone(),
            }
        } else {
            KeptArrowPlace::Other
        })
    }

    /// The tab's browser shows a plain web page: not a page Flare made (a mini-app or a mod's page) and not a markdown
    /// view's page.
    pub fn is_plain_page(&self, tab: &str) -> bool {
        self.tabs
            .get(tab)
            .is_some_and(|t| t.app_host.is_none() && t.source.is_none())
    }

    /// The answer of the latest script started, None while it runs.
    pub fn script_latest(&self) -> Option<Result<String, String>> {
        self.scripts.get(&self.script_seq).cloned()
    }

    pub fn probe(&self, tab: &str) -> Option<flare_web::ControllerProbe> {
        self.backend.as_ref().and_then(|b| b.probe(tab))
    }

    pub fn phase_name(&self) -> &'static str {
        match self.phase {
            Phase::Hidden => "hidden",
            Phase::Live => "live",
            Phase::Capturing(_) => "capturing",
            Phase::Still => "still",
        }
    }

    /// The tabs that have a browser, sorted.
    pub fn tab_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = self.tabs.keys().cloned().collect();
        v.sort();
        v
    }

    pub fn shown_tab(&self) -> Option<&str> {
        self.shown_tab.as_deref()
    }

    pub fn has_still(&self) -> bool {
        self.still.is_some()
    }

    // ---- the browser's messages --------------------------------------------------------------------------

    pub fn on_msg(&mut self, app: &AppWindow, msg: WebMsg) -> Vec<WebOut> {
        let mut out = self.on_msg_inner(app, msg);
        // A dialog held for the agent went to the person: the window shows it (rule 1781).
        if std::mem::take(&mut self.dialogs_moved) {
            out.push(WebOut::PageDialog);
        }
        out
    }

    fn on_msg_inner(&mut self, app: &AppWindow, msg: WebMsg) -> Vec<WebOut> {
        match msg {
            WebMsg::Event(e) => self.on_event(app, e),
            WebMsg::Decoded { tab, token, image } => {
                if self.shown_tab.as_deref() != Some(tab.as_str()) {
                    return vec![];
                }
                // The window was already hidden by the capture's answer; the picture now fills its place.
                if self.phase == Phase::Still
                    && token == self.still_token
                    && let Some(buf) = image
                {
                    let img = Image::from_rgba8(buf);
                    app.set_panel_web_still(img.clone());
                    app.set_panel_web_has_still(true);
                    self.still = Some(img);
                }
                vec![]
            }
            WebMsg::UserInput => {
                self.user_input();
                vec![]
            }
            WebMsg::AgentTick => {
                if !self.agent_tick() {
                    crate::timer_registry::clear(AGENT_TIMER);
                }
                vec![]
            }
            // The sync that follows every message sends the new width.
            WebMsg::DragSettled => {
                if let Some((_, d)) = self.drag_hold.as_mut() {
                    d.settle();
                }
                vec![]
            }
            WebMsg::DoorOpen { tab, token, result } => self.on_door(tab, token, result),
            WebMsg::DiagTick => {
                self.web_diag.tick(epoch_ms());
                self.arm_diag_timer();
                vec![]
            }
            WebMsg::DrawCancel => {
                self.cancel_draw();
                vec![]
            }
            #[cfg(any(test, feature = "chat"))]
            WebMsg::ChatStill { token, image } => {
                self.on_chat_still(app, token, image);
                vec![]
            }
            #[cfg(any(test, feature = "chat"))]
            WebMsg::ChatStartOver => {
                self.on_chat_start_over();
                vec![]
            }
            #[cfg(any(test, feature = "chat"))]
            WebMsg::ChatBack => {
                self.on_chat_back();
                vec![]
            }
            #[cfg(any(test, feature = "chat"))]
            WebMsg::ChatPaste { id, text } => {
                self.chat_paste_read(id, &text);
                vec![]
            }
            #[cfg(any(test, feature = "chat"))]
            WebMsg::ChatSettle => vec![],
        }
    }

    /// Writes a view's note to the diagnostics log through the gate (rule 247). A tab's panel is the web panel, or a
    /// mini-app (`app`) or a mod's page (`mod`) shown in it; a plugin's bar or background page is a `mod`.
    fn log_note(&mut self, e: &WebEvent) {
        let (tab, note, view) = match e {
            WebEvent::Note { tab, note } => {
                let view = match self.tabs.get(tab).and_then(|t| t.app_host.as_deref()) {
                    Some(h) if flare_surfaces::modview::mod_of_host(h).is_some() => "mod",
                    Some(_) => "app",
                    None => "web",
                };
                (tab, note, view)
            }
            WebEvent::View { slot, event } => match &**event {
                WebEvent::Note { tab, note } if slot.kind == flare_web::ViewKind::Chat => {
                    (tab, note, "chat")
                }
                WebEvent::Note { tab, note } => (tab, note, "mod"),
                _ => return,
            },
            _ => return,
        };
        if let Some(line) = web_line(tab, view, note) {
            self.web_diag.log(line, epoch_ms());
            self.arm_diag_timer();
        }
    }

    /// Starts the gate's timer for its next held line, if it holds one.
    fn arm_diag_timer(&self) {
        let Some(due) = self.web_diag.next_due() else {
            return;
        };
        let post = std::sync::Arc::clone(&self.post);
        let wait = due.saturating_sub(epoch_ms()).max(1);
        crate::timer_registry::set(DIAG_TIMER, wait, false, move || {
            post(UiMsg::Web(WebMsgBox(WebMsg::DiagTick)));
        });
    }

    /// The tab's view shows a mod's page (stage 8).
    fn is_mod_tab(&self, tab: &str) -> bool {
        self.tabs
            .get(tab)
            .and_then(|t| t.app_host.as_deref())
            .is_some_and(|h| flare_surfaces::modview::mod_of_host(h).is_some())
    }

    /// Speaks to a mod's page: `json` is delivered to its bridge. Nothing happens for a tab with no such page.
    pub fn post_message(&mut self, tab: &str, json: &str) {
        if self.is_mod_tab(tab)
            && let Some(b) = self.backend.as_mut()
        {
            b.post_message(tab, json);
        }
    }

    /// The mod page's own state, told to the window after the event is handled (the tab is read before the
    /// event can drop it).
    fn mod_note(&self, e: &WebEvent) -> Option<WebOut> {
        match e {
            WebEvent::Loading { tab, .. } if self.is_mod_tab(tab) => Some(WebOut::ModPage {
                tab: tab.clone(),
                ready: false,
            }),
            // Only the load of a navigation the host allowed counts: a navigation it cancelled (a link out of the
            // mod's own host) still ends with a failed load, and the page that is open is untouched by it.
            WebEvent::Loaded { tab, ok, nav, .. }
                if self.is_mod_tab(tab)
                    && self.tabs.get(tab).and_then(|t| t.started_nav) == Some(*nav) =>
            {
                Some(WebOut::ModPage {
                    tab: tab.clone(),
                    ready: *ok,
                })
            }
            WebEvent::Failed { tab, .. } | WebEvent::Gone { tab, .. } if self.is_mod_tab(tab) => {
                Some(WebOut::ModLost { tab: tab.clone() })
            }
            _ => None,
        }
    }

    fn on_event(&mut self, app: &AppWindow, e: WebEvent) -> Vec<WebOut> {
        let mut out = Vec::new();
        self.log_note(&e);
        let mod_note = self.mod_note(&e);
        // Set when a diagram page has loaded: the question to put to it once the borrow of the tab ends.
        let mut diagram_ask: Option<DiagramAsk> = None;
        match e {
            WebEvent::Pump => {
                if let Some(b) = self.backend.as_mut() {
                    b.pump();
                } else {
                    // No host is left to let go of a browser kept or closing past its time (rule 1788).
                    let _ = flare_web::host::sweep_engines();
                }
                // A backend that draws off screen (macOS) painted in its turn; Windows has no picture.
                self.show_live_frame(app);
            }
            WebEvent::Runtime(r) => {
                if let Some(b) = self.backend.as_mut() {
                    b.runtime_checked(r);
                }
            }
            WebEvent::Ready { tab } => {
                if let Some(t) = self.tabs.get_mut(&tab) {
                    t.ready = true;
                    t.failed = None;
                    t.link = None;
                }
                out.push(WebOut::Changed);
            }
            WebEvent::Failed {
                tab,
                why,
                missing_runtime,
            } => self.on_failed(&mut out, tab, why, missing_runtime),
            WebEvent::Loading { tab, url, nav } => self.on_loading(tab, url, nav),
            WebEvent::Loaded {
                tab,
                url,
                ok,
                status,
                nav,
            } => diagram_ask = self.on_loaded(&mut out, tab, url, ok, status, nav),
            WebEvent::Url { tab, url } => self.on_url(&mut out, tab, url),
            WebEvent::SameDocument { tab, url } => self.on_same_document(&mut out, tab, url),
            WebEvent::Download {
                tab,
                id,
                file,
                host,
            } => {
                // A download of a page that is not here any more is not asked about.
                if self.tabs.contains_key(&tab) {
                    out.push(WebOut::Download {
                        tab,
                        id,
                        file,
                        host,
                    });
                } else if let Some(b) = self.backend.as_mut() {
                    b.answer_download(id, false);
                }
            }
            WebEvent::Title { tab, title } => {
                if let Some(t) = self.tabs.get_mut(&tab) {
                    t.title.clone_from(&title);
                    out.push(WebOut::Title { tab, title });
                }
            }
            WebEvent::History {
                tab,
                can_back,
                can_forward,
            } => {
                if let Some(t) = self.tabs.get_mut(&tab) {
                    t.can_back = can_back;
                    t.can_forward = can_forward;
                }
            }
            WebEvent::Refused { tab, url } => {
                if let Some(t) = self.tabs.get_mut(&tab) {
                    let shown: String = url.chars().take(60).collect();
                    t.notice = format!("Not opened here: {shown}");
                    t.loading = false;
                    t.going = None;
                    // A call waiting for a page that was sent somewhere it may not go is answered.
                    if let Some(p) = t.pending.take() {
                        out.push(WebOut::Settle {
                            reply: p.reply,
                            tab: tab.clone(),
                            result: Err(CtlError::new(
                                code::UNAVAILABLE,
                                "the page tried to go to an address that cannot open here",
                            )),
                        });
                    }
                }
            }
            WebEvent::AppLink {
                tab,
                uri,
                scheme,
                site,
            } => out.extend(self.app_link(&tab, uri, scheme, site)),
            WebEvent::Dialog {
                tab,
                id,
                kind,
                message,
                default,
                site,
            } => out.extend(self.page_dialog(&tab, id, kind, &message, &default, site)),
            WebEvent::DialogGone { tab, id } => out.extend(self.page_dialog_gone(&tab, id)),
            WebEvent::Withheld {
                tab,
                kind,
                site,
                popup,
            } => out.extend(self.withheld(&tab, kind, &site, popup)),
            WebEvent::Still { tab, token, png } => self.on_still(app, tab, token, png),
            WebEvent::Key { tab: _, key } => out.push(WebOut::Key(key)),
            WebEvent::Status { tab, text } => self.page_status(app, &tab, text),
            WebEvent::Found { tab, count, active } => self.page_found(app, &tab, count, active),
            WebEvent::Focus { tab, has } => self.on_focus(&mut out, tab, has),
            WebEvent::Gone { tab, why } => out.extend(self.page_gone(&tab, why)),
            WebEvent::Script { id, result } => {
                if self.fills.remove(&id) {
                    out.push(WebOut::Filled { id, result });
                } else if let Some(ask) = self.selection_asks.remove(&id) {
                    out.extend(self.selection_answered(id, ask, result));
                } else {
                    self.scripts.insert(id, result);
                }
            }
            WebEvent::FullScreen { tab, on } => {
                if on && self.tabs.contains_key(&tab) {
                    self.full = Some(tab);
                } else if !on && self.full.as_deref() == Some(tab.as_str()) {
                    self.full = None;
                    // Only a window that grew for full screen shrinks back: one that kept its size gets no hold.
                    if self.window_follows
                        && let Some(at) = self.covered
                        && self.uncovered != Some(at)
                    {
                        self.hold = Some((tab, at));
                    }
                }
                // The window's rectangle is sent again at the next sync (the page grows or shrinks back).
                self.bounds = None;
            }
            WebEvent::Cdp { tab, id, result } => {
                if let Some(o) = self.diagram_answer(&tab, id, &result) {
                    out.push(o);
                } else if let Some(o) = self.arrow_cdp(&tab, id, &result) {
                    out.extend(o);
                } else {
                    self.on_cdp(&tab, id, result);
                }
            }
            WebEvent::ModMessage { tab, host, json } => {
                // Only a mod's page has a bridge; a message from any other view is dropped, and so is one from
                // a page the tab no longer shows (it was queued before the tab moved to another mod).
                let live = self
                    .tabs
                    .get(&tab)
                    .and_then(|t| t.app_host.as_deref())
                    .is_some_and(|h| h == host);
                if live && let Some(mod_id) = flare_surfaces::modview::mod_of_host(&host) {
                    out.push(WebOut::ModMessage {
                        tab,
                        mod_id: mod_id.to_string(),
                        json,
                    });
                }
            }
            WebEvent::Popups { tab, sites } => {
                if let Some(t) = self.tabs.get_mut(&tab)
                    && t.popups != sites
                {
                    t.popups = sites;
                    // The bar's "close the pop-up first" is old news once none is open (rule 251).
                    if t.popups.is_empty() && t.notice == POPUP_FIRST {
                        t.notice.clear();
                    }
                    // The strip comes or goes: the page's box changes and the next sync moves what shows.
                    out.push(WebOut::Changed);
                }
            }
            // A pop-up no click asked for, or one too many, is said in the bar (rule 249).
            WebEvent::Note { tab, note } if note.kind() == NoteKind::Popup => {
                let said = match note.word() {
                    "blocked" => Some(POPUP_BLOCKED),
                    "limit" => Some(POPUP_LIMIT),
                    _ => None,
                };
                if let (Some(words), Some(t)) = (said, self.tabs.get_mut(&tab)) {
                    t.notice = words.to_string();
                    out.push(WebOut::Changed);
                }
            }
            // Logged above; any other note changes nothing on screen, whichever view said it.
            WebEvent::Note { .. } => {}
            WebEvent::View { event, .. } if matches!(*event, WebEvent::Note { .. }) => {}
            // Only the chat's view says it, in a `View` of its slot.
            WebEvent::ChatMessage { .. } => {}
            #[cfg(any(test, feature = "chat"))]
            WebEvent::View { slot, event } if slot.kind == flare_web::ViewKind::Chat => {
                self.on_chat_event(app, &mut out, *event);
            }
            WebEvent::View { slot, event } => self.on_view(&mut out, slot, *event),
        }
        out.extend(mod_note);
        if let Some((tab, reply, settled)) = diagram_ask {
            self.ask_diagram(&tab, reply, settled);
        }
        out
    }

    /// The web view could not be made: the reason is kept for the panel, and a waiting call is told.
    fn on_failed(
        &mut self,
        out: &mut Vec<WebOut>,
        tab: String,
        why: String,
        missing_runtime: bool,
    ) {
        self.fail_view(&tab);
        let what = self.not_shown(&tab);
        self.end_agent(&tab, what);
        self.end_probe(&tab, what);
        if let Some(t) = self.tabs.get_mut(&tab) {
            t.failed = Some((why.clone(), missing_runtime));
            t.lost = false;
            if let Some(url) = t.link.take() {
                out.push(WebOut::LinkFailed { url });
            }
            if let Some(p) = t.pending.take() {
                let msg = if missing_runtime {
                    format!("the WebView2 Runtime is not installed ({RUNTIME_URL})")
                } else {
                    format!("{what}: {why}")
                };
                out.push(WebOut::Settle {
                    reply: p.reply,
                    tab: tab.clone(),
                    result: Err(CtlError::new(code::UNAVAILABLE, msg)),
                });
            }
        }
        out.push(WebOut::Changed);
    }

    /// A navigation began: the tab is loading, and what belonged to the old page is let go.
    fn on_loading(&mut self, tab: String, url: String, nav: u64) {
        if let Some(t) = self.tabs.get_mut(&tab) {
            t.started_nav = Some(nav);
            t.loading = true;
            // The page moved on while a diagram's question was out.
            if let Some(p) = t.probe.take() {
                let _ = p.reply.send(Err(CtlError::new(
                    code::UNAVAILABLE,
                    "the page changed before the diagram was drawn",
                )));
            }
            // A new page: the names of the last look point at nothing now.
            t.refs = RefMap::default();
            t.doc += 1;
            t.notice.clear();
            // The call's own navigation is the first for the address it sent the page to (an
            // earlier one still on its way is not it); a redirect after that rebinds it.
            if let Some(p) = t.pending.as_mut()
                && (p.nav.is_some() || p.url.is_empty() || url_matches(&p.url, &url, false))
            {
                p.nav = Some(nav);
            }
            // Not committed yet: the old document still shows until the new one's address changes.
            t.going = Some(url.clone());
            t.url = url;
        }
        // A new document: the arrows on the old one point at nothing now.
        self.arrows_new_doc(&tab);
    }

    /// A navigation ended: a call that waited for it is answered. Gives the question for a diagram page that has
    /// loaded, for the caller to put once the event is handled.
    fn on_loaded(
        &mut self,
        out: &mut Vec<WebOut>,
        tab: String,
        url: String,
        ok: bool,
        status: String,
        nav: u64,
    ) -> Option<DiagramAsk> {
        let mut diagram_ask: Option<DiagramAsk> = None;
        if let Some(t) = self.tabs.get_mut(&tab) {
            // Only the latest navigation ends the loading; an older one finishing late does not.
            let latest = t
                .pending
                .as_ref()
                .is_none_or(|p| p.nav.is_none_or(|n| n == nav));
            if latest {
                t.loading = false;
            }
            // Only the end of the newest navigation ends where the page is going: the browser says an older
            // one was cancelled after the newer one began, and a call's own may not have begun yet.
            if t.started_nav.is_none_or(|n| n == nav)
                && t.pending
                    .as_ref()
                    .is_none_or(|p| p.url.is_empty() || p.nav == Some(nav))
            {
                t.going = None;
            }
            if !url.is_empty() {
                t.url = url.clone();
                t.committed = url.clone();
            }
            // The page's own latest navigation could not reach its site (`youtube` typed as an address):
            // the address field says so, as a refused navigation does. The next load clears it.
            if !ok
                && t.started_nav == Some(nav)
                && t.notice.is_empty()
                && let Some(note) = web::failed_load_notice(&t.url, &status)
            {
                t.notice = note;
                out.push(WebOut::Changed);
            }
            let settled = Settled {
                url: t.url.clone(),
                title: t.title.clone(),
                loaded: ok,
                status,
            };
            t.last = Some(settled.clone());
            // A cancelled sign-in ends its navigation twice: the site's "sign in" first, then the one the
            // browser gave up. Only then can the agent's next navigation start without being cut off.
            let between = settled.status == dialogs::AUTH_REQUIRED;
            if t.pending
                .as_ref()
                .is_some_and(|p| p.nav == Some(nav) && !(between && p.told.is_some()))
            {
                let p = t.pending.take().expect("checked just above");
                // A call whose caller has given up (past its deadline) is let go.
                if Instant::now() <= p.deadline {
                    if p.diagram && ok {
                        // Loaded is not drawn: the page is asked, and its answer is the call's.
                        diagram_ask = Some((tab.clone(), p.reply, settled));
                    } else if let Some((words, _)) = p.told {
                        out.push(WebOut::Settle {
                            reply: p.reply,
                            tab: tab.clone(),
                            result: Err(CtlError::new(code::UNAVAILABLE, words)),
                        });
                    } else if p.diagram {
                        out.push(WebOut::Settle {
                            reply: p.reply,
                            tab: tab.clone(),
                            result: Err(CtlError::new(
                                code::UNAVAILABLE,
                                "the diagram page could not be loaded",
                            )),
                        });
                    } else {
                        out.push(WebOut::Settle {
                            reply: p.reply,
                            tab: tab.clone(),
                            result: Ok(settled),
                        });
                    }
                }
            }
            if ok && !t.url.is_empty() {
                out.push(WebOut::Address {
                    tab,
                    url: t.url.clone(),
                });
            }
        }
        diagram_ask
    }

    /// The page's address changed with a new document.
    fn on_url(&mut self, out: &mut Vec<WebOut>, tab: String, url: String) {
        if let Some(t) = self.tabs.get_mut(&tab)
            && !url.is_empty()
        {
            t.url = url.clone();
            t.committed = url.clone();
            t.going = None;
            // A new document: the last page's title is not its title (a page with none, a sound file,
            // would wear it). Its own title follows as a title change, or when its load ends.
            if !t.title.is_empty() {
                t.title.clear();
                out.push(WebOut::Title {
                    tab: tab.clone(),
                    title: String::new(),
                });
            }
            out.push(WebOut::Address { tab, url });
        }
    }

    /// The page's address changed inside the same document.
    fn on_same_document(&mut self, out: &mut Vec<WebOut>, tab: String, url: String) {
        if let Some(t) = self.tabs.get_mut(&tab)
            && !url.is_empty()
        {
            t.url.clone_from(&url);
            t.committed.clone_from(&url);
            if t.going.as_deref() == Some(url.as_str()) {
                t.going = None;
            }
            // No navigation is raised for it: a call that sent the page to exactly this address
            // (a `#fragment` of the page it is on) is answered here, and so is a back, forward or reload
            // (no address) that stepped through the history inside one document.
            let wanted = t.pending.as_ref().is_some_and(|p| {
                p.nav.is_none()
                    && if p.url.is_empty() {
                        !url_matches(&p.from, &url, true)
                    } else {
                        url_matches(&p.url, &url, true)
                    }
            });
            if wanted {
                let p = t.pending.take().expect("checked just above");
                let settled = Settled {
                    url: url.clone(),
                    title: t.title.clone(),
                    loaded: true,
                    status: String::new(),
                };
                t.last = Some(settled.clone());
                t.loading = false;
                if Instant::now() <= p.deadline {
                    out.push(WebOut::Settle {
                        reply: p.reply,
                        tab: tab.clone(),
                        result: Ok(settled),
                    });
                }
            }
            out.push(WebOut::Address { tab, url });
        }
    }

    /// The picture of the page arrived, or could not be taken.
    fn on_still(&mut self, app: &AppWindow, tab: String, token: u64, png: Option<Vec<u8>>) {
        if self.shown_tab.as_deref() == Some(tab.as_str())
            && let Some((phase, acts)) = web::captured(self.phase, token)
        {
            crate::timer_registry::clear(CAPTURE_TIMER);
            self.phase = phase;
            self.still_token = token;
            for a in acts {
                self.act(app, &tab, a);
            }
            match png {
                Some(bytes) => self.decode_still(tab, token, bytes),
                None => self.ended_capture = Some(token),
            }
        } else if self.shown_tab.as_deref() == Some(tab.as_str())
            && self.phase == Phase::Still
            && self.ended_capture == Some(token)
            && let Some(bytes) = png
        {
            // Slow, not lost: the picture of the capture the timeout ended, for the overlay still open.
            self.ended_capture = None;
            self.still_token = token;
            self.decode_still(tab, token, bytes);
        }
    }

    /// The page took or lost the keyboard.
    fn on_focus(&mut self, out: &mut Vec<WebOut>, tab: String, has: bool) {
        self.has_focus = has;
        // Only one page has the keyboard.
        #[cfg(any(test, feature = "chat"))]
        if has {
            self.chat_missed();
        } else {
            self.chat_panel_answered();
        }
        out.push(WebOut::PageFocus(has));
        // The person's click on a page that had no focus gives it the keyboard: that is a
        // takeover too, whatever the mouse poll saw (the agent's own events never move the
        // window's focus).
        if has && self.tabs.get(&tab).is_some_and(|t| t.agent.is_some()) {
            self.finish_agent(&tab, Err(Job::interrupted()));
        }
        // The person's page: a dialog of it is theirs from now on (rule 1781).
        if has {
            self.person_takes_dialogs(&tab);
        }
    }

    /// An event of a plugin's bar or background page.
    fn on_view(&mut self, out: &mut Vec<WebOut>, slot: flare_web::Slot, event: WebEvent) {
        // A plugin's background page is routed to the window; a bar (made by no one yet) is not a tab's panel,
        // so nothing here acts on it.
        if slot.kind == flare_web::ViewKind::Background {
            out.extend(self.on_background_event(&slot.owner, event));
        } else if slot.kind == flare_web::ViewKind::Bar {
            out.extend(self.on_bar_event(&slot.owner, event));
        } else {
            log::debug!("a {} view said {}", slot.kind.name(), event.kind());
        }
    }

    /// Asks a diagram page whether it drew (its `window.__flareDiagram` promise). The answer is read
    /// by [`WebCtl::diagram_answer`].
    fn ask_diagram(&mut self, tab: &str, reply: Sender<Result<Value, CtlError>>, settled: Settled) {
        self.call_ids += 1;
        let id = self.call_ids;
        let params = serde_json::json!({
            "expression": "window.__flareDiagram",
            "awaitPromise": true,
            "returnByValue": true,
        })
        .to_string();
        let Some(t) = self.tabs.get_mut(tab) else {
            let _ = reply.send(Err(CtlError::new(
                code::UNAVAILABLE,
                "the panel was closed before the diagram was drawn",
            )));
            return;
        };
        t.probe = Some(Probe { id, reply, settled });
        match self.backend.as_mut() {
            Some(b) => b.cdp(tab, id, "Runtime.evaluate", &params),
            None => self.end_probe(tab, "the web view is gone"),
        }
    }

    /// The page's word on a diagram: the call that waited for it is answered. None when this answer is
    /// not the diagram question's.
    fn diagram_answer(
        &mut self,
        tab: &str,
        id: u64,
        result: &Result<String, String>,
    ) -> Option<WebOut> {
        let t = self.tabs.get_mut(tab)?;
        if t.probe.as_ref().is_none_or(|p| p.id != id) {
            return None;
        }
        let p = t.probe.take()?;
        let answer = match result {
            Ok(json) => app::diagram_result(json),
            Err(e) => Err(format!("the page did not answer: {e}")),
        };
        Some(WebOut::Settle {
            reply: p.reply,
            tab: tab.to_string(),
            result: match answer {
                Ok(()) => Ok(p.settled),
                Err(msg) => Err(CtlError::new(
                    code::BAD_PARAMS,
                    format!("the diagram did not draw: {msg}"),
                )),
            },
        })
    }

    /// The tab's page is gone under a diagram's question: it is answered `unavailable`.
    fn end_probe(&mut self, tab: &str, why: &str) {
        if let Some(t) = self.tabs.get_mut(tab)
            && let Some(p) = t.probe.take()
        {
            let _ = p
                .reply
                .send(Err(CtlError::new(code::UNAVAILABLE, why.to_string())));
        }
    }

    /// The page of `tab` went to an app link (rule 252). While an agent drives the page (a call on it, the hold after
    /// one, or a navigation call waiting) nothing is asked: the browser already stopped it, the bar says so, and each
    /// call that is waiting is answered once, `unavailable`. Otherwise the window asks the person.
    fn app_link(&mut self, tab: &str, uri: String, scheme: String, site: String) -> Vec<WebOut> {
        let now = self.now_ms();
        let driving = self.agent_active(tab, now);
        let Some(t) = self.tabs.get_mut(tab) else {
            return vec![];
        };
        if !driving && t.pending.is_none() {
            return vec![WebOut::AppLink {
                tab: tab.to_string(),
                uri,
                scheme,
                site,
            }];
        }
        let mut out = vec![WebOut::Changed];
        t.notice = crate::app_ask::APP_LINK_AGENT.to_string();
        if let Some(p) = t.pending.take() {
            t.loading = false;
            out.push(WebOut::Settle {
                reply: p.reply,
                tab: tab.to_string(),
                result: Err(CtlError::new(
                    code::UNAVAILABLE,
                    crate::app_ask::APP_LINK_AGENT_ANSWER,
                )),
            });
        }
        self.finish_agent(
            tab,
            Err(JobError {
                fail: Fail::Unavailable,
                message: crate::app_ask::APP_LINK_AGENT_ANSWER.to_string(),
            }),
        );
        out
    }

    /// The tab's page went (its process, or its whole browser): every call waiting on it is answered `unavailable` with
    /// why (rule 1786), and the window takes the dead page off the screen. A plain web page whose browser died is opened
    /// again by itself at the address it last showed, at most [`REOPEN_MAX`] times in [`REOPEN_WINDOW_MS`]; past that,
    /// or for a page whose own process ended, it stays failed until `open_page`. A mini-app's or a mod's page is not
    /// opened here (the mods' glue opens a mod's again itself).
    fn page_gone(&mut self, tab: &str, why: String) -> Vec<WebOut> {
        let mut out = Vec::new();
        let now = self.now_ms();
        // Its page's dialogs go with it, the one Flare shows the person too (rule 1781).
        if self.tabs.get(tab).is_some_and(|t| !t.dialogs.is_empty()) {
            self.drop_dialogs(tab);
            out.push(WebOut::PageDialog);
        }
        self.fail_view(tab);
        let plain = self.tabs.get(tab).is_some_and(|t| t.app_host.is_none());
        let browser = flare_web::browser_ended(&why);
        // Old ones count no more, and a tab closed since leaves nothing here.
        self.reopens.retain(|_, ats| {
            ats.retain(|at| now.saturating_sub(*at) < REOPEN_WINDOW_MS);
            !ats.is_empty()
        });
        let recent = self.reopens.entry(tab.to_string()).or_default();
        let reopen = plain && browser && recent.len() < REOPEN_MAX;
        let told = if reopen {
            recent.push(now);
            format!("{why}; Flare is opening the page again, try again in a moment")
        } else if plain && browser {
            format!(
                "{why} {} times in a minute, so Flare stopped opening it again; open_page opens the page again",
                recent.len() + 1
            )
        } else {
            format!("{why}; open_page opens the page again")
        };
        // Whether the agent was using the page as its browser died: its call running, or its own open or navigate waiting
        // (a mod's is not the agent's). Read before both are answered.
        let using = self.tabs.get(tab).and_then(|t| {
            t.agent
                .as_ref()
                .map(|a| a.label.clone())
                .or_else(|| t.pending.as_ref().and_then(|p| p.agent.clone()))
        });
        self.end_agent(tab, &told);
        self.end_probe(tab, &told);
        let mut at = None;
        if let Some(t) = self.tabs.get_mut(tab) {
            if let Some(p) = t.pending.take() {
                out.push(WebOut::Settle {
                    reply: p.reply,
                    tab: tab.to_string(),
                    result: Err(CtlError::new(code::UNAVAILABLE, told.clone())),
                });
            }
            t.failed = Some((
                if reopen || !(plain && browser) {
                    why
                } else {
                    told
                },
                false,
            ));
            t.lost = true;
            t.loading = false;
            t.going = None;
            // The address it last showed; one that never committed is the one it was opened for.
            at = Some(if t.committed.is_empty() {
                t.url.clone()
            } else {
                t.committed.clone()
            });
        }
        if reopen && let Some(url) = at.filter(|u| !u.is_empty()) {
            log::info!("the browser of a web panel ended; its page is opened again");
            if let Some(b) = self.backend.as_mut() {
                b.close(tab);
            }
            // The page the agent was using is still the agent's once it is back: a dialog it raises as it loads is
            // not put in front of the person (rules 1781 and 1797).
            let owner = match using {
                Some(label) => Some((now + dialogs::AGENT_OWNS_MS, Some(label))),
                None => self
                    .tabs
                    .get(tab)
                    .map(|t| (t.agent_owns_until, t.agent_label.clone())),
            };
            self.replace_tab(tab, &url, None);
            if let Some((until, label)) = owner
                && let Some(t) = self.tabs.get_mut(tab)
            {
                t.agent_owns_until = until;
                t.agent_label = label;
            }
        }
        // No page is there to open the browser's own file picker.
        self.sync_native_ui();
        out.push(WebOut::Changed);
        out
    }

    /// The tab's page is gone under an agent call: it is answered `unavailable`.
    fn end_agent(&mut self, tab: &str, why: &str) {
        if let Some(t) = self.tabs.get_mut(tab)
            && let Some(a) = t.agent.take()
        {
            let _ = a
                .reply
                .send(Err(CtlError::new(code::UNAVAILABLE, why.to_string())));
        }
        self.refresh_key_flags();
    }

    /// Decodes a still on a worker thread; the answer is a `WebMsg::Decoded`.
    fn decode_still(&self, tab: String, token: u64, bytes: Vec<u8>) {
        let post = std::sync::Arc::clone(&self.post);
        decode_png("flare-web-still", bytes, move |image| {
            post(UiMsg::Web(WebMsgBox(WebMsg::Decoded { tab, token, image })));
        });
    }
}

/// Decodes a page's still on a worker thread named `name`; `done` runs there with the picture (none: it is no PNG).
fn decode_png(
    name: &str,
    bytes: Vec<u8>,
    done: impl FnOnce(Option<SharedPixelBuffer<Rgba8Pixel>>) + Send + 'static,
) {
    let job = move || {
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .ok()
            .map(|i| {
                let rgba = i.to_rgba8();
                SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    rgba.as_raw(),
                    rgba.width(),
                    rgba.height(),
                )
            });
        done(image);
    };
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(job) {
        log::warn!("could not start the still decoder: {e}");
    }
}

/// Logs what a move of the old browser folders did (rules 261 and 262).
pub fn log_web_move((moved, error): (usize, Option<String>)) {
    match error {
        None if moved == 0 => {}
        None => log::info!("moved {moved} browser folders under the profile"),
        Some(e) => {
            log::warn!("the browser folders stay in the old place for now ({moved} moved): {e}")
        }
    }
}

/// The production browser: WebView2 in Flare's own window, its profile always `<profile>\WebView2` (rule 261), so a
/// site's login lasts as long as the profile. Made when the first web panel needs it, so a run that never opens one
/// never loads the browser's runtime. `old_dir`: the default run's folder from before 2026-11-10; the move is tried
/// again here, and while it still cannot move the browser runs in it, never in an empty new one (rule 262).
pub fn production_factory(
    window: slint::Weak<AppWindow>,
    profile_dir: std::path::PathBuf,
    old_dir: Option<std::path::PathBuf>,
    limits: Option<std::sync::Arc<flare_mods::limit::Limits>>,
) -> WebFactory {
    Box::new(move |sink| {
        // Asked again until there is one: a plugin's view can need the browser before the window was shown.
        let window = window.clone();
        let parent = flare_web::backend::Parent::new(move || {
            crate::window::any_window_handle(&window.upgrade()?)
        });
        let (data_dir, moved, error) =
            web::settle_webview_folder(old_dir.as_deref(), &web::webview_folder(&profile_dir));
        log_web_move((moved, error));
        // The e2e's seams (read only under --e2e): a pretend missing runtime, and a folder of local
        // pages served as https://flare-test.local/.
        let missing = crate::ship_ctl::e2e_var("WEBVIEW_RUNTIME").as_deref() == Some("missing");
        let runtime: flare_web::host::RuntimeCheck = if missing {
            std::sync::Arc::new(|| Err("the WebView2 Runtime is not installed (test)".to_string()))
        } else {
            std::sync::Arc::new(flare_web::host::installed_runtime)
        };
        let virtual_hosts = crate::ship_ctl::e2e_var("WEB_ROOT")
            .map(|root| {
                vec![(
                    "flare-test.local".to_string(),
                    std::path::PathBuf::from(root),
                )]
            })
            .unwrap_or_default();
        Box::new(flare_web::host::WebHost::new(flare_web::host::HostConfig {
            parent,
            data_dir,
            sink,
            runtime,
            virtual_hosts,
            // The e2e's seam: a mini-app without the peer-connection script, to test the walls under it.
            without_webrtc_script: crate::ship_ctl::e2e_var("APP_NO_WEBRTC_SCRIPT").is_some(),
            limits: limits.clone(),
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(vk: u32, ctrl: bool, shift: bool, alt: bool) -> KeyPress {
        KeyPress {
            vk,
            ctrl,
            shift,
            alt,
            down: true,
            repeat: false,
        }
    }

    #[test]
    fn virtual_keys_become_the_keys_the_chord_table_knows() {
        let k = key_event_of(&press(0x50, true, true, false)).unwrap();
        assert_eq!((k.key.as_str(), k.code.as_str()), ("p", "KeyP"));
        assert!(k.ctrl && k.shift && !k.alt && k.pressed);
        let k = key_event_of(&press(0x31, true, false, false)).unwrap();
        assert_eq!((k.key.as_str(), k.code.as_str()), ("1", "Digit1"));
        let k = key_event_of(&press(0x70, false, false, false)).unwrap();
        assert_eq!(k.key, "F1");
        let k = key_event_of(&press(0x7A, false, false, false)).unwrap();
        assert_eq!(k.key, "F11");
        let k = key_event_of(&press(0xBC, true, false, false)).unwrap();
        assert_eq!((k.key.as_str(), k.code.as_str()), (",", "Comma"));
        assert_eq!(
            key_event_of(&press(0x09, true, false, false)).unwrap().key,
            "Tab"
        );
        assert_eq!(
            key_event_of(&press(0x22, true, false, false)).unwrap().key,
            "PageDown"
        );
        // A key the page's host repeats is a repeat for the chord table too, on both systems.
        let held = KeyPress {
            repeat: true,
            ..press(0x57, true, false, false)
        };
        assert!(key_event_of(&held).unwrap().repeat);
        assert!(!k.repeat, "a fresh press is none");
        let mac = KeyContext {
            os: flare_tabs::keymap::KeyOs::Mac,
            ..ctx()
        };
        assert!(key_event_for(&held, &mac).unwrap().repeat);
        // A key the table has no name for is never a chord.
        assert!(key_event_of(&press(0x0D, false, false, false)).is_none());
        assert!(key_event_of(&press(0x25, false, false, false)).is_none());
    }

    fn ctx() -> KeyContext {
        KeyContext {
            help: true,
            ..KeyContext::default()
        }
    }

    #[test]
    fn the_app_takes_its_chords_from_the_page() {
        for (k, what) in [
            (press(0x50, true, true, false), "Ctrl+Shift+P: the panel"),
            (
                press(0x4F, true, true, false),
                "Ctrl+Shift+O: the panel focus",
            ),
            (press(0x54, true, false, false), "Ctrl+T: a new tab"),
            (press(0x57, true, false, false), "Ctrl+W: close the tab"),
            (press(0x09, true, false, false), "Ctrl+Tab: next tab"),
            (press(0x31, true, false, false), "Ctrl+1: jump to a tab"),
            (press(0xBC, true, false, false), "Ctrl+,: settings"),
            (press(0x4B, true, true, false), "Ctrl+Shift+K: find a tab"),
            (
                press(0x48, true, true, false),
                "Ctrl+Shift+H: search sessions",
            ),
            (press(0x42, true, true, false), "Ctrl+Shift+B: the sidebar"),
            (press(0x70, false, false, false), "F1: help"),
            (press(0x7A, false, false, false), "F11: full screen"),
            (
                press(0x20, false, false, true),
                "Alt+Space: the system menu",
            ),
            (
                press(0x46, true, true, false),
                "Ctrl+Shift+F: find in the terminal",
            ),
        ] {
            assert!(app_takes(&k, &ctx()), "{what}");
        }
    }

    #[test]
    fn on_a_mac_the_backends_ctrl_is_cmd_and_the_app_takes_its_cmd_chords() {
        let mac = KeyContext {
            os: flare_tabs::keymap::KeyOs::Mac,
            ..ctx()
        };
        let ev = key_event_for(&press(0x54, true, false, false), &mac).unwrap();
        assert!(ev.meta && !ev.ctrl, "Cmd+T");
        assert!(
            app_takes(&press(0x54, true, false, false), &mac),
            "Cmd+T: a new tab"
        );
        assert!(app_takes(&press(0x57, true, false, false), &mac), "Cmd+W");
        assert!(
            !app_takes(&press(0x50, false, false, false), &mac),
            "a plain p"
        );
        // Windows reads the same press as Ctrl, unchanged.
        let ev = key_event_for(&press(0x54, true, false, false), &ctx()).unwrap();
        assert!(ev.ctrl && !ev.meta);
    }

    #[test]
    fn the_page_keeps_every_other_key() {
        for (k, what) in [
            (press(0x50, false, false, false), "a plain p"),
            (press(0x50, true, false, false), "Ctrl+P (print)"),
            (press(0x46, true, false, false), "Ctrl+F (the page's find)"),
            (press(0x43, true, false, false), "Ctrl+C (copy)"),
            (press(0x56, true, false, false), "Ctrl+V (paste)"),
            (press(0x41, true, false, false), "Ctrl+A (select all)"),
            (press(0x1B, false, false, false), "Escape"),
            (press(0x0D, false, false, false), "Enter"),
            (press(0x25, false, false, false), "an arrow"),
            (press(0x74, false, false, false), "F5 (reload)"),
        ] {
            assert!(!app_takes(&k, &ctx()), "{what}");
        }
        // The agent guard's Ctrl+D and Ctrl+C are the page's even where the guard is on.
        let guard = KeyContext {
            agent_guard: true,
            agent_here: true,
            ..ctx()
        };
        assert!(!app_takes(&press(0x44, true, false, false), &guard));
        assert!(!app_takes(&press(0x43, true, false, false), &guard));
        // Help off: F1 is the page's.
        let no_help = KeyContext {
            help: false,
            ..ctx()
        };
        assert!(!app_takes(&press(0x70, false, false, false), &no_help));
    }

    #[test]
    fn the_hook_takes_only_the_second_escape_and_resets_on_another_key() {
        let mut c = WebCtl::new(std::sync::Arc::new(|_| {}));
        let filter = c.key_filter();
        let esc = press(0x1B, false, false, false);
        assert!(!filter(&esc), "the first Escape is the page's");
        assert!(filter(&esc), "the second, soon after, is the app's");
        assert!(!filter(&esc), "and the count starts over");
        assert!(!filter(&press(0x41, false, false, false)));
        assert!(!filter(&esc));
        let _ = &mut c;
        // A key up is never taken.
        let up = KeyPress {
            down: false,
            ..press(0x50, true, true, false)
        };
        assert!(!filter(&up));
    }

    #[test]
    fn a_held_escape_is_one_press_and_its_repeats_count_for_nothing() {
        let c = WebCtl::new(std::sync::Arc::new(|_| {}));
        let filter = c.key_filter();
        let esc = press(0x1B, false, false, false);
        let held = KeyPress {
            repeat: true,
            ..esc
        };
        assert!(!filter(&esc), "the first Escape is the page's");
        assert!(!filter(&held), "an autorepeat is not the second Escape");
        assert!(!filter(&held));
        assert!(filter(&esc), "a fresh press soon after is the second");
    }

    #[test]
    fn the_blur_decision_follows_where_the_keyboard_went() {
        // No browser: the old rule, a blur is a blur.
        assert_eq!(focus_loss(false, false, true), FocusLoss::Now);
        // The page has the keyboard: the window is still in use.
        assert_eq!(focus_loss(true, true, true), FocusLoss::Skip);
        assert_eq!(focus_loss(true, true, false), FocusLoss::Skip);
        // Still the foreground window, page not yet known to have it: ask again one turn later.
        assert_eq!(focus_loss(true, false, true), FocusLoss::Check);
        // Another window is in front already.
        assert_eq!(focus_loss(true, false, false), FocusLoss::Now);
    }

    fn post_log() -> (
        crate::appctl::Post,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        let log: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
        let keep = log.clone();
        let post: crate::appctl::Post = std::sync::Arc::new(move |m| {
            keep.lock().unwrap().push(format!("{m:?}"));
        });
        (post, log)
    }

    #[test]
    fn a_key_of_the_persons_posts_a_takeover_only_while_an_agent_works() {
        let (post, log) = post_log();
        let c = WebCtl::new(post);
        let filter = c.key_filter();
        let a = press(0x41, false, false, false);
        assert!(!filter(&a));
        assert!(
            log.lock().unwrap().is_empty(),
            "no agent call: nothing to end"
        );
        c.keys.job_active.set(true);
        assert!(!filter(&a), "the key is still the page's");
        assert_eq!(log.lock().unwrap().as_slice(), ["Web(WebMsg::UserInput)"]);
        // A key up is not a press.
        let up = KeyPress { down: false, ..a };
        assert!(!filter(&up));
        assert_eq!(log.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_agents_own_key_press_is_neither_the_persons_nor_a_chord() {
        let (post, log) = post_log();
        let c = WebCtl::new(post);
        let filter = c.key_filter();
        c.keys.job_active.set(true);
        c.keys.agent_keys.set(true);
        // Ctrl+Shift+P would be the app's chord; the agent's press of it is the page's.
        assert!(!filter(&press(0x50, true, true, false)));
        assert!(!filter(&press(0x1B, false, false, false)));
        assert!(!filter(&press(0x1B, false, false, false)));
        assert!(log.lock().unwrap().is_empty());
        c.keys.agent_keys.set(false);
        assert!(
            filter(&press(0x50, true, true, false)),
            "and the chord is the app's again"
        );
    }

    #[test]
    fn a_point_is_inside_a_rectangle_by_its_near_edges() {
        let r = PhysRect {
            x: 10,
            y: 20,
            w: 100,
            h: 50,
        };
        assert!(point_in(&r, 10, 20));
        assert!(point_in(&r, 109, 69));
        assert!(!point_in(&r, 110, 69));
        assert!(!point_in(&r, 109, 70));
        assert!(!point_in(&r, 9, 20));
        assert!(!point_in(&PhysRect::default(), 0, 0));
    }

    #[test]
    fn the_words_name_who_is_using_the_page() {
        use flare_agent::kinds::DetectedAgent as D;
        assert_eq!(
            using_words(&agent_label(D::Claude)),
            "Claude is using this page"
        );
        assert_eq!(
            using_words(&agent_label(D::Codex)),
            "Codex is using this page"
        );
        assert_eq!(
            using_words(&agent_label(D::Agy)),
            "Antigravity is using this page"
        );
        assert_eq!(
            using_words(&agent_label(D::Other)),
            "An agent is using this page"
        );
    }

    #[test]
    fn the_cursors_tag_names_the_agent_or_says_agent() {
        use flare_agent::kinds::DetectedAgent as D;
        assert_eq!(cursor_tag(&agent_label(D::Claude)), "Claude");
        assert_eq!(cursor_tag(&agent_label(D::Codex)), "Codex");
        assert_eq!(cursor_tag(&agent_label(D::Agy)), "Antigravity");
        assert_eq!(cursor_tag(&agent_label(D::Other)), "Agent");
    }

    #[test]
    fn a_message_prints_its_kind_and_never_its_data() {
        let m = WebMsgBox(WebMsg::Event(WebEvent::Loaded {
            tab: "t".into(),
            url: "https://secret.example/token=1".into(),
            ok: true,
            status: "0".into(),
            nav: 1,
        }));
        let text = format!("{m:?}");
        assert_eq!(text, "WebMsg::Loaded");
        assert!(!text.contains("secret"));
        assert_eq!(
            format!("{:?}", WebMsgBox(WebMsg::UserInput)),
            "WebMsg::UserInput"
        );
        assert_eq!(
            format!("{:?}", WebMsgBox(WebMsg::AgentTick)),
            "WebMsg::AgentTick"
        );
        assert_eq!(
            format!("{:?}", WebMsgBox(WebMsg::DiagTick)),
            "WebMsg::DiagTick"
        );
        assert_eq!(
            format!(
                "{:?}",
                WebMsgBox(WebMsg::Decoded {
                    tab: "t".into(),
                    token: 1,
                    image: None
                })
            ),
            "WebMsg::Decoded"
        );
    }

    #[test]
    fn the_runtime_link_is_microsofts() {
        assert!(RUNTIME_URL.starts_with("https://go.microsoft.com/"));
        assert!(runtime_missing_note().contains(RUNTIME_URL));
    }
}

#[cfg(test)]
mod typing_tests {
    use super::is_typing_key;

    #[test]
    fn letters_digits_space_enter_and_arrows_are_typing_and_buttons_and_modifiers_alone_are_not() {
        for vk in [b'A', b'Z', b'0', b'9', 0x20, 0x0D, 0x25, 0x08, 0xBA] {
            assert!(is_typing_key(vk), "{vk:#x}");
        }
        for vk in [
            0x01, 0x02, 0x04, 0x10, 0x11, 0x12, 0x5B, 0xA0, 0xA2, 0xA4, 0x14, 0x09, 0x1B, 0x70,
            0x87, 0xAD, 0xB3, 0xE7,
        ] {
            assert!(!is_typing_key(vk), "{vk:#x}");
        }
    }
}

#[cfg(test)]
mod web_line_tests {
    use super::*;
    use flare_diag::agent_diag::MemorySink;
    use std::sync::Arc;

    fn note(kind: NoteKind, url: &str, from: &str) -> WebNote {
        WebNote::new(kind, url, from)
    }

    #[test]
    fn a_popup_that_went_to_the_panel_is_a_popup_line_with_the_tab_view_site_and_opener() {
        let n = note(
            NoteKind::Popup,
            "https://bank.example/3ds?session=s3cret",
            "https://shop.example/checkout",
        )
        .detail("panel")
        .user(true);
        let l = web_line("t2", "web", &n).expect("a line");
        assert_eq!(l.kind, "web-popup");
        assert_eq!(
            l.fields,
            vec![
                ("id", DiagValue::Str("t2".into())),
                ("view", DiagValue::Str("web".into())),
                ("site", DiagValue::Str("bank.example".into())),
                ("from", DiagValue::Str("shop.example".into())),
                ("to", DiagValue::Str("panel".into())),
                ("user", DiagValue::Bool(true)),
            ]
        );
    }

    #[test]
    fn a_popup_is_a_popup_line_and_a_blocked_one_a_refusal_that_says_why() {
        let opened = note(
            NoteKind::Popup,
            "https://bank.example/3ds?s=1",
            "https://shop.example/",
        )
        .detail("popup")
        .user(true);
        let l = web_line("t1", "web", &opened).expect("a line");
        assert_eq!(l.kind, "web-popup");
        assert!(l.fields.contains(&("to", DiagValue::Str("popup".into()))));
        for (word, why) in [("blocked", "popup-blocked"), ("limit", "popup-limit")] {
            let n = note(
                NoteKind::Popup,
                "https://ads.example/x?id=9",
                "https://shop.example/",
            )
            .detail(word)
            .user(false);
            let l = web_line("t1", "web", &n).expect("a line");
            assert_eq!(l.kind, "web-refused", "{word}");
            assert!(
                l.fields.contains(&("why", DiagValue::Str(why.into()))),
                "{word}"
            );
            assert!(
                l.fields.contains(&("user", DiagValue::Bool(false))),
                "{word}"
            );
        }
    }

    #[test]
    fn the_strip_names_the_site_and_only_reading_calls_pass_a_popup() {
        assert_eq!(popup_strip("bank.example"), "Pop-up from bank.example");
        assert!(!agent_acts(&AgentOp::Look { picture: true }));
        assert!(!agent_acts(&AgentOp::Wait {
            what: flare_surfaces::agent_web::WaitFor::Ms(10),
            timeout_ms: 1_000,
        }));
        assert!(agent_acts(&AgentOp::Eval {
            expression: "1".into()
        }));
        assert!(agent_acts(&AgentOp::Scroll {
            dx: 0.0,
            dy: 1.0,
            target: None,
        }));
    }

    #[test]
    fn every_note_kind_has_its_line_and_a_refused_popup_is_a_refusal() {
        let refused = note(NoteKind::Popup, "https://a.example/", "").detail("refused");
        let l = web_line("t1", "app", &refused).expect("a line");
        assert_eq!(l.kind, "web-refused");
        assert!(l.fields.contains(&("why", DiagValue::Str("popup".into()))));
        assert!(!l.fields.iter().any(|(k, _)| *k == "from"));
        let cases = [
            (NoteKind::NavRefused, "scheme", "web-refused", "why"),
            (
                NoteKind::LoadFailed,
                "name-not-resolved",
                "web-load-failed",
                "error",
            ),
            (NoteKind::Process, "render", "web-process", "process"),
            (NoteKind::CloseIgnored, "", "web-close-ignored", ""),
            (
                NoteKind::Permission,
                "camera",
                "web-permission",
                "permission",
            ),
            (NoteKind::Cert, "cert-expired", "web-cert", "error"),
            (NoteKind::Nav, "", "web-nav", ""),
        ];
        for (kind, word, line, field) in cases {
            let n = note(kind, "https://x.example/p?q=1", "https://y.example/").detail(word);
            let l = web_line("t1", "web", &n).expect("a line");
            assert_eq!(l.kind, line, "{kind:?}");
            assert_eq!(l.detail, word, "{kind:?}");
            if !field.is_empty() {
                assert!(
                    l.fields.contains(&(field, DiagValue::Str(word.into()))),
                    "{kind:?}"
                );
            }
            assert!(
                flare_diag::web_diag::WEB_KINDS.contains(&l.kind),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_browser_step_and_a_failed_loads_status_and_a_processs_name_are_logged() {
        let e = WebNote::engine("ready", "web", Some(1234));
        let l = web_line("", "web", &e).expect("a line");
        assert_eq!(l.kind, "web-engine");
        assert!(l.fields.contains(&("step", DiagValue::Str("ready".into()))));
        assert!(l.fields.contains(&("site", DiagValue::Str("web".into()))));
        assert!(l.fields.contains(&("ms", DiagValue::Num(1234))));
        let f = note(NoteKind::LoadFailed, "https://x.example/a?b", "")
            .detail("unknown")
            .http(503);
        let l = web_line("t1", "web", &f).expect("a line");
        assert!(l.fields.contains(&("http", DiagValue::Num(503))));
        let p = note(NoteKind::Process, "", "")
            .detail("browser")
            .described("Utility: Network Service");
        let l = web_line("t1", "web", &p).expect("a line");
        assert!(l.fields.contains(&(
            "described",
            DiagValue::Str("Utility: Network Service".into())
        )));
    }

    #[test]
    fn a_process_line_says_its_reason_and_a_windows_exit_code() {
        let n = note(NoteKind::Process, "https://x.example/", "")
            .detail("render")
            .failure("crashed", 0xC000_0005_u32 as i32);
        let l = web_line("t1", "mod", &n).expect("a line");
        assert!(
            l.fields
                .contains(&("reason", DiagValue::Str("crashed".into())))
        );
        assert!(l.fields.contains(&("exit", DiagValue::Num(0xC000_0005))));
        assert!(l.fields.contains(&("view", DiagValue::Str("mod".into()))));
    }

    /// Rule 1964: the engine's shutdown time is in the log as `close_all` returns, not in a message handled later.
    #[test]
    fn close_all_writes_the_engines_end_into_the_log_at_once() {
        let sink = Arc::new(MemorySink::default());
        let mut c = WebCtl::new(Arc::new(|_| {}));
        c.web_diag = WebDiag::new(sink.clone());
        c.end_engine = || Some(42);
        c.close_all();
        let lines = sink.lines();
        let l = lines
            .iter()
            .find(|l| l.k == "web-engine")
            .expect("the engine's end is logged");
        assert!(
            l.fields
                .contains(&("step".into(), DiagValue::Str("ended".into())))
        );
        assert!(
            l.fields
                .contains(&("site".into(), DiagValue::Str("engine".into())))
        );
        assert!(l.fields.contains(&("ms".into(), DiagValue::Num(42))));
        // An engine that was not up has no end to log.
        let sink = Arc::new(MemorySink::default());
        let mut c = WebCtl::new(Arc::new(|_| {}));
        c.web_diag = WebDiag::new(sink.clone());
        c.end_engine = || None;
        c.close_all();
        assert!(sink.lines().iter().all(|l| l.k != "web-engine"));
    }

    /// Rule 110 and 247: whatever the address held, the line the log gets has the site and fixed words only.
    #[test]
    fn no_line_holds_an_address_a_path_a_query_or_a_login() {
        let sink = Arc::new(MemorySink::default());
        let mut d = WebDiag::new(sink.clone());
        let url = "https://alice:pw@Bank.Example:8443/acct/12345?token=SECRET#frag";
        let kinds = [
            NoteKind::Popup,
            NoteKind::NavRefused,
            NoteKind::LoadFailed,
            NoteKind::Process,
            NoteKind::CloseIgnored,
            NoteKind::Permission,
            NoteKind::Cert,
            NoteKind::Nav,
        ];
        for (i, kind) in kinds.into_iter().enumerate() {
            // A process's description that is a path or an address is never kept (rule 1790).
            let n = note(kind, url, url)
                .detail("word")
                .user(false)
                .http(404)
                .described(url)
                .described("C:\\Users\\alice\\AppData\\token.dll");
            d.log(web_line("t1", "web", &n).expect("a line"), i as u64);
        }
        let lines = sink.lines();
        assert_eq!(lines.len(), kinds.len());
        let text = format!("{lines:?}");
        for secret in [
            "alice", "pw", "8443", "acct", "12345", "token", "SECRET", "frag", "Bank.",
        ] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
        assert!(lines.iter().all(|l| l.text("site") == Some("bank.example")));
    }
}
