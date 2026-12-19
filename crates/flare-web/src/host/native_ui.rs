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
//!   `hold_dialogs` answers at once: no DevTools domain beyond `Page` is turned on (`Runtime.enable` is a sign some
//!   bot checks look for in the person's browser).
//!
//! A plugin's view, a background page and a bar get the same refusals without asking anyone.

use flare_surfaces::web::site_of;
use webview2_com::{
    BasicAuthenticationRequestedEventHandler, ClientCertificateRequestedEventHandler,
    DevToolsProtocolEventReceivedEventHandler, SaveAsUIShowingEventHandler,
};

use super::*;

/// What the page script's `alert` begins with when it asks Flare (`print`, `file` follow): a private-use character no
/// page writes by chance. A page that writes it only asks for what `window.print()` asks anyway.
const ASK_MARK: &str = "\u{E000}flare-ask:";

/// Run in every document before its own scripts: `window.print()` asks Flare instead of opening the preview, and the
/// file system pickers are refused (each says so to Flare). The page's own `alert` is taken first, so a page that
/// replaces it later cannot stop the ask.
const GUARD_SCRIPT: &str = r#"(function(){
var al=null;try{al=window.alert.bind(window);}catch(e){}
function ask(w){try{if(al)al('\uE000flare-ask:'+w);}catch(e){}}
try{Object.defineProperty(window,'print',{value:function print(){ask('print');},writable:true,configurable:true});}catch(e){}
['showOpenFilePicker','showSaveFilePicker','showDirectoryPicker'].forEach(function(n){
if(typeof window[n]!=='function')return;
try{Object.defineProperty(window,n,{value:function(){ask('file');return Promise.reject(new DOMException('Flare does not open this file picker','AbortError'));},writable:true,configurable:true});}catch(e){}
});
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

/// Calls a DevTools method on `webview` and lets the answer go (a failure is logged).
fn cdp_quiet(webview: &ICoreWebView2, method: &'static str, params: &str) {
    let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |err, _json| {
        if let Err(e) = err {
            log::warn!("{method} failed: {}", e.message());
        }
        Ok(())
    }));
    let (m, p) = (wide(method), wide(params));
    // SAFETY: `webview` and the handler are live COM objects; both strings are NUL-terminated and outlive the call.
    let _ =
        unsafe { webview.CallDevToolsProtocolMethod(PCWSTR(m.as_ptr()), PCWSTR(p.as_ptr()), &h) };
}

/// Runs `on` with the parameters of each DevTools event `name` of `webview` and the page's site.
fn on_cdp_event(webview: &ICoreWebView2, name: &str, on: impl Fn(&str, String) + 'static) {
    let n = wide(name);
    // SAFETY: `webview` is live; `n` is NUL-terminated and outlives the call.
    let Ok(rx) = (unsafe { webview.GetDevToolsProtocolEventReceiver(PCWSTR(n.as_ptr())) }) else {
        log::warn!("the page's {name} cannot be heard");
        return;
    };
    let h = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |w, args| {
        let Some(args) = args else { return Ok(()) };
        // SAFETY: `args` and `w` are the live arguments of this callback.
        let (json, uri) = unsafe {
            (
                get_string(|p| args.ParameterObjectAsJson(p)),
                w.map(|w| get_string(|p| w.Source(p))).unwrap_or_default(),
            )
        };
        on(&json, site_of(&uri));
        Ok(())
    }));
    let mut t = 0i64;
    // SAFETY: the receiver and the handler are live COM objects; `t` is a valid out value.
    let _ = unsafe { rx.add_DevToolsProtocolEventReceived(&h, &mut t) };
}

/// Sets the file picker's interception of `webview`: taken (told as `Page.fileChooserOpened`) or the browser's own.
fn intercept_files(webview: &ICoreWebView2, take: bool) {
    cdp_quiet(
        webview,
        "Page.setInterceptFileChooserDialog",
        &format!("{{\"enabled\":{take}}}"),
    );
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
        guard_certificates(webview, ViewSink::new(&self.sink, slot), popup, ask);
        self.guard_save_as(webview, slot, popup, ask);
        // The file picker goes through the DevTools protocol, print and the file system pickers through the script.
        cdp_quiet(webview, "Page.enable", "{}");
        intercept_files(webview, !(ask && self.native_on.contains(&slot.owner)));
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
        let sink = ViewSink::new(&self.sink, slot);
        on_cdp_event(webview, "Page.fileChooserOpened", move |_json, site| {
            log::info!("a page's file picker was kept from it");
            sink.send(|tab| WebEvent::Withheld {
                tab,
                kind: DialogKind::File,
                site,
                popup,
            });
        });
    }

    /// Holds the site's sign-in for the window (`WebEvent::Dialog`, `DialogKind::SignIn`), or cancels it at once.
    fn guard_sign_in(&self, webview: &ICoreWebView2, slot: &Slot, popup: Option<u64>, ask: bool) {
        let Ok(w10) = webview.cast::<ICoreWebView2_10>() else {
            return;
        };
        let (sink, held_slot) = (ViewSink::new(&self.sink, slot), slot.clone());
        let (held, seq) = (Rc::clone(&self.dialogs), Rc::clone(&self.dialog_seq));
        let h = BasicAuthenticationRequestedEventHandler::create(Box::new(move |_w, args| {
            let Some(args) = args else { return Ok(()) };
            // SAFETY: `args` is the live argument of this callback.
            let uri = unsafe { get_string(|p| args.Uri(p)) };
            // SAFETY: as above.
            let deferral = match (ask, unsafe { args.GetDeferral() }) {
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
        let (sink, held_slot) = (ViewSink::new(&self.sink, slot), slot.clone());
        let (held, seq) = (Rc::clone(&self.dialogs), Rc::clone(&self.dialog_seq));
        let h = SaveAsUIShowingEventHandler::create(Box::new(move |w, args| {
            let Some(args) = args else { return Ok(()) };
            // SAFETY: `args` is the live argument of this callback.
            let deferral = match (ask, unsafe { args.GetDeferral() }) {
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

    /// The panel of `tab` (and its pop-ups) may show the browser's own file picker, or not.
    pub(super) fn native_on(&mut self, tab: &str, on: bool) {
        let changed = if on {
            self.native_on.insert(tab.to_string())
        } else {
            self.native_on.remove(tab)
        };
        if !changed {
            return;
        }
        let slot = Slot::panel(tab);
        if let Some(l) = self.live(&slot) {
            intercept_files(&l.webview, !on);
        }
        for p in self.popups.borrow().open_of(&slot) {
            intercept_files(&p.view.webview, !on);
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
        // The script writes the same marker.
        assert!(GUARD_SCRIPT.contains("'\\uE000flare-ask:'"));
    }
}
