//! The browser's own windows a page can raise besides its script dialogs (rule 1781): the sign-in window (HTTP basic
//! authentication), the client certificate picker, the file picker, the print preview and Save As.
//!
//! Each is a window of the browser's that Flare's own owns, placed where the view is: off the screen while the agent's
//! page is parked, so nobody sees it and Flare waits behind it, as the leave-page question did (Max, 2026-12-19). So
//! none is shown unless Flare says so, and nothing waits on the UI thread:
//!
//! - **Sign-in** is held (`HeldArgs::SignIn`) and told to the window as a `WebEvent::Dialog`; it is cancelled unless
//!   the person signs in on Flare's dialog (`answer_sign_in`). The browser's own sign-in window never shows.
//! - **Client certificate**: the page goes on with none at once (`Withheld`); the picker never shows.
//! - **Save As** is held and let through only when the window says the person's page is on screen.
//! - **File picker**: the DevTools protocol takes it (`Page.setInterceptFileChooserDialog`) unless the window allows
//!   the browser's own (`allow_native_ui`, the person's page on screen); a taken one is told (`Withheld`). The file
//!   system pickers (`showOpenFilePicker` and its kin) are always refused by the page script below.
//! - **Print**: the page script makes `window.print()` ask Flare instead, and Flare shows the preview itself for the
//!   person's page on screen (`print_ui`). The script asks with an `alert` that carries a marker ([`ask_of`]), which
//!   `hold_dialogs` answers at once, so `Runtime.enable` is never sent (a sign some bot checks look for in the
//!   person's browser). The DevTools use is `Page.enable` in the page and in each frame with a process of its own
//!   (another site's, a sandboxed one), and `Target.setAutoAttach` to find those.
//! - **Screen share** (`getDisplayMedia`): cancelled unless the window allows the browser's own, as the file picker.
//!
//! The page's size and colours (`WebHost::emulate`) go to the same frame sessions, so they are here too.
//!
//! A plugin's view, a background page and a bar get the same refusals without asking anyone.

use flare_surfaces::web::site_of;
use webview2_com::{
    BasicAuthenticationRequestedEventHandler, ClientCertificateRequestedEventHandler,
    DevToolsProtocolEventReceivedEventHandler, SaveAsUIShowingEventHandler,
    ScreenCaptureStartingEventHandler,
};

use super::*;

/// The DevTools sessions of a view's frames that run in a process of their own.
pub(super) type FrameSessions = Rc<RefCell<Vec<String>>>;

/// What the page script's `alert` begins with when it asks Flare (`print`, `file` follow): a private-use character no
/// page writes by chance. A page that writes it only asks for what `window.print()` asks anyway.
const ASK_MARK: &str = "\u{E000}flare-ask:";

/// Run in every document before its own scripts: `window.print()` and `execCommand('print')` ask Flare instead of
/// opening the preview, and the file system pickers are refused (each says so to Flare). The page's own `alert` is
/// taken first, so a page that replaces it later cannot stop the ask. A window the page opens is guarded as
/// `window.open` (or `document.open` with three arguments) returns: its first blank document can be written and printed before the browser runs this there.
const GUARD_SCRIPT: &str = r#"(function(){
var seen=new WeakSet();
function guard(w){
var D=w.Document;if(seen.has(D))return;seen.add(D);
var al=null;try{al=w.alert.bind(w);}catch(e){}
function ask(k){try{if(al)al('\uE000flare-ask:'+k);}catch(e){}}
try{Object.defineProperty(w,'print',{value:function print(){ask('print');},writable:true,configurable:true});}catch(e){}
['showOpenFilePicker','showSaveFilePicker','showDirectoryPicker'].forEach(function(n){
if(typeof w[n]!=='function')return;
try{Object.defineProperty(w,n,{value:function(){ask('file');return Promise.reject(new DOMException('Flare does not open this file picker','AbortError'));},writable:true,configurable:true});}catch(e){}
});
try{D.prototype.execCommand=new Proxy(D.prototype.execCommand,{apply:function(f,t,a){
if(a.length){a[0]=String(a[0]);if(a[0].toLowerCase()==='print'){ask('print');return true;}}
return Reflect.apply(f,t,a);}});}catch(e){}
[w,D.prototype].forEach(function(h){
try{h.open=new Proxy(h.open,{apply:function(f,t,a){
var o=Reflect.apply(f,t,a);try{if(o)guard(o);}catch(e){}return o;}});}catch(e){}
});
}
try{guard(window);}catch(e){}
})();"#;

/// What the page script asked Flare for with an `alert` (`hold_dialogs` answers it at once): print or a file
/// picker. Any other dialog is the page's.
pub(super) fn ask_of(alert: bool, message: &str) -> Option<DialogKind> {
    match message.strip_prefix(ASK_MARK)? {
        "print" if alert => Some(DialogKind::Print),
        "file" if alert => Some(DialogKind::File),
        _ => None,
    }
}

/// The page script's marked `alert` (`ask_of`) in a script dialog's event.
pub(super) fn marked_ask(args: &ICoreWebView2ScriptDialogOpeningEventArgs) -> Option<DialogKind> {
    let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND(0);
    // SAFETY: `args` is the live argument of the dialog's callback.
    let message = unsafe {
        let _ = args.Kind(&mut kind);
        get_string(|p| args.Message(p))
    };
    ask_of(kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_ALERT, &message)
}

/// Calls a DevTools method on `webview`, in the frame session `session` or the page's own, and lets the answer go (a
/// failure is logged; a frame may go at any time, so its is no warning).
pub(super) fn cdp_quiet(
    webview: &ICoreWebView2,
    session: Option<&str>,
    method: &'static str,
    params: &str,
) {
    let framed = session.is_some();
    let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |err, _json| {
        if let Err(e) = err {
            if framed {
                log::debug!("{method} failed in a frame: {}", e.message());
            } else {
                log::warn!("{method} failed: {}", e.message());
            }
        }
        Ok(())
    }));
    let (m, p) = (wide(method), wide(params));
    // SAFETY: `webview` and the handler are live COM objects; the strings are NUL-terminated and outlive the call.
    let _ = unsafe {
        match session {
            None => webview.CallDevToolsProtocolMethod(PCWSTR(m.as_ptr()), PCWSTR(p.as_ptr()), &h),
            Some(s) => {
                let s = wide(s);
                webview.cast::<ICoreWebView2_11>().and_then(|w| {
                    w.CallDevToolsProtocolMethodForSession(
                        PCWSTR(s.as_ptr()),
                        PCWSTR(m.as_ptr()),
                        PCWSTR(p.as_ptr()),
                        &h,
                    )
                })
            }
        }
    };
}

/// Runs `on` with each DevTools event `name` of `webview` (its frames' sessions included): the view and the event's
/// parameters.
fn on_cdp_event(webview: &ICoreWebView2, name: &str, on: impl Fn(&ICoreWebView2, &str) + 'static) {
    let n = wide(name);
    // SAFETY: `webview` is live; `n` is NUL-terminated and outlives the call.
    let Ok(rx) = (unsafe { webview.GetDevToolsProtocolEventReceiver(PCWSTR(n.as_ptr())) }) else {
        log::warn!("the page's {name} cannot be heard");
        return;
    };
    let h = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |w, args| {
        let (Some(w), Some(args)) = (w, args) else {
            return Ok(());
        };
        // SAFETY: `args` is the live argument of this callback.
        let json = unsafe { get_string(|p| args.ParameterObjectAsJson(p)) };
        on(&w, &json);
        Ok(())
    }));
    let mut t = 0i64;
    // SAFETY: the receiver and the handler are live COM objects; `t` is a valid out value.
    let _ = unsafe { rx.add_DevToolsProtocolEventReceived(&h, &mut t) };
}

/// Sets the file picker's interception of `webview`, in the frame session `session` or the page's own: taken (told
/// as `Page.fileChooserOpened`) or the browser's own.
fn intercept_files(webview: &ICoreWebView2, session: Option<&str>, take: bool) {
    cdp_quiet(
        webview,
        session,
        "Page.setInterceptFileChooserDialog",
        &format!("{{\"enabled\":{take}}}"),
    );
}

/// Has the browser tell of every frame that runs in a process of its own (another site's, a sandboxed one) below the
/// page or the frame session `session`: the page's file picker interception does not reach those.
fn hear_frames(webview: &ICoreWebView2, session: Option<&str>) {
    cdp_quiet(
        webview,
        session,
        "Target.setAutoAttach",
        r#"{"autoAttach":true,"waitForDebuggerOnStart":false,"flatten":true,"filter":[{"type":"iframe"}]}"#,
    );
}

/// The part of a page's emulation each frame with a process of its own must be told as well: that it has a touch
/// screen and its colours. The size is the whole page's.
fn frame_calls(old: PageAsk, new: PageAsk) -> Vec<(&'static str, serde_json::Value)> {
    emulation_calls(old, new, false)
        .into_iter()
        .filter(|(method, _)| {
            matches!(
                *method,
                "Emulation.setTouchEmulationEnabled" | "Emulation.setEmulatedMedia"
            )
        })
        .collect()
}

/// The session a `Target.attachedToTarget` or `Target.detachedFromTarget` event names.
fn session_of(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    v.get("sessionId")?.as_str().map(str::to_string)
}

/// Signs the held sign-in `h` in with `user` and `password` (both empty: cancelled). Nothing of them is kept.
pub(super) fn sign_in(mut h: HeldDialog, user: &str, password: &str) {
    if let HeldArgs::SignIn(a, signed) = &mut h.args
        && !(user.is_empty() && password.is_empty())
    {
        let (u, p) = (wide(user), wide(password));
        // SAFETY: the event argument is a live COM object kept since the callback; both strings are NUL-terminated
        // and outlive the calls.
        unsafe {
            if let Ok(r) = a.Response() {
                let _ = r.SetUserName(PCWSTR(u.as_ptr()));
                let _ = r.SetPassword(PCWSTR(p.as_ptr()));
                *signed = true;
            }
        }
    }
    // The deferral completes (cancelled unless signed in) as `h` drops.
    drop(h);
}

impl WebHost {
    /// Keeps the browser's own windows (sign-in, certificate, file picker, print, Save As) from `webview` of `slot`
    /// (`popup`: a pop-up's view): held for the window or told to it for the web panel, refused for any other view.
    pub(super) fn guard_native_ui(&self, webview: &ICoreWebView2, slot: &Slot, popup: Option<u64>) {
        let ask = slot.is_panel();
        self.guard_sign_in(webview, slot, popup, ask);
        guard_certificates(webview, self.view_sink(slot), popup, ask);
        self.guard_save_as(webview, slot, popup, ask);
        self.guard_screen_share(webview, slot, popup, ask);
        hide_pdf_print(webview);
        // The file picker goes through the DevTools protocol, print and the file system pickers through the script.
        cdp_quiet(webview, None, "Page.enable", "{}");
        let allowed = Rc::clone(&self.native_on);
        let owner = slot.owner.clone();
        let take = move || !(ask && allowed.borrow().contains(&owner));
        intercept_files(webview, None, take());
        let frames: FrameSessions = Rc::default();
        self.frame_sessions
            .borrow_mut()
            .insert((slot.clone(), popup), Rc::clone(&frames));
        let gone = Rc::clone(&frames);
        // A pop-up's frames get none of the page's size and colours, as the pop-up itself.
        let page: Rc<Cell<PageAsk>> = self
            .state
            .views
            .get(slot)
            .filter(|_| popup.is_none())
            .map(|v| Rc::clone(&v.page))
            .unwrap_or_default();
        on_cdp_event(webview, "Target.attachedToTarget", move |w, json| {
            let Some(s) = session_of(json) else { return };
            cdp_quiet(w, Some(&s), "Page.enable", "{}");
            intercept_files(w, Some(&s), take());
            hear_frames(w, Some(&s));
            for (method, params) in frame_calls(PageAsk::default(), page.get()) {
                cdp_quiet(w, Some(&s), method, &params.to_string());
            }
            frames.borrow_mut().push(s);
        });
        on_cdp_event(webview, "Target.detachedFromTarget", move |_w, json| {
            if let Some(s) = session_of(json) {
                gone.borrow_mut().retain(|x| *x != s);
            }
        });
        hear_frames(webview, None);
        let script = wide(GUARD_SCRIPT);
        let done =
            AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|err, _id| {
                if let Err(e) = err {
                    log::warn!("the page's print guard could not be added: {}", e.message());
                }
                Ok(())
            }));
        // SAFETY: `webview` and the handler are live; `script` is NUL-terminated and outlives the call.
        let _ =
            unsafe { webview.AddScriptToExecuteOnDocumentCreated(PCWSTR(script.as_ptr()), &done) };
        if !ask {
            return;
        }
        let sink = self.view_sink(slot);
        on_cdp_event(webview, "Page.fileChooserOpened", move |w, _json| {
            // SAFETY: `w` is the live sender of this callback.
            let site = site_of(&unsafe { get_string(|p| w.Source(p)) });
            log::info!("a page's file picker was kept from it");
            sink.send(|tab| WebEvent::Withheld {
                tab,
                kind: DialogKind::File,
                site,
                popup,
            });
        });
    }

    /// Takes the page of `slot` from `old` to `new` (its size and colours), its frames with a process of their own
    /// included. Nothing changed sends nothing.
    pub(super) fn emulate(&self, webview: &ICoreWebView2, slot: &Slot, old: PageAsk, new: PageAsk) {
        for (method, params) in emulation_calls(old, new, false) {
            cdp_quiet(webview, None, method, &params.to_string());
        }
        if let Some(f) = self.frame_sessions.borrow().get(&(slot.clone(), None)) {
            for (method, params) in frame_calls(old, new) {
                for s in f.borrow().iter() {
                    cdp_quiet(webview, Some(s), method, &params.to_string());
                }
            }
        }
    }

    /// Holds the site's sign-in for the window (`WebEvent::Dialog`, `DialogKind::SignIn`), or cancels it at once.
    fn guard_sign_in(&self, webview: &ICoreWebView2, slot: &Slot, popup: Option<u64>, ask: bool) {
        let Ok(w10) = webview.cast::<ICoreWebView2_10>() else {
            return;
        };
        let (sink, held_slot) = (self.view_sink(slot), slot.clone());
        let (held, seq) = (Rc::clone(&self.dialogs), Rc::clone(&self.dialog_seq));
        let book = Rc::clone(&self.popups);
        let h = BasicAuthenticationRequestedEventHandler::create(Box::new(move |_w, args| {
            let Some(args) = args else { return Ok(()) };
            // A closed view's late ask is cancelled, never held (rule 1787).
            let heard = ask && view_heard(&sink, popup, &book);
            // SAFETY: `args` is the live argument of this callback.
            let uri = unsafe { get_string(|p| args.Uri(p)) };
            // SAFETY: as above.
            let deferral = match (heard, unsafe { args.GetDeferral() }) {
                (true, Ok(d)) => d,
                _ => {
                    // SAFETY: as above.
                    let _ = unsafe { args.SetCancel(true) };
                    log::info!("a page's sign-in was cancelled");
                    return Ok(());
                }
            };
            seq.set(seq.get() + 1);
            let id = seq.get();
            held.borrow_mut().insert(
                id,
                HeldDialog {
                    slot: held_slot.clone(),
                    popup,
                    args: HeldArgs::SignIn(args.clone(), false),
                    deferral,
                },
            );
            // The site only: the server's realm text is not passed on.
            sink.send(|tab| WebEvent::Dialog {
                tab,
                id,
                kind: DialogKind::SignIn,
                message: String::new(),
                default: String::new(),
                site: site_of(&uri),
            });
            Ok(())
        }));
        let mut t = 0i64;
        // SAFETY: the view and the handler are live COM objects; `t` is a valid out value.
        if unsafe { w10.add_BasicAuthenticationRequested(&h, &mut t) }.is_err() {
            log::warn!("a page's sign-in cannot be held");
        }
    }

    /// Holds Save As for the window (`DialogKind::SaveAs`), or cancels it at once. An older Runtime has none.
    fn guard_save_as(&self, webview: &ICoreWebView2, slot: &Slot, popup: Option<u64>, ask: bool) {
        let Ok(w25) = webview.cast::<ICoreWebView2_25>() else {
            return;
        };
        let (sink, held_slot) = (self.view_sink(slot), slot.clone());
        let (held, seq) = (Rc::clone(&self.dialogs), Rc::clone(&self.dialog_seq));
        let book = Rc::clone(&self.popups);
        let h = SaveAsUIShowingEventHandler::create(Box::new(move |w, args| {
            let Some(args) = args else { return Ok(()) };
            // A closed view's late ask is cancelled, never held (rule 1787).
            let heard = ask && view_heard(&sink, popup, &book);
            // SAFETY: `args` is the live argument of this callback.
            let deferral = match (heard, unsafe { args.GetDeferral() }) {
                (true, Ok(d)) => d,
                _ => {
                    // SAFETY: as above.
                    let _ = unsafe { args.SetCancel(true) };
                    return Ok(());
                }
            };
            // SAFETY: `w` is the live sender of this callback.
            let uri = w
                .map(|w| unsafe { get_string(|p| w.Source(p)) })
                .unwrap_or_default();
            seq.set(seq.get() + 1);
            let id = seq.get();
            held.borrow_mut().insert(
                id,
                HeldDialog {
                    slot: held_slot.clone(),
                    popup,
                    args: HeldArgs::SaveAs(args.clone(), false),
                    deferral,
                },
            );
            sink.send(|tab| WebEvent::Dialog {
                tab,
                id,
                kind: DialogKind::SaveAs,
                message: String::new(),
                default: String::new(),
                site: site_of(&uri),
            });
            Ok(())
        }));
        let mut t = 0i64;
        // SAFETY: the view and the handler are live COM objects; `t` is a valid out value.
        if unsafe { w25.add_SaveAsUIShowing(&h, &mut t) }.is_err() {
            log::warn!("a page's Save As cannot be held");
        }
    }

    /// Cancels a screen share unless the person's page is on screen: its window is the browser's own. An older Runtime
    /// has no event for it.
    fn guard_screen_share(
        &self,
        webview: &ICoreWebView2,
        slot: &Slot,
        popup: Option<u64>,
        ask: bool,
    ) {
        let Ok(w27) = webview.cast::<ICoreWebView2_27>() else {
            return;
        };
        let (sink, owner) = (self.view_sink(slot), slot.owner.clone());
        let allowed = Rc::clone(&self.native_on);
        let h = ScreenCaptureStartingEventHandler::create(Box::new(move |w, args| {
            let Some(args) = args else { return Ok(()) };
            if ask && allowed.borrow().contains(&owner) {
                return Ok(());
            }
            // SAFETY: `args` and `w` are the live arguments of this callback.
            let uri = unsafe {
                let _ = args.SetCancel(true);
                w.map(|w| get_string(|p| w.Source(p))).unwrap_or_default()
            };
            log::info!("a page's screen share was cancelled");
            if ask {
                sink.send(|tab| WebEvent::Withheld {
                    tab,
                    kind: DialogKind::Share,
                    site: site_of(&uri),
                    popup,
                });
            }
            Ok(())
        }));
        let mut t = 0i64;
        // SAFETY: the view and the handler are live COM objects; `t` is a valid out value.
        if unsafe { w27.add_ScreenCaptureStarting(&h, &mut t) }.is_err() {
            log::warn!("a page's screen share cannot be kept");
        }
    }

    /// The panel of `tab` (and its pop-ups) may show the browser's own file picker, or not.
    pub(super) fn native_on(&mut self, tab: &str, on: bool) {
        let changed = {
            let mut allowed = self.native_on.borrow_mut();
            if on {
                allowed.insert(tab.to_string())
            } else {
                allowed.remove(tab)
            }
        };
        if !changed {
            return;
        }
        let slot = Slot::panel(tab);
        if let Some(l) = self.live(&slot) {
            self.intercept_all(&l.webview, &slot, None, !on);
        }
        for p in self.popups.borrow().open_of(&slot) {
            self.intercept_all(&p.view.webview, &slot, Some(p.id), !on);
        }
    }

    /// Sets the file picker's interception of a view's page and of each frame that has a process of its own.
    fn intercept_all(&self, webview: &ICoreWebView2, slot: &Slot, popup: Option<u64>, take: bool) {
        intercept_files(webview, None, take);
        if let Some(f) = self.frame_sessions.borrow().get(&(slot.clone(), popup)) {
            for s in f.borrow().iter() {
                intercept_files(webview, Some(s), take);
            }
        }
    }

    /// Shows the browser's print preview for the panel of `tab`, or its pop-up `popup`.
    pub(super) fn print_ui(&self, tab: &str, popup: Option<u64>) {
        let slot = Slot::panel(tab);
        let view = match popup {
            Some(id) => self
                .popups
                .borrow()
                .open_of(&slot)
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.view.webview.clone()),
            None => self.live(&slot).map(|l| l.webview.clone()),
        };
        let Some(w16) = view.and_then(|w| w.cast::<ICoreWebView2_16>().ok()) else {
            return;
        };
        // SAFETY: `w16` is a live view.
        if let Err(e) = unsafe { w16.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER) } {
            log::warn!("the print preview did not open: {}", e.message());
        }
    }
}

/// Takes the print button off the PDF viewer's toolbar: the viewer is the browser's own page, which the page script does
/// not reach, so an agent's click there would open the preview. The person prints with Control+P or the page's menu.
fn hide_pdf_print(webview: &ICoreWebView2) {
    // SAFETY: `webview` is live; settings are plain flags.
    let r = unsafe { webview.Settings() }
        .and_then(|s| s.cast::<ICoreWebView2Settings7>())
        .and_then(|s| unsafe {
            // SAFETY: as above.
            s.SetHiddenPdfToolbarItems(COREWEBVIEW2_PDF_TOOLBAR_ITEMS_PRINT)
        });
    if r.is_err() {
        log::warn!("the PDF viewer keeps its print button");
    }
}

/// A client certificate is never picked: the page goes on with none at once (`SetHandled` with no certificate), and
/// the web panel's window is told (`ask`).
fn guard_certificates(webview: &ICoreWebView2, sink: ViewSink, popup: Option<u64>, ask: bool) {
    let Ok(w5) = webview.cast::<ICoreWebView2_5>() else {
        return;
    };
    let h = ClientCertificateRequestedEventHandler::create(Box::new(move |_w, args| {
        let Some(args) = args else { return Ok(()) };
        // SAFETY: `args` is the live argument of this callback.
        let host = unsafe {
            let _ = args.SetHandled(true);
            get_string(|p| args.Host(p))
        };
        log::info!("a site's client certificate request was answered with none");
        if ask {
            sink.send(|tab| WebEvent::Withheld {
                tab,
                kind: DialogKind::Certificate,
                site: host,
                popup,
            });
        }
        Ok(())
    }));
    let mut t = 0i64;
    // SAFETY: the view and the handler are live COM objects; `t` is a valid out value.
    let _ = unsafe { w5.add_ClientCertificateRequested(&h, &mut t) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame of another site is told of the touch screen and the colours, never of the size, and a page that asks
    /// for nothing tells its frames nothing.
    #[test]
    fn a_frame_is_told_of_touch_and_colours_only() {
        use flare_surfaces::page_look::{PageLook, PageSize, Scheme, ask, place};
        let slot = PhysRect {
            x: 0,
            y: 0,
            w: 500,
            h: 500,
        };
        let of = |size, scheme| {
            let look = PageLook {
                size,
                scheme,
                ..PageLook::default()
            };
            ask(look, place(look, slot, 1.0).1)
        };
        let names = |old, new| -> Vec<&'static str> {
            frame_calls(old, new).into_iter().map(|(m, _)| m).collect()
        };
        let none = PageAsk::default();
        let phone = of(PageSize::Phone, Scheme::Dark);
        let both = [
            "Emulation.setTouchEmulationEnabled",
            "Emulation.setEmulatedMedia",
        ];
        assert_eq!(names(none, none), [""; 0]);
        assert_eq!(names(none, phone), both);
        assert_eq!(names(phone, none), both, "taken away again");
        assert_eq!(
            names(none, of(PageSize::Desktop, Scheme::App)),
            [""; 0],
            "a desktop size is the page's alone"
        );
    }

    #[test]
    fn only_the_scripts_marked_alert_asks_flare() {
        assert_eq!(
            ask_of(true, "\u{E000}flare-ask:print"),
            Some(DialogKind::Print)
        );
        assert_eq!(
            ask_of(true, "\u{E000}flare-ask:file"),
            Some(DialogKind::File)
        );
        assert_eq!(
            ask_of(false, "\u{E000}flare-ask:print"),
            None,
            "a confirm is the page's"
        );
        assert_eq!(ask_of(true, "flare-ask:print"), None);
        assert_eq!(ask_of(true, "\u{E000}flare-ask:print now"), None);
        assert_eq!(ask_of(true, "Saved"), None);
        assert_eq!(
            session_of(r#"{"sessionId":"A1","targetInfo":{"type":"iframe"}}"#).as_deref(),
            Some("A1")
        );
        assert_eq!(session_of("{}"), None);
        // The script writes the same marker.
        assert!(GUARD_SCRIPT.contains("'\\uE000flare-ask:'"));
    }
}
