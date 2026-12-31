//! A web backend with no browser, for the panel logic's tests: it keeps the views it was asked for (by
//! slot), records every call and lets a test play the browser's part by sending events. A tab's panel is
//! recorded as it always was (`Call::OpenApp`, `Call::Close` with the tab); a bar or a background page has calls
//! of its own that name the slot.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use flare_surfaces::app::AppSpec;
use flare_surfaces::hostproxy::Side;
use flare_surfaces::page_look::PageAsk;
use flare_surfaces::web::PhysRect;

use crate::backend::{
    ControllerProbe, ImeInput, KeyFilter, KeyInput, Nav, Pointer, PopupProbe, Sink, Slot,
    ViewFrame, ViewLife, ViewSink, WebBackend, WebEvent,
};
use crate::remote::{Computer, RemoteBrowser, side_for};
use crate::seal::{Seal, chat_seal, plugin_seal};

/// One call the window made.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    Open {
        tab: String,
        url: String,
        bounds: PhysRect,
        visible: bool,
    },
    /// A mini-app view was asked for.
    OpenApp {
        tab: String,
        app: AppSpec,
        bounds: PhysRect,
        visible: bool,
    },
    /// A view in a linked computer's browsers was asked for.
    OpenRemote {
        tab: String,
        computer: Computer,
        url: String,
        bounds: PhysRect,
        visible: bool,
    },
    Navigate(String, String),
    Go(String, Nav),
    Bounds(String, PhysRect),
    Visible(String, bool),
    /// The size and the colours of the tab's page (`set_page`).
    Page(String, PageAsk),
    /// The parent window moved (the browser was told).
    ParentMoved,
    Capture(String, u64),
    Focus(String),
    Close(String),
    /// `close_all` (the window is ending).
    CloseAll,
    /// The answer to a download: its id and whether it may be saved.
    Download(u64, bool),
    /// The answer to a page's dialog: its id, OK (true) or Cancel, and a prompt's text.
    Dialog(u64, bool, String),
    /// The person's sign-in: its id, the user name and the password.
    SignIn(u64, String, String),
    /// The browser's own file picker allowed (true) or kept from the page (rule 1781).
    NativeUi(String, bool),
    /// The print preview shown for the panel of a tab (or its pop-up).
    Print(String, Option<u64>),
    Script(String, u64, String),
    Zoom(String, f64),
    /// A DevTools Protocol call: tab, id, method and params.
    Cdp(String, u64, String, String),
    /// A message posted to a mod's page: tab and JSON text.
    Post(String, String),
    /// A view was asked for in a slot that is not a tab's panel (a bar, a background page).
    OpenView {
        slot: Slot,
        app: AppSpec,
        bounds: PhysRect,
        visible: bool,
    },
    /// The chat's view was asked for.
    OpenChat {
        bounds: PhysRect,
        visible: bool,
    },
    /// The chat's page got the keyboard.
    FocusView(Slot),
    /// A still of the chat's page.
    CaptureView(Slot, u64),
    ViewBounds(Slot, PhysRect),
    ViewVisible(Slot, bool),
    CloseView(Slot),
    /// A message posted to the page in a slot that is not a tab's panel.
    PostView(Slot, String),
    /// The pointer over an off-screen view (a backend that draws, macOS).
    Pointer(Slot, Pointer),
    /// A key for an off-screen view.
    Key(Slot, KeyInput),
    Ime(Slot, ImeInput),
    /// The window took the keyboard back from the tab's page.
    Blur(String),
    /// The strip's Close: the pop-up on top of the tab's page.
    ClosePopup(String),
    /// A find in the tab's page: the text, forward, again.
    Find(String, String, bool, bool),
    StopFind(String),
}

/// How a test plays the page's DevTools: method and params in, the answer out.
pub type CdpResponder = Box<dyn FnMut(&str, &str) -> Result<String, String>>;

/// A view as the fake holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct FakeView {
    pub url: String,
    pub app: Option<AppSpec>,
    /// A linked computer's view: the computer, and which of its two browsers shows the page.
    pub remote: Option<(Computer, Side)>,
    pub bounds: PhysRect,
    pub visible: bool,
    /// The walls of a mod's or plugin's view, as the host would apply them (None for anything else).
    pub seal: Option<Seal>,
    /// What the page was last asked (`set_page`); never anything for a mini-app or a plugin.
    pub page: PageAsk,
}

/// What a test sees of the fake from outside (the window owns the fake itself).
#[derive(Default)]
pub struct FakeState {
    pub calls: Vec<Call>,
    pub views: BTreeMap<Slot, FakeView>,
    /// When set, `open` answers `Failed` instead of making a view.
    pub fail: Option<(String, bool)>,
    /// When set, a still answers with this PNG (else None: it could not be taken).
    pub still: Option<Vec<u8>>,
    /// When set, a still is never answered (a page that is hung).
    pub still_silent: bool,
    pub filter: Option<KeyFilter>,
    pub chat_filter: Option<KeyFilter>,
    /// The document the chat's view was opened with last.
    pub chat_doc: Option<Arc<str>>,
    /// When set, this backend has no chat (the Mac's, for now).
    pub no_chat: bool,
    /// When set, the chat's view is made but the browser does not say so yet (an engine that starts).
    pub chat_starting: bool,
    /// Answers a DevTools call at once with this (else the call stays unanswered, like a hung page).
    pub cdp: Option<CdpResponder>,
    /// When set, the fake draws off screen (as the macOS backend does): every view's picture is this one.
    pub frame: Option<ViewFrame>,
    /// The pop-ups over each tab's page, by site, the one on top last ([`FakeWeb::open_popup`]).
    pub popups: BTreeMap<String, Vec<String>>,
    /// The life of each slot's view, as the host ties its handlers to it: it ends when the view is closed or replaced.
    pub lives: BTreeMap<Slot, ViewLife>,
}

impl FakeState {
    /// The slot has a new view: the old one's life ends.
    fn born(&mut self, slot: &Slot) {
        if let Some(old) = self.lives.insert(slot.clone(), ViewLife::new()) {
            old.end();
        }
    }

    /// The slot's view is gone.
    fn died(&mut self, slot: &Slot) {
        if let Some(old) = self.lives.remove(slot) {
            old.end();
        }
    }
}

#[derive(Clone)]
pub struct FakeWeb {
    pub state: Rc<RefCell<FakeState>>,
    sink: Sink,
}

impl FakeWeb {
    pub fn new(sink: Sink) -> Self {
        Self {
            state: Rc::new(RefCell::new(FakeState::default())),
            sink,
        }
    }

    /// Plays the browser: tells the window something.
    pub fn say(&self, e: WebEvent) {
        (self.sink)(e);
    }

    /// Plays the chat's page posting `json`: the window hears it only when it passes the rule the hosts share.
    pub fn chat_says(&self, json: &str) {
        self.chat_says_from(flare_surfaces::chatview::URL, json);
    }

    /// As [`FakeWeb::chat_says`], from a page at `source`.
    pub fn chat_says_from(&self, source: &str, json: &str) {
        let sink = self.view_sink(&Slot::chat());
        if let Some(sink) = sink
            && flare_surfaces::chatview::message_ok(source, json)
        {
            let json = json.to_string();
            sink.send(|_| WebEvent::ChatMessage { json });
        }
    }

    /// Plays an event of the chat's view.
    pub fn chat_event(&self, make: impl FnOnce(String) -> WebEvent) {
        if let Some(sink) = self.view_sink(&Slot::chat()) {
            sink.send(make);
        }
    }

    pub fn calls(&self) -> Vec<Call> {
        self.state.borrow().calls.clone()
    }

    /// Plays a page of the tab opening a pop-up from `site`: it goes on top of the tab's stack and the window is
    /// told, as the host does once the pop-up's view exists.
    pub fn open_popup(&self, tab: &str, site: &str) {
        let sites = {
            let mut s = self.state.borrow_mut();
            let stack = s.popups.entry(tab.to_string()).or_default();
            stack.push(site.to_string());
            stack.clone()
        };
        self.say(WebEvent::Popups {
            tab: tab.into(),
            sites,
        });
    }

    /// The sites of the pop-ups over the tab's page, the one on top last.
    pub fn popups(&self, tab: &str) -> Vec<String> {
        self.state
            .borrow()
            .popups
            .get(tab)
            .cloned()
            .unwrap_or_default()
    }

    /// The view of `slot`, as the fake holds it.
    pub fn view(&self, slot: &Slot) -> Option<FakeView> {
        self.state.borrow().views.get(slot).cloned()
    }

    /// Where the slot's view as it is now sends its events, as the host's handlers hold it: a test keeps it to play a
    /// late event of a view that was closed or replaced since (it is then heard by no one).
    pub fn view_sink(&self, slot: &Slot) -> Option<ViewSink> {
        let s = self.state.borrow();
        s.lives
            .get(slot)
            .map(|life| ViewSink::of_view(&self.sink, slot, life))
    }
}

/// The call that closes the view of `slot`: a tab's panel is recorded by its tab, as it always was.
fn close_call(slot: &Slot) -> Call {
    if slot.is_panel() {
        Call::Close(slot.owner.clone())
    } else {
        Call::CloseView(slot.clone())
    }
}

impl FakeWeb {
    /// A web page's view: the person's own browser's, or a linked computer's.
    fn put_page(
        &mut self,
        tab: &str,
        remote: Option<Computer>,
        url: &str,
        bounds: PhysRect,
        visible: bool,
    ) {
        let slot = Slot::panel(tab);
        let mut s = self.state.borrow_mut();
        // A view of the other kind is closed first, as the real host does.
        if s.views
            .get(&slot)
            .is_some_and(|v| v.app.is_some() || v.remote.map(|r| r.0) != remote)
        {
            s.calls.push(Call::Close(tab.into()));
            s.views.remove(&slot);
            s.died(&slot);
        }
        s.calls.push(match remote {
            None => Call::Open {
                tab: tab.into(),
                url: url.into(),
                bounds,
                visible,
            },
            Some(computer) => Call::OpenRemote {
                tab: tab.into(),
                computer,
                url: url.into(),
                bounds,
                visible,
            },
        });
        if let Some((why, missing_runtime)) = s.fail.clone() {
            drop(s);
            (self.sink)(WebEvent::Failed {
                tab: tab.into(),
                why,
                missing_runtime,
            });
            return;
        }
        // The same page's view only goes on: it keeps its size and colours.
        let page = s.views.get(&slot).map(|v| v.page).unwrap_or_default();
        if !s.views.contains_key(&slot) {
            s.born(&slot);
        }
        s.views.insert(
            slot,
            FakeView {
                url: url.into(),
                app: None,
                remote: remote.map(|c| (c, side_for(url))),
                bounds,
                visible,
                seal: None,
                page,
            },
        );
        drop(s);
        (self.sink)(WebEvent::Ready { tab: tab.into() });
    }
}

impl WebBackend for FakeWeb {
    fn open(&mut self, tab: &str, url: &str, bounds: PhysRect, visible: bool) {
        self.put_page(tab, None, url, bounds, visible);
    }

    fn open_remote(
        &mut self,
        tab: &str,
        remote: &RemoteBrowser,
        url: &str,
        bounds: PhysRect,
        visible: bool,
    ) {
        self.put_page(tab, Some(remote.computer), url, bounds, visible);
    }

    fn computer_of(&self, tab: &str) -> Option<Computer> {
        let v = self.view(&Slot::panel(tab))?;
        v.remote.map(|(computer, _)| computer)
    }

    fn open_view(&mut self, slot: &Slot, app: AppSpec, bounds: PhysRect, visible: bool) {
        let events = ViewSink::new(&self.sink, slot);
        let mut s = self.state.borrow_mut();
        // A view of anything else (another app, a page) is closed first, as the real host does.
        if s.views
            .get(slot)
            .is_some_and(|v| v.app.as_ref().map(|a| &a.host) != Some(&app.host))
        {
            s.calls.push(close_call(slot));
            s.views.remove(slot);
            s.died(slot);
        }
        s.calls.push(if slot.is_panel() {
            Call::OpenApp {
                tab: slot.owner.clone(),
                app: app.clone(),
                bounds,
                visible,
            }
        } else {
            Call::OpenView {
                slot: slot.clone(),
                app: app.clone(),
                bounds,
                visible,
            }
        });
        let refused = (!slot.is_panel() && app.module.is_none())
            .then(|| ("only a plugin's page opens here".to_string(), false));
        if let Some((why, missing_runtime)) = refused.or_else(|| s.fail.clone()) {
            drop(s);
            events.send(|tab| WebEvent::Failed {
                tab,
                why,
                missing_runtime,
            });
            return;
        }
        let seal = app.module.is_some().then(|| plugin_seal(slot.kind));
        if !s.views.contains_key(slot) {
            s.born(slot);
        }
        s.views.insert(
            slot.clone(),
            FakeView {
                url: app.url.clone(),
                app: Some(app),
                remote: None,
                bounds,
                visible,
                seal,
                page: PageAsk::default(),
            },
        );
        drop(s);
        events.send(|tab| WebEvent::Ready { tab });
    }

    fn open_chat(&mut self, doc: Arc<str>, bounds: PhysRect, visible: bool) -> bool {
        let slot = Slot::chat();
        let mut s = self.state.borrow_mut();
        if s.no_chat {
            return false;
        }
        s.calls.push(Call::OpenChat { bounds, visible });
        s.chat_doc = Some(doc);
        if let Some((why, missing_runtime)) = s.fail.clone() {
            drop(s);
            ViewSink::new(&self.sink, &slot).send(|tab| WebEvent::Failed {
                tab,
                why,
                missing_runtime,
            });
            return true;
        }
        if !s.views.contains_key(&slot) {
            s.born(&slot);
        }
        let app = flare_surfaces::chatview::spec();
        s.views.insert(
            slot.clone(),
            FakeView {
                url: app.url.clone(),
                app: Some(app),
                bounds,
                visible,
                seal: Some(chat_seal()),
                remote: None,
                page: PageAsk::default(),
            },
        );
        let starting = s.chat_starting;
        drop(s);
        if !starting {
            self.chat_event(|tab| WebEvent::Ready { tab });
        }
        true
    }

    fn focus_view(&mut self, slot: &Slot) {
        if slot.is_panel() {
            self.focus(&slot.owner);
        } else {
            self.state
                .borrow_mut()
                .calls
                .push(Call::FocusView(slot.clone()));
        }
    }

    fn capture_view(&mut self, slot: &Slot, token: u64) {
        if slot.is_panel() {
            self.capture_still(&slot.owner, token);
            return;
        }
        let png = {
            let mut s = self.state.borrow_mut();
            s.calls.push(Call::CaptureView(slot.clone(), token));
            if s.still_silent {
                return;
            }
            s.still.clone()
        };
        ViewSink::new(&self.sink, slot).send(|tab| WebEvent::Still { tab, token, png });
    }

    fn set_chat_key_filter(&mut self, filter: KeyFilter) {
        self.state.borrow_mut().chat_filter = Some(filter);
    }

    fn navigate(&mut self, tab: &str, url: &str) {
        let mut s = self.state.borrow_mut();
        s.calls.push(Call::Navigate(tab.into(), url.into()));
        if let Some(v) = s.views.get_mut(&Slot::panel(tab)) {
            v.url = url.into();
            // The computer's other browser, as the host changes to it.
            v.remote = v.remote.map(|(computer, _)| (computer, side_for(url)));
        }
    }

    fn go(&mut self, tab: &str, nav: Nav) {
        self.state
            .borrow_mut()
            .calls
            .push(Call::Go(tab.into(), nav));
    }

    fn set_view_bounds(&mut self, slot: &Slot, bounds: PhysRect) {
        let mut s = self.state.borrow_mut();
        s.calls.push(if slot.is_panel() {
            Call::Bounds(slot.owner.clone(), bounds)
        } else {
            Call::ViewBounds(slot.clone(), bounds)
        });
        if let Some(v) = s.views.get_mut(slot) {
            v.bounds = bounds;
        }
    }

    fn set_page(&mut self, tab: &str, ask: PageAsk) {
        let mut s = self.state.borrow_mut();
        s.calls.push(Call::Page(tab.into(), ask));
        if let Some(v) = s
            .views
            .get_mut(&Slot::panel(tab))
            .filter(|v| v.app.is_none())
        {
            v.page = ask;
        }
    }

    fn parent_moved(&mut self) {
        self.state.borrow_mut().calls.push(Call::ParentMoved);
    }

    fn set_view_visible(&mut self, slot: &Slot, visible: bool) {
        let mut s = self.state.borrow_mut();
        s.calls.push(if slot.is_panel() {
            Call::Visible(slot.owner.clone(), visible)
        } else {
            Call::ViewVisible(slot.clone(), visible)
        });
        if let Some(v) = s.views.get_mut(slot) {
            v.visible = visible;
        }
    }

    fn capture_still(&mut self, tab: &str, token: u64) {
        let png = {
            let mut s = self.state.borrow_mut();
            s.calls.push(Call::Capture(tab.into(), token));
            if s.still_silent {
                return;
            }
            s.still.clone()
        };
        (self.sink)(WebEvent::Still {
            tab: tab.into(),
            token,
            png,
        });
    }

    fn focus(&mut self, tab: &str) {
        self.state.borrow_mut().calls.push(Call::Focus(tab.into()));
    }

    fn close_view(&mut self, slot: &Slot) {
        let mut s = self.state.borrow_mut();
        s.calls.push(close_call(slot));
        s.views.remove(slot);
        s.died(slot);
        // A panel's pop-ups go with it, as the host closes them.
        if slot.is_panel() {
            s.popups.remove(&slot.owner);
        }
    }

    fn close_popup(&mut self, tab: &str) {
        let sites = {
            let mut s = self.state.borrow_mut();
            s.calls.push(Call::ClosePopup(tab.into()));
            let Some(stack) = s.popups.get_mut(tab) else {
                return;
            };
            stack.pop();
            let left = stack.clone();
            if left.is_empty() {
                s.popups.remove(tab);
            }
            left
        };
        self.say(WebEvent::Popups {
            tab: tab.into(),
            sites,
        });
    }

    fn close_all(&mut self) {
        let mut s = self.state.borrow_mut();
        let slots: Vec<Slot> = s.views.keys().cloned().collect();
        for slot in slots {
            s.calls.push(close_call(&slot));
        }
        s.calls.push(Call::CloseAll);
        s.views.clear();
        for (_, life) in std::mem::take(&mut s.lives) {
            life.end();
        }
        s.popups.clear();
    }

    fn answer_download(&mut self, id: u64, save: bool) {
        self.state.borrow_mut().calls.push(Call::Download(id, save));
    }

    fn answer_dialog(&mut self, id: u64, accept: bool, text: &str) {
        self.state
            .borrow_mut()
            .calls
            .push(Call::Dialog(id, accept, text.to_string()));
    }

    fn answer_sign_in(&mut self, id: u64, user: &str, password: &str) {
        self.state.borrow_mut().calls.push(Call::SignIn(
            id,
            user.to_string(),
            password.to_string(),
        ));
    }

    fn allow_native_ui(&mut self, tab: &str, on: bool) {
        self.state
            .borrow_mut()
            .calls
            .push(Call::NativeUi(tab.to_string(), on));
    }

    fn show_print(&mut self, tab: &str, popup: Option<u64>) {
        self.state
            .borrow_mut()
            .calls
            .push(Call::Print(tab.to_string(), popup));
    }

    fn pump(&mut self) {}

    fn runtime_checked(&mut self, _result: Result<String, String>) {}

    fn controllers(&self) -> usize {
        self.state.borrow().views.len()
    }

    fn set_key_filter(&mut self, filter: KeyFilter) {
        self.state.borrow_mut().filter = Some(filter);
    }

    fn cdp(&mut self, tab: &str, id: u64, method: &str, params: &str) {
        let answer = {
            let mut s = self.state.borrow_mut();
            s.calls
                .push(Call::Cdp(tab.into(), id, method.into(), params.into()));
            if !s.views.contains_key(&Slot::panel(tab)) {
                Some(Err("no web view".to_string()))
            } else {
                s.cdp.as_mut().map(|f| f(method, params))
            }
        };
        if let Some(result) = answer {
            (self.sink)(WebEvent::Cdp {
                tab: tab.into(),
                id,
                result,
            });
        }
    }

    fn post_to_view(&mut self, slot: &Slot, json: &str) {
        let mut s = self.state.borrow_mut();
        // Only a mod's view has a bridge, and the chat a channel.
        if s.views.get(slot).is_some_and(|v| {
            v.app
                .as_ref()
                .is_some_and(|a| a.module.is_some() || flare_surfaces::chatview::is_chat(a))
        }) {
            s.calls.push(if slot.is_panel() {
                Call::Post(slot.owner.clone(), json.into())
            } else {
                Call::PostView(slot.clone(), json.into())
            });
        }
    }

    fn set_zoom(&mut self, tab: &str, factor: f64) {
        self.state
            .borrow_mut()
            .calls
            .push(Call::Zoom(tab.into(), factor));
    }

    fn run_script(&mut self, tab: &str, id: u64, js: &str) {
        self.state
            .borrow_mut()
            .calls
            .push(Call::Script(tab.into(), id, js.into()));
    }

    fn frame(&self, slot: &Slot) -> Option<ViewFrame> {
        let s = self.state.borrow();
        s.views.get(slot)?;
        s.frame.clone()
    }

    fn pointer(&mut self, slot: &Slot, p: Pointer) {
        self.state
            .borrow_mut()
            .calls
            .push(Call::Pointer(slot.clone(), p));
    }

    fn key(&mut self, slot: &Slot, k: KeyInput) {
        self.state
            .borrow_mut()
            .calls
            .push(Call::Key(slot.clone(), k));
    }

    fn ime(&mut self, slot: &Slot, i: ImeInput) {
        self.state
            .borrow_mut()
            .calls
            .push(Call::Ime(slot.clone(), i));
    }

    fn blur(&mut self, tab: &str) {
        self.state.borrow_mut().calls.push(Call::Blur(tab.into()));
    }

    fn find(&mut self, tab: &str, text: &str, forward: bool, again: bool) {
        self.state
            .borrow_mut()
            .calls
            .push(Call::Find(tab.into(), text.into(), forward, again));
    }

    fn stop_find(&mut self, tab: &str) {
        self.state
            .borrow_mut()
            .calls
            .push(Call::StopFind(tab.into()));
    }

    fn probe_view(&self, slot: &Slot) -> Option<ControllerProbe> {
        let s = self.state.borrow();
        let popups = s
            .popups
            .get(&slot.owner)
            .filter(|_| slot.is_panel())
            .map_or(0, Vec::len);
        s.views.get(slot).map(|v| ControllerProbe {
            popups: vec![
                PopupProbe {
                    bounds: v.bounds,
                    visible: v.visible,
                    url: String::new(),
                    autofill: v.remote.is_none(),
                };
                popups
            ],
            bounds: v.bounds,
            visible: v.visible,
            url: v.url.clone(),
            profile: v.app.as_ref().map_or(String::new(), |a| match &a.module {
                // A mod keeps its own profile, apart from the mini-apps' private one.
                Some(m) => flare_surfaces::modview::profile_name(&m.id),
                None => flare_surfaces::app::PROFILE_NAME.to_string(),
            }),
            private: v.app.as_ref().is_some_and(|a| a.module.is_none()),
            autofill: v.app.is_none() && v.remote.is_none(),
            muted: v.remote.is_some() && !v.visible,
            ..ControllerProbe::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::remote::tests::browser;

    #[test]
    fn a_linked_computers_page_is_never_in_the_persons_browser() {
        let mut web = FakeWeb::new(std::sync::Arc::new(|_| {}));
        let (at, own) = (PhysRect::default(), "http://localhost:3000/");
        let (a, b) = (Computer::new("a", "key"), Computer::new("b", "key"));
        web.open("t", own, at, true);
        assert_eq!(web.computer_of("t"), None);
        web.open_remote("t", &browser(a), own, at, true);
        assert_eq!(web.computer_of("t"), Some(a));
        let side = |web: &FakeWeb| web.view(&Slot::panel("t")).unwrap().remote.unwrap();
        assert_eq!(side(&web), (a, Side::Host));
        web.navigate("t", "https://example.com/");
        assert_eq!(side(&web), (a, Side::Public));
        web.open_remote("t", &browser(b), own, at, true);
        assert_eq!(web.computer_of("t"), Some(b));
        web.open("t", own, at, true);
        assert_eq!(web.computer_of("t"), None);
    }

    fn with_sink() -> (FakeWeb, Arc<Mutex<Vec<String>>>) {
        let said: Arc<Mutex<Vec<String>>> = Arc::default();
        let keep = Arc::clone(&said);
        let fake = FakeWeb::new(Arc::new(move |e| {
            let line = match e {
                WebEvent::View { slot, event } => match *event {
                    WebEvent::ChatMessage { json } => format!("{}:{json}", slot.kind.name()),
                    other => format!("{}:{}", slot.kind.name(), other.kind()),
                },
                other => other.kind().to_string(),
            };
            keep.lock().unwrap().push(line);
        }));
        (fake, said)
    }

    #[test]
    fn the_chat_speaks_both_ways_and_only_from_its_own_page() {
        let (mut fake, said) = with_sink();
        fake.post_to_view(&Slot::chat(), "{}");
        assert!(fake.calls().is_empty(), "no page yet");
        assert!(fake.open_chat("<p>x</p>".into(), PhysRect::default(), true));
        fake.post_to_view(&Slot::chat(), "{}");
        assert_eq!(
            fake.calls().last(),
            Some(&Call::PostView(Slot::chat(), "{}".into()))
        );
        fake.chat_says("1");
        fake.chat_says_from("https://example.com/", "2");
        fake.chat_says(&"a".repeat(flare_surfaces::chatview::MESSAGE_MAX + 1));
        assert_eq!(*said.lock().unwrap(), ["chat:Ready", "chat:1"]);
        // A closed page is heard by no one.
        let late = fake.view_sink(&Slot::chat()).unwrap();
        fake.close_view(&Slot::chat());
        late.send(|_| WebEvent::ChatMessage { json: "3".into() });
        assert_eq!(said.lock().unwrap().len(), 2);
    }

    #[test]
    fn the_chats_view_has_the_chats_walls_and_a_private_profile() {
        let (mut fake, _) = with_sink();
        fake.open_chat("x".into(), PhysRect::default(), true);
        let v = fake.view(&Slot::chat()).unwrap();
        assert_eq!(v.seal, Some(chat_seal()));
        assert!(v.app.is_some_and(|a| !a.allow_network));
        let p = fake.probe_view(&Slot::chat()).unwrap();
        assert!(p.private && !p.autofill);
    }
}
