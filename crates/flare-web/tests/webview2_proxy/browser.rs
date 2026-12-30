//! A real WebView2 with a throwaway profile folder and a message-only parent, so nothing is ever on screen.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use flare_surfaces::app;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    BasicAuthenticationRequestedEventHandler, BrowserProcessExitedEventHandler,
    CallDevToolsProtocolMethodCompletedHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    ExecuteScriptCompletedHandler, NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler,
    WebResourceRequestedEventHandler,
};
use windows::Win32::Foundation::RECT;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};
use windows::core::{Interface, PCWSTR};

const START: Duration = Duration::from_secs(60);

pub struct Browser {
    env: Option<ICoreWebView2Environment>,
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
    /// The pop-ups' views, made on the same browser.
    popups: Rc<RefCell<Vec<ICoreWebView2Controller>>>,
    /// How often the browser asked for a user name and a password.
    pub asked: Rc<Cell<usize>>,
    /// How often it asked for a permission.
    pub permissions: Rc<Cell<usize>>,
    /// The `/hit/` labels that the browser's request event told of, and the frame navigations it told of.
    pub told: Rc<RefCell<BTreeSet<String>>>,
    pub frames: Rc<RefCell<BTreeSet<String>>>,
    folder: PathBuf,
}

/// Turns the message loop until `done` or `limit`; whether it was done.
pub fn turn(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    loop {
        let mut m = MSG::default();
        // SAFETY: `m` is a valid out value; the messages are this thread's own.
        while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: `m` was filled by PeekMessageW.
            unsafe {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        if done() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The runtime takes no arguments but ours: a variable that would replace them is removed, a policy fails the test.
pub fn no_overrides() {
    for name in app::OVERRIDE_ENV_VARS {
        // SAFETY: a test process of its own (nextest), before its browser starts.
        unsafe { std::env::remove_var(name) };
    }
    for root in ["HKCU", "HKLM"] {
        for key in app::OVERRIDE_POLICY_KEYS {
            let path = format!(r"{root}\Software\Policies\Microsoft\Edge\WebView2\{key}");
            let found = std::process::Command::new("reg")
                .args(["query", &path])
                .output()
                .is_ok_and(|o| o.status.success());
            assert!(
                !found,
                "a policy sets the WebView2 {key}: nothing here can be measured"
            );
        }
    }
}

pub fn folder() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    std::env::temp_dir().join(format!("flare-webview2-trial-{}-{n}", std::process::id()))
}

type Slot<T> = Rc<RefCell<Option<Result<T, String>>>>;

fn taken<T>(what: &str, slot: &Slot<T>) -> T {
    assert!(turn(START, || slot.borrow().is_some()), "{what}: no answer");
    let got = slot.borrow_mut().take().expect("an answer");
    got.unwrap_or_else(|e| panic!("{what}: {e}"))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

impl Browser {
    /// Starts a browser with `arguments` (`{folder}` in them is its folder). `private` puts its page on a private-mode
    /// profile.
    pub fn start(arguments: &str, private: bool) -> Self {
        no_overrides();
        // SAFETY: this thread's first COM call; a second one of the same kind only counts up.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .unwrap();
        let folder = folder();
        std::fs::create_dir_all(&folder).unwrap();
        let arguments = arguments.replace("{folder}", &folder.to_string_lossy());

        let slot: Slot<ICoreWebView2Environment> = Rc::default();
        let put = Rc::clone(&slot);
        let handler =
            CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |e, env| {
                *put.borrow_mut() = Some(match e {
                    Ok(()) => env.ok_or_else(|| "none".into()),
                    Err(e) => Err(e.message()),
                });
                Ok(())
            }));
        let o = CoreWebView2EnvironmentOptions::default();
        // SAFETY: the options are ours alone and not yet shared with the loader.
        unsafe {
            o.set_additional_browser_arguments(arguments);
            o.set_target_compatible_browser_version(app::APP_MIN_BROWSER.to_string());
        }
        let options: ICoreWebView2EnvironmentOptions = o.into();
        let dir = wide(&folder.to_string_lossy());
        // SAFETY: `dir` is NUL-terminated and outlives the call; the options and the handler are live COM objects.
        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                PCWSTR(dir.as_ptr()),
                &options,
                &handler,
            )
        }
        .expect("the WebView2 runtime is there");
        let env = taken("the browser", &slot);

        let slot: Slot<ICoreWebView2Controller> = Rc::default();
        let handler = controller_into(&slot);
        // SAFETY: the environment, the options and the handler are live COM objects on this thread.
        unsafe {
            let e10: ICoreWebView2Environment10 = env.cast().unwrap();
            let c = e10.CreateCoreWebView2ControllerOptions().unwrap();
            c.SetIsInPrivateModeEnabled(private).unwrap();
            e10.CreateCoreWebView2ControllerWithOptions(HWND_MESSAGE, &c, &handler)
                .unwrap();
        }
        let controller = taken("the page's view", &slot);
        // SAFETY: a live controller.
        let webview = unsafe {
            controller
                .SetBounds(RECT {
                    left: 0,
                    top: 0,
                    right: 800,
                    bottom: 600,
                })
                .unwrap();
            controller.CoreWebView2().unwrap()
        };
        let b = Self {
            env: Some(env),
            controller,
            webview,
            popups: Rc::default(),
            asked: Rc::default(),
            permissions: Rc::default(),
            told: Rc::default(),
            frames: Rc::default(),
            folder,
        };
        b.listen();
        b
    }

    fn listen(&self) {
        let mut token = 0i64;
        // A sign-in the browser would ask the person for: written down and cancelled.
        let asked = Rc::clone(&self.asked);
        let h = BasicAuthenticationRequestedEventHandler::create(Box::new(move |_w, args| {
            asked.set(asked.get() + 1);
            // SAFETY: the live argument of this callback.
            args.map_or(Ok(()), |a| unsafe { a.SetCancel(true) })
        }));
        // SAFETY: a live view and handler, a valid out value.
        unsafe {
            let w10: ICoreWebView2_10 = self.webview.cast().unwrap();
            w10.add_BasicAuthenticationRequested(&h, &mut token)
                .unwrap();
        }
        // Every permission is given, so a question of the browser never stops a probe and looks like a wall.
        let permissions = Rc::clone(&self.permissions);
        let h = PermissionRequestedEventHandler::create(Box::new(move |_w, args| {
            permissions.set(permissions.get() + 1);
            // SAFETY: the live argument of this callback.
            args.map_or(Ok(()), |a| unsafe {
                a.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)
            })
        }));
        // SAFETY: as above.
        unsafe { self.webview.add_PermissionRequested(&h, &mut token) }.unwrap();
        // What the browser tells of its requests: every kind, of every source it knows.
        let told = Rc::clone(&self.told);
        let h = WebResourceRequestedEventHandler::create(Box::new(move |_w, args| {
            if let Some(a) = args {
                let mut p = windows::core::PWSTR::null();
                // SAFETY: the live argument of this callback and a valid out value, freed by take_pwstr.
                let uri = unsafe {
                    a.Request()?.Uri(&mut p)?;
                    webview2_com::take_pwstr(p)
                };
                if let Some((_, label)) = uri.split_once("/hit/") {
                    told.borrow_mut().insert(label.to_string());
                }
            }
            Ok(())
        }));
        let star = wide("*");
        // SAFETY: a live view and handler; `star` is NUL-terminated and outlives the call.
        unsafe {
            let w22: ICoreWebView2_22 = self.webview.cast().unwrap();
            w22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                PCWSTR(star.as_ptr()),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )
            .unwrap();
            self.webview
                .add_WebResourceRequested(&h, &mut token)
                .unwrap();
        }
        let frames = Rc::clone(&self.frames);
        let h = NavigationStartingEventHandler::create(Box::new(move |_w, args| {
            if let Some(a) = args {
                let mut p = windows::core::PWSTR::null();
                // SAFETY: as above.
                let uri = unsafe {
                    a.Uri(&mut p)?;
                    webview2_com::take_pwstr(p)
                };
                frames.borrow_mut().insert(uri);
            }
            Ok(())
        }));
        // SAFETY: as above.
        unsafe {
            self.webview
                .add_FrameNavigationStarting(&h, &mut token)
                .unwrap();
        }
        // A pop-up gets a view of its own on the same browser, with the same message-only parent.
        let (env, popups) = (self.env.clone().unwrap(), Rc::clone(&self.popups));
        let h = NewWindowRequestedEventHandler::create(Box::new(move |_w, args| {
            let Some(args) = args else { return Ok(()) };
            // SAFETY: the live argument of this callback; the deferral keeps it for the view's answer.
            unsafe {
                args.SetHandled(true)?;
                let deferral = args.GetDeferral()?;
                let popups = Rc::clone(&popups);
                let made =
                    CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |_e, c| {
                        if let Some(c) = c {
                            // SAFETY: a live controller and the kept argument.
                            let _ = c.CoreWebView2().and_then(|w| args.SetNewWindow(&w));
                            popups.borrow_mut().push(c);
                        }
                        deferral.Complete()
                    }));
                env.CreateCoreWebView2Controller(HWND_MESSAGE, &made)
            }
        }));
        // SAFETY: as above.
        unsafe { self.webview.add_NewWindowRequested(&h, &mut token) }.unwrap();
    }

    /// Goes to `url` and waits for the end of it; whether the page loaded.
    pub fn go(&self, url: &str) -> bool {
        let done: Rc<Cell<Option<bool>>> = Rc::default();
        let put = Rc::clone(&done);
        let h = NavigationCompletedEventHandler::create(Box::new(move |_w, args| {
            let mut ok = windows::core::BOOL(0);
            if let Some(a) = args {
                // SAFETY: the live argument of this callback and a valid out value.
                unsafe { a.IsSuccess(&mut ok) }?;
            }
            put.set(Some(ok.as_bool()));
            Ok(())
        }));
        let (mut token, to) = (0i64, wide(url));
        // SAFETY: a live view and handler; `to` is NUL-terminated and outlives the call.
        unsafe {
            self.webview
                .add_NavigationCompleted(&h, &mut token)
                .unwrap();
            self.webview.Navigate(PCWSTR(to.as_ptr())).unwrap();
        }
        turn(Duration::from_secs(30), || done.get().is_some());
        // SAFETY: the token is the one just given.
        unsafe { self.webview.remove_NavigationCompleted(token) }.unwrap();
        done.get().unwrap_or(false)
    }

    /// The page's answer to `js`, as JSON.
    pub fn say(&self, js: &str) -> String {
        let slot: Slot<String> = Rc::default();
        let put = Rc::clone(&slot);
        let h = ExecuteScriptCompletedHandler::create(Box::new(move |e, text| {
            *put.borrow_mut() = Some(e.map(|()| text).map_err(|e| e.message()));
            Ok(())
        }));
        let js = wide(js);
        // SAFETY: a live view and handler; `js` is NUL-terminated and outlives the call.
        unsafe { self.webview.ExecuteScript(PCWSTR(js.as_ptr()), &h) }.unwrap();
        taken("the page's script", &slot)
    }

    /// The answer of a DevTools method.
    pub fn cdp(&self, method: &str, params: &str) -> String {
        let slot: Slot<String> = Rc::default();
        let put = Rc::clone(&slot);
        let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |e, text| {
            *put.borrow_mut() = Some(e.map(|()| text).map_err(|e| e.message()));
            Ok(())
        }));
        let (method, params) = (wide(method), wide(params));
        // SAFETY: a live view and handler; both texts are NUL-terminated and outlive the call.
        unsafe {
            self.webview.CallDevToolsProtocolMethod(
                PCWSTR(method.as_ptr()),
                PCWSTR(params.as_ptr()),
                &h,
            )
        }
        .unwrap();
        taken("the DevTools method", &slot)
    }

    /// The browser's own process.
    pub fn pid(&self) -> u32 {
        let mut pid = 0;
        // SAFETY: a live view and a valid out value.
        unsafe { self.webview.BrowserProcessId(&mut pid) }.unwrap();
        pid
    }

    pub fn version(&self) -> String {
        let mut p = windows::core::PWSTR::null();
        // SAFETY: a live environment and a valid out value, freed by take_pwstr.
        unsafe { self.env.as_ref().unwrap().BrowserVersionString(&mut p) }.unwrap();
        webview2_com::take_pwstr(p)
    }

    /// Closes the browser, waits for its processes to end, hands its folder to `read` and removes it.
    pub fn close<T>(mut self, read: impl FnOnce(&std::path::Path) -> T) -> T {
        let ended: Rc<Cell<bool>> = Rc::default();
        let put = Rc::clone(&ended);
        let h = BrowserProcessExitedEventHandler::create(Box::new(move |_e, _a| {
            put.set(true);
            Ok(())
        }));
        let env = self.env.take().unwrap();
        let mut token = 0i64;
        // SAFETY: live COM objects and a valid out value.
        unsafe {
            let e5: ICoreWebView2Environment5 = env.cast().unwrap();
            e5.add_BrowserProcessExited(&h, &mut token).unwrap();
            for p in self.popups.borrow_mut().drain(..) {
                let _ = p.Close();
            }
            self.controller.Close().unwrap();
        }
        assert!(turn(START, || ended.get()), "the browser did not end");
        let got = read(&self.folder);
        turn(Duration::from_secs(15), || {
            std::fs::remove_dir_all(&self.folder).is_ok() || !self.folder.exists()
        });
        got
    }
}

fn controller_into(
    slot: &Slot<ICoreWebView2Controller>,
) -> ICoreWebView2CreateCoreWebView2ControllerCompletedHandler {
    let put = Rc::clone(slot);
    CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |e, c| {
        *put.borrow_mut() = Some(match e {
            Ok(()) => c.ok_or_else(|| "none".into()),
            Err(e) => Err(e.message()),
        });
        Ok(())
    }))
}
