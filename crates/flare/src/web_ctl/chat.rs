//! The chat's view in the window (the chat in a tab, plan 2.1 and 2.2): one page for the window, in the place of the
//! main grid of the tab in front when that tab shows its chat. The page is told what to draw and says what the person
//! did, as text both ways ([`WebCtl::chat_post`], [`WebCtl::set_chat_hear`]; the words are `docs/surfaces/chat-page.md`).
//!
//! - **Life.** The browser starts when a chat is shown first, and the view is closed when no chat tab is left. A page
//!   whose process ended is closed at once and comes back once by itself. When it ends again its place says so, with
//!   Try again: only a click of the person's gives it one more time, so it cannot go round and round.
//! - **One certain chat.** The page is on screen only while it draws a chat, so nobody types in one that could not say
//!   whose text it is.
//! - **On screen.** The page is a window of its own over everything Slint draws, so a menu or a dialog hides it and a
//!   picture of it stands in its place (the web panel's machine, `flare_surfaces::web::step`). The small notices do not:
//!   the page's top edge goes under them instead (`chat-y` in `ui/app.slint`).
//! - **Keys.** What is typed while the page cannot take it (it starts, it crashed, it still draws another tab's chat, the
//!   keyboard is with the window for a moment) is held for its own tab and goes into the field in order. It never
//!   goes to the shell behind the chat.

use std::sync::Arc;

use flare_web::Slot;

use super::*;

/// The timer that ends a capture the chat never answers (`timer_registry` name).
const CHAT_CAPTURE_TIMER: &str = "web.chat-capture";
/// The timer that ends a start the page never answers (`timer_registry` name).
const CHAT_START_TIMER: &str = "web.chat-start";
/// The timer that brings a page back whose process ended (`timer_registry` name).
const CHAT_BACK_TIMER: &str = "web.chat-back";
/// How long a page that ended stays away before it comes back by itself.
pub const CHAT_BACK_MS: u64 = 500;
/// The picture is on the screen this long after the window was given it: only then the page over it goes.
pub const STILL_DRAWN_MS: u64 = 40;
/// How long the page has from its start to its first `ready`.
pub const CHAT_START_MS: u64 = 30_000;
/// The most characters held for one tab: what one message may carry (`docs/surfaces/chat-page.md`).
pub const HOLD_MAX: usize = 200_000;

/// The page until the chat gives its own ([`WebCtl::set_chat_doc`]): a field and a count of the keys it got.
const TEST_PAGE: &str = include_str!("chat_test.html");

/// Says it in the page's place while the page is on its way.
pub const STARTING_LINE: &str = "Starting the chat";
/// Says it when the page's process ended.
pub const ENDED_LINE: &str = "The chat stopped working.";
/// Says it when the page could not be started.
pub const FAILED_LINE: &str = "The chat could not start.";
/// Says it where there is no chat view (the Mac, for now).
pub const NONE_LINE: &str = "This build cannot show the chat yet.";
/// Says it when the WebView2 Runtime is missing.
pub const RUNTIME_LINE: &str = "The chat needs the Microsoft Edge WebView2 Runtime.";

/// Hears every message of the page as it came. It is called while the window's controller is in use: queue it.
pub type ChatHear = Rc<dyn Fn(&str)>;

/// A part of what was typed while the page could not take it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Held {
    Text(String),
    /// An editing key ([`edit_key`]).
    Edit(EditKey),
    /// A paste whose clipboard is still being read. What was typed after it waits behind it.
    Paste(u64),
}

/// An editing key as the contract's `edit` carries it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditKey {
    pub key: &'static str,
    /// It selects (Shift).
    pub shift: bool,
    /// By words, or to the start or end of the whole text (Ctrl; Option on a Mac).
    pub word: bool,
}

/// Where the page is in its life.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Life {
    #[default]
    None,
    /// Asked for; the page has not said `ready`.
    Starting,
    /// The page said `ready`.
    Up,
    /// It ended and comes back by itself in a moment ([`CHAT_BACK_MS`]).
    Back,
    /// It ended or could not start: the line in its place, and whether Try again is offered.
    Down(&'static str, bool),
}

pub struct ChatView {
    /// The page's document.
    doc: Arc<str>,
    life: Life,
    /// It came back by itself already, and the person did not click Try again since.
    came_back: bool,
    /// The chat the page draws now (the tab's id), told by [`WebCtl::chat_show`].
    drawn: Option<String>,
    /// The chat tab in front.
    front: Option<String>,
    phase: Phase,
    token: u64,
    still_token: u64,
    bounds: Option<PhysRect>,
    /// The page has the keyboard.
    focus: bool,
    /// The page was asked to take it and has not said that it did.
    asked: bool,
    /// How many times it was asked since it last lost the keyboard: a focus past these is the person's click.
    asks: u32,
    /// The tab whose web panel was asked to take the keyboard and has not said that it did: it is not the chat's to take.
    panel_asked: Option<String>,
    /// The navigation that began last: a load that failed counts only when it is this one. A refused one (a link, a
    /// file dropped on the page) also ends as a failed load, and the page is still there.
    started_nav: Option<u64>,
    /// The chord table's context for the page's keys.
    keys: Rc<Cell<KeyContext>>,
    held: HashMap<String, Vec<Held>>,
    paste_seq: u64,
    hear: Option<ChatHear>,
}

impl Default for ChatView {
    fn default() -> Self {
        Self {
            doc: Arc::from(TEST_PAGE),
            life: Life::None,
            came_back: false,
            drawn: None,
            front: None,
            phase: Phase::Hidden,
            token: 0,
            still_token: 0,
            bounds: None,
            focus: false,
            asked: false,
            asks: 0,
            panel_asked: None,
            started_nav: None,
            keys: Rc::default(),
            held: HashMap::new(),
            paste_seq: 0,
            hear: None,
        }
    }
}

/// The chord table's context on a chat tab: what the hidden shell runs (an agent, a full-screen program, a selection)
/// decides nothing about the chat's keys.
pub fn chat_context(ctx: KeyContext) -> KeyContext {
    KeyContext {
        full_screen: false,
        agent_guard: false,
        agent_here: false,
        agent_working: false,
        agent_selecting: false,
        ..ctx
    }
}

/// Does the app take this key from the chat's page? Flare's own chords, from the one chord table. Escape is always the
/// page's (it closes a menu of its own or stops the answer), also the second time. Plain Ctrl+F and Ctrl+C are too.
pub fn chat_takes(k: &KeyPress, ctx: &KeyContext) -> bool {
    k.down && k.vk != 0x1B && app_takes(k, &chat_context(*ctx))
}

/// The text a key types, when it types any: a letter, also one made with AltGr, and never a shortcut.
pub fn typed_text(ev: &KeyEvent) -> Option<String> {
    // AltGr reads as Ctrl and Alt together.
    if ev.meta || ev.ctrl != ev.alt {
        return None;
    }
    let text = match &ev.text {
        Some(t) => t.clone(),
        None if ev.key.chars().count() == 1 && !ev.ctrl => ev.key.clone(),
        None => return None,
    };
    (!text.is_empty() && !text.chars().any(char::is_control)).then_some(text)
}

/// The editing keys the page is told of when the window got them in its place (the contract's `edit`). Undo, redo, copy
/// and cut are not among them: a page without the keyboard may not touch the clipboard, and its undo is its own.
pub fn edit_key(ev: &KeyEvent, mac: bool) -> Option<EditKey> {
    let (command, word, other) = if mac {
        (ev.meta, ev.alt, ev.ctrl)
    } else {
        (ev.ctrl, ev.ctrl, ev.alt || ev.meta)
    };
    if other {
        return None;
    }
    if command && !ev.shift && !ev.alt && ev.key.eq_ignore_ascii_case("a") {
        return Some(EditKey {
            key: "SelectAll",
            shift: false,
            word: false,
        });
    }
    // Cmd with an arrow is a step of the Mac's own.
    if mac && command {
        return None;
    }
    let key = [
        "Backspace",
        "Delete",
        "ArrowLeft",
        "ArrowRight",
        "Home",
        "End",
        "ArrowUp",
        "ArrowDown",
        "PageUp",
        "PageDown",
    ]
    .into_iter()
    .find(|k| *k == ev.key)?;
    match key {
        // Shift and Delete cuts.
        "Delete" if ev.shift => return None,
        "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" if word => return None,
        _ => {}
    }
    Some(EditKey {
        key,
        shift: ev.shift && key != "Backspace",
        word,
    })
}

/// A key that only begins a letter: a dead key, or one the input method reads. Its letter comes after it to the same
/// window, so the keyboard stays where it is until then.
pub fn begins_a_letter(ev: &KeyEvent) -> bool {
    ev.text.is_none() && matches!(ev.key.as_str(), "Dead" | "Process")
}

impl WebCtl {
    // ---- the channel ----------------------------------------------------------------------------------------------

    /// The page's document, before the first chat is shown. A page that is up keeps the one it has.
    pub fn set_chat_doc(&mut self, doc: &str) {
        self.chat.doc = Arc::from(doc);
    }

    /// Who hears the page's messages: the raw text of each one, from the page's own address and at most 1 MB.
    pub fn set_chat_hear(&mut self, hear: ChatHear) {
        self.chat.hear = Some(hear);
    }

    /// Someone hears the page and fills it. Without one it is the test page.
    pub fn chat_is_heard(&self) -> bool {
        self.chat.hear.is_some()
    }

    /// Sends the page a message (one JSON object). False when no page is there to hear it: it says `ready` when it
    /// is, also after a crash, and then wants everything again.
    pub fn chat_post(&mut self, json: &str) -> bool {
        if self.chat.life != Life::Up {
            return false;
        }
        match self.backend.as_mut() {
            Some(b) => {
                b.post_to_view(&Slot::chat(), json);
                true
            }
            None => false,
        }
    }

    /// The one way to fill the page with the chat of `tab`: how it looks, its chat (`chat` with `all`), its stored draft,
    /// and only then what was typed for it meanwhile, so the draft takes no letter away. From now on the page draws that
    /// chat and may take the keyboard. Until this is called for the tab in front, the keys are held. False: no page is
    /// there.
    pub fn chat_show(
        &mut self,
        tab: &str,
        theme: Option<&str>,
        chat: &str,
        draft: Option<&str>,
    ) -> bool {
        if self.chat.life != Life::Up {
            return false;
        }
        for json in theme.into_iter().chain([chat]).chain(draft) {
            self.chat_post(json);
        }
        self.chat.drawn = Some(tab.to_string());
        self.chat_flush();
        // The next sync brings a page that knew no chat on screen.
        (self.post)(UiMsg::Web(WebMsgBox(WebMsg::ChatSettle)));
        true
    }

    /// The page is up and still draws another chat than the front tab's (or none): it wants the front tab's.
    pub fn chat_wants(&self) -> Option<&str> {
        let front = self.chat.front.as_deref()?;
        (self.chat.life == Life::Up && self.chat.drawn.as_deref() != Some(front)).then_some(front)
    }

    /// The page draws the chat of `tab` and hears what is sent.
    pub fn chat_draws(&self, tab: &str) -> bool {
        self.chat.life == Life::Up && self.chat.drawn.as_deref() == Some(tab)
    }

    // ---- what is typed while the page cannot take it --------------------------------------------------------------

    /// Puts text in the chat of `tab` at the caret: at once when the page draws that chat, else when it does.
    pub fn chat_insert(&mut self, tab: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        let held = self.chat.held.entry(tab.to_string()).or_default();
        let had: usize = held
            .iter()
            .map(|h| match h {
                Held::Text(t) => t.chars().count(),
                Held::Edit(_) | Held::Paste(_) => 0,
            })
            .sum();
        let room = HOLD_MAX.saturating_sub(had);
        if room == 0 {
            return;
        }
        let text: String = text.chars().take(room).collect();
        match held.last_mut() {
            Some(Held::Text(t)) => t.push_str(&text),
            _ => held.push(Held::Text(text)),
        }
        self.chat_flush();
    }

    /// An editing key for the chat of `tab` ([`edit_key`]), in its place among what was typed.
    pub fn chat_edit(&mut self, tab: &str, key: EditKey) {
        let held = self.chat.held.entry(tab.to_string()).or_default();
        if held.len() < HOLD_MAX {
            held.push(Held::Edit(key));
        }
        self.chat_flush();
    }

    /// A paste whose text is still being read: its place in what was typed is kept.
    pub fn chat_paste_begins(&mut self, tab: &str) -> u64 {
        self.chat.paste_seq += 1;
        let id = self.chat.paste_seq;
        self.chat
            .held
            .entry(tab.to_string())
            .or_default()
            .push(Held::Paste(id));
        id
    }

    /// The clipboard of a paste was read (empty: it held no text).
    pub(super) fn chat_paste_read(&mut self, id: u64, text: &str) {
        for held in self.chat.held.values_mut() {
            if let Some(i) = held.iter().position(|h| *h == Held::Paste(id)) {
                if text.is_empty() {
                    held.remove(i);
                } else {
                    held[i] = Held::Text(text.chars().take(HOLD_MAX).collect());
                }
            }
        }
        self.chat_flush();
    }

    /// Hands the page what is held for the chat it draws, in the order it was typed, up to a paste not read yet.
    fn chat_flush(&mut self) {
        let Some(tab) = self.chat.drawn.clone() else {
            return;
        };
        if self.chat.life != Life::Up || self.chat.front.as_deref() != Some(tab.as_str()) {
            return;
        }
        let Some(held) = self.chat.held.get_mut(&tab) else {
            return;
        };
        let ready = held
            .iter()
            .position(|h| matches!(h, Held::Paste(_)))
            .unwrap_or(held.len());
        let go: Vec<Held> = held.drain(..ready).collect();
        if held.is_empty() {
            self.chat.held.remove(&tab);
        }
        for h in go {
            let msg = match h {
                Held::Text(text) => json!({ "t": "insert", "chat": tab, "text": text }),
                Held::Edit(e) => {
                    let mut m = json!({ "t": "edit", "chat": tab, "key": e.key });
                    if e.shift {
                        m["shift"] = true.into();
                    }
                    if e.word {
                        m["word"] = true.into();
                    }
                    m
                }
                Held::Paste(_) => continue,
            };
            self.chat_post(&msg.to_string());
        }
    }

    // ---- the keyboard ---------------------------------------------------------------------------------------------

    /// The page has the keyboard, or was asked to take it.
    pub fn chat_has_keys(&self) -> bool {
        self.chat.focus || self.chat.asked
    }

    /// The page said that it has the keyboard.
    pub(super) fn chat_said_focus(&self) -> bool {
        self.chat.focus
    }

    /// The web panel's page was asked to take the keyboard and has not answered yet.
    pub fn panel_was_asked(&self) -> bool {
        self.chat.panel_asked.is_some() && self.chat.panel_asked == self.shown_tab
    }

    /// The web panel's page spoke of the keyboard: the wait for it is over.
    pub(super) fn chat_panel_answered(&mut self) {
        self.chat.panel_asked = None;
    }

    /// The web panel's page is asked to take the keyboard: it is not the chat's any more.
    pub(super) fn chat_yields_to_panel(&mut self, tab: &str) {
        self.chat_missed();
        self.chat.panel_asked = Some(tab.to_string());
    }

    /// The page can take the keyboard: it is up, on screen and draws the chat of the tab in front.
    pub fn chat_can_have_keys(&self) -> bool {
        self.chat.life == Life::Up
            && self.chat.phase == Phase::Live
            && self.chat.front.is_some()
            && self.chat.drawn == self.chat.front
    }

    /// Gives the page the keyboard, and its field the caret.
    pub fn chat_focus(&mut self) {
        if !self.chat_can_have_keys() {
            return;
        }
        self.chat.asked = true;
        self.chat.asks += 1;
        if let Some(b) = self.backend.as_mut() {
            b.focus_view(&Slot::chat());
        }
        if let Some(tab) = self.chat.front.clone() {
            self.chat_post(&json!({ "t": "focus", "chat": tab }).to_string());
        }
    }

    /// The window takes the keyboard back from the chat's page, also when the page has only been asked to take it.
    pub(super) fn chat_unfocus(&mut self, hwnd: Option<isize>) {
        #[cfg(not(windows))]
        let _ = hwnd;
        if !self.chat_has_keys() && self.chat.panel_asked.is_none() {
            return;
        }
        self.chat_missed();
        #[cfg(windows)]
        if let Some(h) = hwnd {
            // SAFETY: SetFocus on Flare's own live window, from its own thread.
            unsafe {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(h as *mut _);
            }
        }
    }

    /// A key of the chat's reached the window: whatever was said before, no page has the keyboard.
    pub fn chat_missed(&mut self) {
        self.chat.focus = false;
        self.chat.asked = false;
        self.chat.panel_asked = None;
    }

    /// The chat's key question for the browser's hook. It has no second Escape: that is the web panel's.
    pub(super) fn chat_key_filter(&self) -> KeyFilter {
        let keys = Rc::clone(&self.chat.keys);
        Rc::new(move |k: &KeyPress| chat_takes(k, &keys.get()))
    }

    // ---- the page in the window -------------------------------------------------------------------------------------

    /// Follows the window: opens the page the first time a chat is in front, moves, shows and hides it, and closes it
    /// when `any` says that no chat tab is left. `front` is the chat tab in front. After [`WebCtl::sync`].
    pub fn sync_chat(&mut self, app: &AppWindow, front: Option<&str>, any: bool, ctx: KeyContext) {
        self.chat.keys.set(ctx);
        self.chat.front = front.map(str::to_string);
        app.set_chat_on(front.is_some());
        if !any {
            self.close_chat(app);
            return;
        }
        let rect = phys_rect(
            app.get_chat_x(),
            app.get_chat_y(),
            app.get_chat_w(),
            app.get_chat_h(),
            app.get_scale(),
        );
        let on_screen =
            front.is_some() && app.get_front_kind() == 0 && !rect.is_empty() && !self.occluded;
        if on_screen && self.chat.life == Life::None && !self.closed {
            self.open_chat(rect);
        }
        // Nothing to show before the page draws a chat: its place says that it starts.
        let up = on_screen && self.chat.life == Life::Up && self.chat.drawn.is_some();
        let want = web::web_show(up, true, app.get_chat_covered());
        self.chat.token += 1;
        let (phase, acts) = web::step(self.chat.phase, want, self.chat.token);
        self.chat.phase = phase;
        // Moved before it shows, so it never flashes at its old place.
        if up && self.chat.bounds != Some(rect) {
            self.chat.bounds = Some(rect);
            if let Some(b) = self.backend.as_mut() {
                b.set_view_bounds(&Slot::chat(), rect);
            }
        }
        for a in acts {
            self.chat_act(app, a);
        }
        // A page that went while a menu hid it leaves no picture of itself: its place says what happened.
        if self.chat.life != Life::Up && app.get_chat_has_still() {
            self.chat_act(app, Act::DropStill);
        }
        let (line, again) = match self.chat.life {
            Life::Down(line, again) => (line, again),
            Life::Starting | Life::Back => (STARTING_LINE, false),
            Life::Up if self.chat.drawn.is_none() => (STARTING_LINE, false),
            Life::None | Life::Up => ("", false),
        };
        app.set_chat_line(line.into());
        app.set_chat_again(again);
        self.chat_flush();
    }

    fn open_chat(&mut self, rect: PhysRect) {
        let doc = Arc::clone(&self.chat.doc);
        self.chat.life = Life::Starting;
        self.chat.phase = Phase::Hidden;
        self.chat.bounds = Some(rect);
        self.chat.drawn = None;
        let post = Arc::clone(&self.post);
        crate::timer_registry::set(CHAT_START_TIMER, CHAT_START_MS, false, move || {
            post(UiMsg::Web(WebMsgBox(WebMsg::ChatStartOver)));
        });
        let made = self
            .backend()
            .is_some_and(|b| b.open_chat(doc, rect, false));
        if !made {
            self.chat_down(NONE_LINE, false);
        }
    }

    fn chat_act(&mut self, app: &AppWindow, a: Act) {
        match a {
            Act::Show | Act::Hide => {
                if let Some(b) = self.backend.as_mut() {
                    b.set_view_visible(&Slot::chat(), a == Act::Show);
                }
            }
            Act::Capture(token) => {
                // A page that hangs never answers: the timeout stands in for it (a still of nothing).
                self.chat_hides_in(CAPTURE_TIMEOUT_MS, token);
                if let Some(b) = self.backend.as_mut() {
                    b.capture_view(&Slot::chat(), token);
                }
            }
            Act::DropStill => {
                app.set_chat_has_still(false);
                app.set_chat_still(Image::default());
            }
        }
    }

    /// The page of the capture `token` is hidden after `ms`, whatever came by then.
    fn chat_hides_in(&self, ms: u64, token: u64) {
        let post = Arc::clone(&self.post);
        crate::timer_registry::set(CHAT_CAPTURE_TIMER, ms, false, move || {
            post(UiMsg::Web(WebMsgBox(WebMsg::ChatStill {
                token,
                image: None,
            })));
        });
    }

    /// The page is hidden now: its picture stands in its place, or there is none yet.
    fn chat_captured(&mut self, app: &AppWindow, token: u64) {
        let Some((phase, acts)) = web::captured(self.chat.phase, token) else {
            return;
        };
        crate::timer_registry::clear(CHAT_CAPTURE_TIMER);
        self.chat.phase = phase;
        self.chat.still_token = token;
        for a in acts {
            self.chat_act(app, a);
        }
    }

    /// The picture, decoded; none: the time for it is up, or there is none.
    pub(super) fn on_chat_still(
        &mut self,
        app: &AppWindow,
        token: u64,
        image: Option<SharedPixelBuffer<Rgba8Pixel>>,
    ) {
        let Some(buf) = image else {
            self.chat_captured(app, token);
            return;
        };
        let covers = self.chat.phase == Phase::Capturing(token);
        if covers || (self.chat.phase == Phase::Still && token == self.chat.still_token) {
            app.set_chat_still(Image::from_rgba8(buf));
            app.set_chat_has_still(true);
        }
        if covers {
            // The page is still over it, and goes when the window has drawn it: no empty ground between the two.
            self.chat_hides_in(STILL_DRAWN_MS, token);
        }
    }

    /// The page never said `ready`.
    pub(super) fn on_chat_start_over(&mut self) {
        if self.chat.life == Life::Starting {
            self.chat_down(FAILED_LINE, true);
        }
    }

    /// The page's process ended. Once it comes back by itself.
    fn chat_ended(&mut self) {
        if !matches!(self.chat.life, Life::Starting | Life::Up) {
            return;
        }
        let again = self.chat.came_back;
        log::warn!(
            "the chat's page ended (it comes back by itself: {})",
            !again
        );
        self.chat_down(ENDED_LINE, true);
        if again {
            return;
        }
        self.chat.came_back = true;
        self.chat.life = Life::Back;
        let post = Arc::clone(&self.post);
        crate::timer_registry::set(CHAT_BACK_TIMER, CHAT_BACK_MS, false, move || {
            post(UiMsg::Web(WebMsgBox(WebMsg::ChatBack)));
        });
    }

    /// The page that ended may come back: the sync after this opens it when a chat is in front.
    pub(super) fn on_chat_back(&mut self) {
        if self.chat.life == Life::Back {
            self.chat.life = Life::None;
        }
    }

    /// The page is gone: its view is closed, the keyboard is the window's, and the line stands in its place. What is
    /// held stays held for the next page.
    fn chat_down(&mut self, line: &'static str, again: bool) {
        let hwnd = self.hwnd;
        // Also when the page has said that it lost the keyboard: the system's focus may still be on its window, which
        // goes now, and every key after it with it.
        self.chat.asked |= !self.has_focus;
        self.chat_unfocus(hwnd);
        self.chat_view_closed();
        self.chat.life = Life::Down(line, again);
    }

    fn chat_view_closed(&mut self) {
        crate::timer_registry::clear(CHAT_START_TIMER);
        crate::timer_registry::clear(CHAT_BACK_TIMER);
        crate::timer_registry::clear(CHAT_CAPTURE_TIMER);
        if self.chat.life != Life::None
            && let Some(b) = self.backend.as_mut()
        {
            b.close_view(&Slot::chat());
        }
        self.chat.life = Life::None;
        self.chat.phase = Phase::Hidden;
        self.chat.drawn = None;
        self.chat.bounds = None;
        self.chat.started_nav = None;
    }

    /// Try again: the next sync opens the page anew.
    pub fn chat_again(&mut self) {
        if matches!(self.chat.life, Life::Down(_, true)) {
            self.chat.life = Life::None;
            self.chat.came_back = false;
        }
    }

    /// No chat tab is left: the page and what it holds go, and the browser with them when nothing else uses it.
    fn close_chat(&mut self, app: &AppWindow) {
        self.chat.held.clear();
        self.chat.came_back = false;
        if self.chat.life == Life::None {
            return;
        }
        let hwnd = self.hwnd;
        self.chat_unfocus(hwnd);
        self.chat_view_closed();
        self.chat_act(app, Act::DropStill);
        app.set_chat_line("".into());
        app.set_chat_again(false);
        self.drop_idle_backend();
    }

    /// The tab is gone or shows its terminal: what was held for its chat goes.
    pub fn chat_forget(&mut self, tab: &str) {
        self.chat.held.remove(tab);
        if self.chat.drawn.as_deref() == Some(tab) {
            self.chat.drawn = None;
        }
    }

    /// The window is ending.
    pub(super) fn chat_ends(&mut self) {
        crate::timer_registry::clear(CHAT_START_TIMER);
        crate::timer_registry::clear(CHAT_BACK_TIMER);
        crate::timer_registry::clear(CHAT_CAPTURE_TIMER);
        let (doc, hear) = (Arc::clone(&self.chat.doc), self.chat.hear.take());
        self.chat = ChatView {
            doc,
            hear,
            ..ChatView::default()
        };
    }

    /// No chat is made or being made.
    pub(super) fn chat_idle(&self) -> bool {
        matches!(self.chat.life, Life::None | Life::Back | Life::Down(..))
    }

    /// What the chat's view said.
    pub(super) fn on_chat_event(&mut self, app: &AppWindow, out: &mut Vec<WebOut>, e: WebEvent) {
        match e {
            WebEvent::ChatMessage { json } => {
                // `ready` is the one word the view itself listens for: the page is there, new and empty.
                let ready = serde_json::from_str::<Value>(&json)
                    .is_ok_and(|v| v.get("t").and_then(Value::as_str) == Some("ready"));
                if ready && matches!(self.chat.life, Life::Starting | Life::Up) {
                    crate::timer_registry::clear(CHAT_START_TIMER);
                    self.chat.life = Life::Up;
                    self.chat.drawn = None;
                }
                if let Some(hear) = &self.chat.hear {
                    hear(&json);
                }
            }
            WebEvent::Key { key, .. } => out.push(WebOut::ChatKey(key)),
            WebEvent::Focus { has, .. } => {
                // Its own doing (a click in the page) when nobody asked it to.
                let clicked = has && self.chat.asks == 0;
                self.chat.asks = if has {
                    self.chat.asks.saturating_sub(1)
                } else {
                    0
                };
                self.chat.focus = has;
                self.chat.asked = false;
                if has {
                    // Only one page has the keyboard.
                    self.has_focus = false;
                }
                if clicked {
                    out.push(WebOut::ChatClicked);
                }
                out.push(WebOut::PageFocus(has));
            }
            WebEvent::Still { token, png, .. } => {
                let first = self.chat.phase == Phase::Capturing(token);
                // A busy PC takes longer than the page may stay over a menu: the page went without its picture, and the
                // picture takes the empty place when it comes.
                let late = self.chat.phase == Phase::Still && self.chat.still_token == token;
                match png {
                    Some(bytes) if first || late => {
                        if first {
                            // The page answered, so it does not hang: the picture gets its own time to be read.
                            self.chat_hides_in(CAPTURE_TIMEOUT_MS, token);
                        }
                        let post = Arc::clone(&self.post);
                        decode_png("flare-chat-still", bytes, move |image| {
                            post(UiMsg::Web(WebMsgBox(WebMsg::ChatStill { token, image })));
                        });
                    }
                    Some(_) => {}
                    None => self.chat_captured(app, token),
                }
            }
            WebEvent::Loading { nav, .. } => self.chat.started_nav = Some(nav),
            WebEvent::Loaded { ok: false, nav, .. } if self.chat.started_nav == Some(nav) => {
                self.chat_down(FAILED_LINE, true);
            }
            WebEvent::Failed {
                missing_runtime, ..
            } => {
                let line = if missing_runtime {
                    RUNTIME_LINE
                } else {
                    FAILED_LINE
                };
                self.chat_down(line, true);
            }
            WebEvent::Gone { .. } => self.chat_ended(),
            _ => {}
        }
    }
}
