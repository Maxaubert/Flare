//! The web panel of a remote tab in Flare's own web host (`WebHost::open_remote`), with real browsers and a message-only
//! window as its parent: nothing is on screen. The computer's own pages and public sites are two browsers, and what a
//! page may do here is less than in the person's own browser, which each test asks the same of.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flare_surfaces::hostproxy::Side;
use flare_surfaces::web::PhysRect;
use flare_web::backend::{ControllerProbe, NoteKind, Parent, WebBackend, WebEvent};
use flare_web::host::{HostConfig, WebHost, installed_runtime};
use flare_web::remote::{Computer, RemoteBrowser};

use crate::browser;
use crate::servers::Site;
use crate::{TEST_CERT, Walls, walls};

pub(crate) const AT: PhysRect = PhysRect {
    x: 0,
    y: 0,
    w: 800,
    h: 600,
};
pub(crate) const SOON: Duration = Duration::from_secs(30);

/// Flare's web host and the window's part of it: its queue is taken here, as the window does.
pub(crate) struct Panels {
    pub(crate) host: WebHost,
    queue: Arc<Mutex<VecDeque<WebEvent>>>,
    /// What the window was told since the last [`Panels::told`].
    pub(crate) heard: Vec<WebEvent>,
    asked: u64,
    dir: PathBuf,
}

impl Panels {
    pub(crate) fn new() -> Self {
        browser::no_overrides();
        let dir = browser::folder();
        std::fs::create_dir_all(&dir).unwrap();
        let queue: Arc<Mutex<VecDeque<WebEvent>>> = Arc::default();
        let put = Arc::clone(&queue);
        Self {
            host: WebHost::new(HostConfig {
                // HWND_MESSAGE.
                parent: Parent::new(|| Some(-3)),
                data_dir: dir.join("WebView2"),
                sink: Arc::new(move |e| put.lock().unwrap().push_back(e)),
                runtime: Arc::new(installed_runtime),
                virtual_hosts: Vec::new(),
                without_webrtc_script: false,
                limits: None,
            }),
            queue,
            heard: Vec::new(),
            asked: 0,
            dir,
        }
    }

    pub(crate) fn turn(
        &mut self,
        limit: Duration,
        mut done: impl FnMut(&mut Self) -> bool,
    ) -> bool {
        let end = Instant::now() + limit;
        loop {
            browser::turn(Duration::ZERO, || true);
            loop {
                let next = self.queue.lock().unwrap().pop_front();
                match next {
                    None => break,
                    Some(WebEvent::Pump) => self.host.pump(),
                    Some(WebEvent::Runtime(r)) => self.host.runtime_checked(r),
                    Some(e) => self.heard.push(e),
                }
            }
            if done(self) {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Lets a moment pass, for what must not happen.
    pub(crate) fn wait(&mut self) {
        self.turn(Duration::from_secs(3), |_| false);
    }

    /// The tab's page answers `js`, as JSON. An error while the page changes is an empty text.
    pub(crate) fn say(&mut self, tab: &str, js: &str) -> String {
        self.asked += 1;
        let id = self.asked;
        self.host.run_script(tab, id, js);
        let mut answer = None;
        // A page that goes away with the question answers nothing.
        self.turn(Duration::from_secs(3), |p| {
            p.heard.retain(|e| match e {
                WebEvent::Script { id: i, result } if *i == id => {
                    answer = Some(result.clone().unwrap_or_default());
                    false
                }
                _ => true,
            });
            answer.is_some()
        });
        answer.unwrap_or_default()
    }

    /// Runs `js` in the tab's page as if the person had clicked.
    pub(crate) fn click(&mut self, tab: &str, js: &str) {
        self.asked += 1;
        let id = self.asked;
        let ask = serde_json::json!({ "expression": js, "userGesture": true });
        self.host.cdp(tab, id, "Runtime.evaluate", &ask.to_string());
        self.turn(SOON, |p| {
            p.heard
                .iter()
                .any(|e| matches!(e, WebEvent::Cdp { id: i, .. } if *i == id))
        });
    }

    /// Waits until the tab's page is the one at `url`, whole.
    pub(crate) fn is_at(&mut self, tab: &str, url: &str) {
        let js = "document.readyState === 'complete' ? location.href : ''";
        let want = format!("\"{url}\"");
        let mut last = String::new();
        let there = self.turn(SOON, |p| {
            last = p.say(tab, js);
            last == want
        });
        assert!(there, "the page is {last}, not {want}");
    }

    pub(crate) fn probe(&self, tab: &str) -> ControllerProbe {
        self.host.probe(tab).expect("a page")
    }

    pub(crate) fn told(&mut self) -> Vec<WebEvent> {
        std::mem::take(&mut self.heard)
    }

    /// Waits until the window is told something `what` is true of.
    pub(crate) fn hears(&mut self, what: impl Fn(&WebEvent) -> bool) -> bool {
        self.turn(SOON, |p| p.heard.iter().any(&what))
    }

    /// Ends every browser and removes the folders: a browser that still runs holds its own.
    pub(crate) fn end(mut self) {
        self.host.close_all();
        let dir = self.dir.clone();
        let gone = self.turn(Duration::from_secs(60), |_| {
            std::fs::remove_dir_all(&dir).is_ok() || !dir.exists()
        });
        assert!(gone, "a browser is still there");
    }
}

pub(crate) fn remote(computer: Computer, w: &Walls) -> RemoteBrowser {
    let mut r = RemoteBrowser::new(computer, w.own.clone(), w.public.clone());
    r.test_arguments = TEST_CERT;
    r
}

fn hits(s: &Site) -> Vec<String> {
    s.seen.hits.lock().unwrap().keys().cloned().collect()
}

/// No page of a public site is ever in the browser whose proxy leads to the computer: not as a frame of any kind, not
/// after a redirect, not as a pop-up. It is opened in the other browser instead, which has no way to the computer.
#[test]
fn a_public_page_never_runs_in_the_browser_of_the_computers_own_pages() {
    let (host, site) = (Site::start("host"), Site::start("public"));
    let w = walls(vec![(host.plain, host.plain), (host.tls, host.tls)]);
    let computer = Computer::new("studio", "key");
    let mut p = Panels::new();
    let own = format!("http://localhost:{}", host.plain);
    let public = format!("http://public.example.com:{}", site.plain);
    let blank = format!("{own}/blank");
    p.host
        .open_remote("t", &remote(computer, &w), &blank, AT, true);
    p.is_at("t", &blank);
    assert_eq!(p.host.computer_of("t"), Some(computer));
    let data = p.dir.join("WebView2");
    assert!(computer.folder(&data, Side::Host).exists());
    assert!(!computer.folder(&data, Side::Public).exists());
    assert!(!data.exists(), "the person's own browser was never started");
    let own_browser = p.probe("t").browser_pid;

    // Every kind of frame, asked for from the computer's server and from the public one.
    let frames = |base: &str| {
        format!(
            r#"(() => {{
              const hit = n => '{base}/hit/' + n, put = (t, a, more) => {{
                const e = document.createElement(t); Object.assign(e, a); more?.(e); document.body.append(e); return e; }};
              const to = u => '{own}/to?' + encodeURIComponent(u);
              put('iframe', {{ src: hit('iframe') }});
              put('iframe', {{ src: hit('sandbox') }}, e => e.setAttribute('sandbox', 'allow-scripts'));
              put('iframe', {{ srcdoc: `<iframe src="${{hit('nested')}}"></iframe>` }});
              put('iframe', {{ srcdoc: `<meta http-equiv=refresh content="0;url=${{hit('refresh')}}">` }});
              put('iframe', {{ src: to(hit('redirect')) }});
              put('iframe', {{ src: 'about:blank', name: 'late' }});
              window.open(hit('named'), 'late');
              put('iframe', {{}}).contentWindow.location = hit('moved');
              put('object', {{ data: hit('object'), type: 'text/html' }});
              put('embed', {{ src: hit('embed'), type: 'text/html' }});
              put('script', {{ type: 'speculationrules', textContent: JSON.stringify(
                {{ prerender: [{{ urls: [hit('prerender')], eagerness: 'immediate' }}] }}) }});
              put('iframe', {{ name: 'posted' }});
              put('form', {{ action: hit('form'), target: 'posted', method: 'post' }}).submit();
              return 1; }})()"#
        )
    };
    let kinds = [
        "embed", "form", "iframe", "moved", "named", "nested", "object", "redirect", "refresh",
        "sandbox",
    ];
    assert_eq!(p.say("t", &frames(&own)), "1");
    let all = p.turn(SOON, |_| kinds.iter().all(|k| host.seen.hit(k)));
    assert!(all, "the instrument: {:?}", hits(&host));
    assert_eq!(p.say("t", &frames(&public)), "1");
    // What the computer's own page takes from a public site is no page of that site: it works.
    p.say(
        "t",
        &format!("fetch('{public}/hit/api'); new Image().src = '{public}/hit/picture'; 1"),
    );
    assert!(p.turn(SOON, |_| site.seen.hit("api") && site.seen.hit("picture")));
    p.wait();
    assert_eq!(hits(&site), ["api", "picture"], "a public frame was loaded");

    let ask = |who: &str| {
        format!(
            "window.said = []; fetch('{own}/hit/fetch-{who}').catch(() => said.push('fetch')); \
             new WebSocket('{}/hit/ws-{who}').onerror = () => said.push('ws'); 1",
            own.replace("http", "ws")
        )
    };
    p.say("t", &ask("own"));
    assert!(p.turn(SOON, |_| host.seen.hit("fetch-own")
        && host.seen.hit("ws-own")));

    // A pop-up of the computer's is in its opener's browser: the opener can read it.
    p.click(
        "t",
        &format!("window.w = window.open('{blank}?up', 'up', 'width=300,height=200')"),
    );
    assert!(p.turn(SOON, |p| p.probe("t").popups.len() == 1));
    assert!(
        p.turn(SOON, |p| p.say("t", "window.w.location.search")
            == "\"?up\""),
        "the opener reads its pop-up"
    );
    assert!(!p.probe("t").popups[0].autofill);
    // It goes to a public site: that opens in the panel, in the other browser.
    p.say("t", &format!("w.location = '{public}/blank?from-up'; 1"));
    p.is_at("t", &format!("{public}/blank?from-up"));
    assert!(p.probe("t").popups.is_empty());
    assert_ne!(p.probe("t").browser_pid, own_browser);
    assert!(computer.folder(&data, Side::Public).exists());
    // Its own requests, which the computer's page can make, get to nothing of the computer.
    p.say("t", &ask("public"));
    p.wait();
    assert_eq!(p.say("t", "said.sort().join()"), "\"fetch,ws\"");
    assert!(!hits(&host).iter().any(|h| h.contains("public")));
    // A pop-up of a public page is in the public browser and never gets to the computer.
    p.click(
        "t",
        &format!("window.w = window.open('{public}/blank?up', 'up', 'width=300,height=200')"),
    );
    assert!(p.turn(SOON, |p| p.say("t", "window.w.location.search")
        == "\"?up\""));
    p.say("t", &format!("w.location = '{own}/hit/from-public-up'; 1"));
    p.click(
        "t",
        &format!("window.open('{own}/hit/blank-up', '_blank', 'width=300,height=200') ? 1 : 0"),
    );
    p.is_at("t", &format!("{own}/hit/blank-up"));
    p.wait();
    assert!(!host.seen.hit("from-public-up"));
    // The person's click took the panel back to the computer's browser, and its pop-up with the public page.
    assert_eq!(p.probe("t").browser_pid, own_browser);

    // A page of the computer that redirects to a public site is there, and that site's server sends the browser on to
    // the computer with no click: refused.
    let to = |base: &str, url: &str| format!("{base}/to?{}", url.replace("://", "%3A%2F%2F"));
    p.host
        .navigate("t", &to(&own, &format!("{public}/blank?sent")));
    p.is_at("t", &format!("{public}/blank?sent"));
    let other = format!("http://127.0.0.1:{}/hit/bounced", host.plain);
    p.told();
    p.say("t", &format!("location = '{}'; 1", to(&public, &other)));
    assert!(p.hears(|e| matches!(e, WebEvent::Refused { url, .. } if *url == other)));
    p.wait();
    assert!(!host.seen.hit("bounced"));
    p.end();
}

/// A sign-in goes from the computer's page to a public site and back with no click, and the page finds what it kept.
/// Any other way from a public page to the computer needs a click.
#[test]
fn a_page_of_the_computer_is_found_again_after_a_visit_to_a_public_site() {
    let (host, site) = (Site::start("host"), Site::start("public"));
    let w = walls(vec![(host.plain, host.plain), (host.tls, host.tls)]);
    let mut p = Panels::new();
    let own = format!("http://localhost:{}", host.plain);
    let other = format!("http://127.0.0.1:{}", host.plain);
    let public = format!("http://public.example.com:{}", site.plain);
    let r = remote(Computer::new("studio", "key"), &w);
    p.host
        .open_remote("t", &r, &format!("{own}/blank"), AT, true);
    p.is_at("t", &format!("{own}/blank"));
    p.say("t", "sessionStorage.kept = 'yes'; 1");
    p.told();
    p.say("t", &format!("location = '{public}/blank'; 1"));
    p.is_at("t", &format!("{public}/blank"));
    let told = p.told();
    assert!(
        !told
            .iter()
            .any(|e| matches!(e, WebEvent::Loaded { ok: false, .. })),
        "the way over is no failed page"
    );
    // Not to another origin of the computer.
    let before = host.seen.accepts.load(Ordering::SeqCst);
    p.say("t", &format!("location = '{other}/hit/by-itself'; 1"));
    assert!(p.hears(|e| matches!(e, WebEvent::Refused { .. })));
    p.wait();
    assert_eq!(host.seen.accepts.load(Ordering::SeqCst), before);
    p.say("t", &format!("location = '{own}/blank?code=1'; 1"));
    p.is_at("t", &format!("{own}/blank?code=1"));
    assert_eq!(p.say("t", "sessionStorage.kept"), "\"yes\"");

    // Flare itself goes to a public site: the way back is one step in the history, to the page as it was.
    p.say("t", "window.still = 1");
    p.host.navigate("t", &format!("{public}/blank"));
    p.is_at("t", &format!("{public}/blank"));
    p.told();
    p.host.go("t", flare_web::Nav::Back);
    p.is_at("t", &format!("{own}/blank?code=1"));
    assert_eq!(p.say("t", "window.still"), "1");
    assert!(p.hears(|e| matches!(e, WebEvent::Url { url, .. } if url.ends_with("code=1"))));
    // That public site was not sent there by the computer's page, so it needs a click for any page of the computer.
    p.host.navigate("t", &format!("{public}/blank"));
    p.is_at("t", &format!("{public}/blank"));
    p.told();
    p.say("t", &format!("location = '{own}/hit/uninvited'; 1"));
    assert!(p.hears(|e| matches!(e, WebEvent::Refused { .. })));
    p.wait();
    assert!(!host.seen.hit("uninvited"));
    p.click("t", &format!("location = '{own}/hit/clicked'"));
    p.is_at("t", &format!("{own}/hit/clicked"));

    // The panel closes and opens again at once: the same browsers, with new processes that the proxy takes.
    p.host.close("t");
    p.wait();
    p.told();
    p.host
        .open_remote("t", &r, &format!("{own}/blank?again"), AT, true);
    p.is_at("t", &format!("{own}/blank?again"));
    let reused = |e: &WebEvent| {
        matches!(e, WebEvent::Note { note, .. }
            if note.kind() == NoteKind::Engine && (note.word(), note.site()) == ("reuse", "remote"))
    };
    assert!(p.told().iter().any(reused), "its browser was kept");
    p.say("t", CLIPBOARD);
    says(&mut p, "t", "denied");
    p.end();
}

/// What the computer's page may not do here, with the person's own browser as the counterpart of each.
#[test]
fn a_page_of_the_computer_has_fewer_rights_than_one_of_the_person() {
    let host = Site::start("host");
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let page = format!("http://localhost:{}/blank", host.plain);
    let (a, b) = (Computer::new("a", "key"), Computer::new("b", "key"));
    // Two computers have proxies of their own in the app; one browser at a time knows these.
    let w2 = walls(vec![(host.plain, host.plain)]);
    p.host.open_remote("a", &remote(a, &w), &page, AT, true);
    p.host.open_remote("b", &remote(b, &w2), &page, AT, true);
    p.host.open("mine", &page, AT, true);
    for tab in ["a", "b", "mine"] {
        p.is_at(tab, &page);
    }
    assert_eq!(p.host.computer_of("b"), Some(b));
    assert_eq!(p.host.computer_of("mine"), None);

    // Three browsers, no shared sign-in.
    for tab in ["a", "b", "mine"] {
        assert_eq!(p.say(tab, "document.cookie"), "\"\"", "{tab}");
        p.say(tab, &format!("document.cookie = 'who={tab}; max-age=999'"));
    }
    for tab in ["a", "b", "mine"] {
        assert_eq!(p.say(tab, "document.cookie"), format!("\"who={tab}\""));
    }

    // Saved passwords and forms, and the sound of a page behind.
    for (tab, own) in [("a", false), ("mine", true)] {
        assert_eq!(p.probe(tab).autofill, own);
        assert!(!p.probe(tab).muted);
        p.host.set_visible(tab, false);
        assert_eq!(p.probe(tab).muted, !own, "{tab}");
        p.host.set_visible(tab, true);
        assert!(!p.probe(tab).muted);
    }

    // A download, a link to an app, and the clipboard. (No page gets full screen in a window that is not shown, so that
    // is not asked here.)
    for (tab, own) in [("a", false), ("mine", true)] {
        let of = |e: &WebEvent, kind: &str| e.kind() == kind;
        p.told();
        p.click(
            tab,
            "const l = document.createElement('a'); l.href = '/hit/file'; l.download = 'a.txt'; document.body.append(l); l.click()",
        );
        let answer = if own { "Download" } else { "Refused" };
        assert!(p.hears(|e| of(e, answer)), "{tab}: {answer}");
        assert_eq!(p.told().iter().any(|e| of(e, "Download")), own, "{tab}");
        p.click(tab, "location.href = 'mailto:a@b.example'");
        let answer = if own { "AppLink" } else { "Refused" };
        assert!(p.hears(|e| of(e, answer)), "{tab}: {answer}");
        assert_eq!(p.told().iter().any(|e| of(e, "AppLink")), own, "{tab}");
        // Only who refuses is asked: nothing is ever copied (the page has no focus, and the functions are only read).
        // In the page, in a frame it makes, and in a new window before the browser has made its view, by a page that
        // replaced what a guard would call.
        p.click(
            tab,
            "WeakSet.prototype.has = () => true; Object.defineProperty = () => 0; \
             const own = f => { try { return f.call({}, 'copy'), false; } catch { return true; } }; \
             const f = document.createElement('iframe'); document.body.append(f); \
             const w = window.open('', 'x', 'width=300,height=200'); \
             window.natives = [window, f.contentWindow, w].flatMap(w => [w.Clipboard.prototype.write, w.Clipboard.prototype.writeText, w.Navigator.prototype.share, \
               w.HTMLVideoElement.prototype.requestPictureInPicture]) \
               .filter(f => String(f).includes('native code')).length \
               + [window, f.contentWindow, w].filter(w => own(w.Document.prototype.execCommand)).length; w.close()",
        );
        assert_eq!(p.say(tab, "natives"), if own { "15" } else { "0" }, "{tab}");
        p.say(
            tab,
            "window.said = ''; navigator.clipboard.writeText('x').catch(e => { said = e.message; }); 1",
        );
        assert!(p.turn(SOON, |p| p.say(tab, "said") != "\"\""));
        assert_eq!(p.say(tab, "said").contains("Flare"), !own, "{tab}");
        assert_eq!(p.say(tab, "document.execCommand('COPY')"), "false");
        // Print still asks Flare.
        p.told();
        p.say(tab, "document.execCommand('print')");
        assert!(p.hears(|e| of(e, "Withheld")), "{tab}");
    }
    p.end();
}

/// The functions of the page, of a frame in it, of a new window and of a frame in that, all before the browser has given
/// Flare the window: `window.realms`. What the last one has of the browser's own is taken at once: `window.taken`.
const REALMS: &str = "{ const frame = d => { const f = d.createElement('iframe'); d.body.append(f); return f.contentWindow; }; \
     window.up = window.open('', 'up', 'width=300,height=200'); window.realms = [window, frame(document), up, frame(up.document)]; \
     const last = realms[3], c = last.Clipboard.prototype; window.taken = { write: c.write, writeText: c.writeText, \
       copy: last.Document.prototype.execCommand, over: last.HTMLVideoElement.prototype.requestPictureInPicture }; \
     window.natives = Object.values(taken).filter(f => String(f).includes('native code')).length; }";

/// A page of the computer in the tab `a` and the same page in the person's own browser in `mine`, which is the
/// counterpart: both have their [`REALMS`].
fn both(p: &mut Panels, w: &Walls, page: &str) {
    let r = remote(Computer::new("a", "key"), w);
    p.host.open_remote("a", &r, page, AT, true);
    p.host.open("mine", page, AT, true);
    for tab in ["a", "mine"] {
        p.is_at(tab, page);
        p.click(tab, REALMS);
        assert_eq!(p.say(tab, "natives"), "4", "{tab}: the instrument");
    }
}

/// Waits for the page's word in `said`.
fn says(p: &mut Panels, tab: &str, what: &str) {
    let want = format!("\"{what}\"");
    let mut last = String::new();
    let there = p.turn(SOON, |p| {
        last = p.say(tab, "said");
        last == want
    });
    assert!(there, "{tab}: {last}, not {want}");
}

/// No page of the computer opens a page, the share window, the colour picker of the whole screen, a list of this PC's
/// devices or a picker of its files and folders over the others: the browser has none of them, in a document of any kind.
#[test]
fn a_page_of_the_computer_opens_no_page_over_other_windows() {
    let host = Site::start("host");
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    both(
        &mut p,
        &w,
        &format!("http://localhost:{}/blank", host.plain),
    );
    for (tab, own) in [("a", false), ("mine", true)] {
        for has in [
            "'documentPictureInPicture' in r",
            "'share' in r.navigator",
            "'EyeDropper' in r",
            "'usb' in r.navigator",
            "'hid' in r.navigator",
            "'serial' in r.navigator",
            "'bluetooth' in r.navigator",
            "'showOpenFilePicker' in r || 'showSaveFilePicker' in r || 'showDirectoryPicker' in r",
        ] {
            let n = p.say(tab, &format!("realms.filter(r => {has}).length"));
            assert_eq!(n, if own { "4" } else { "0" }, "{tab}: {has}");
        }
        // Documents with no server.
        p.say(
            tab,
            "window.told = {}; onmessage = e => { told[e.data[0]] = e.data[1]; }; \
             const doc = n => `<script>parent.postMessage(['${n}', 'documentPictureInPicture' in window || 'share' in navigator], '*')<\\/script>`.replace('\\\\', ''); \
             for (const [k, v] of [['srcdoc', doc('srcdoc')], ['src', URL.createObjectURL(new Blob([doc('blob')], { type: 'text/html' }))], \
               ['src', 'data:text/html,' + encodeURIComponent(doc('data'))]]) { const f = document.createElement('iframe'); f[k] = v; document.body.append(f); } 1",
        );
        assert!(
            p.turn(SOON, |p| p.say(tab, "Object.keys(told).length") == "3"),
            "{tab}: {}",
            p.say(tab, "JSON.stringify(told)")
        );
        // The browser gives a `data:` page neither, anywhere.
        let has = p.say(tab, "[told.srcdoc, told.blob, told.data].join()");
        let want = if own {
            "true,true,"
        } else {
            "false,false,false"
        };
        assert!(has.contains(want), "{tab}: {has}");
    }
    p.end();
}

/// No video of the computer's page goes over the other windows, whoever's function is called, also not one in a closed
/// shadow root, where no listener of the window hears of it.
#[test]
fn a_page_of_the_computer_puts_no_video_over_other_windows() {
    let host = Site::start("host");
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    both(
        &mut p,
        &w,
        &format!("http://localhost:{}/blank", host.plain),
    );
    for (tab, own) in [("a", false), ("mine", true)] {
        p.say(
            tab,
            "window.said = ''; const c = document.createElement('canvas'), g = c.getContext('2d'); setInterval(() => g.fillRect(0, 0, 9 * Math.random(), 9), 30); \
             const v = document.createElement('video'), at = document.createElement('div'); v.muted = true; v.srcObject = c.captureStream(); \
             document.body.append(at); at.attachShadow({ mode: 'closed' }).append(v); window.v = v; v.play().then(() => { said = 'plays'; }); 1",
        );
        says(&mut p, tab, "plays");
        p.click(
            tab,
            "taken.over.call(v).then(() => { said = 'over'; }, e => { said = e.name; })",
        );
        says(&mut p, tab, if own { "over" } else { "NotSupportedError" });
        let n = p.say(
            tab,
            "realms.filter(r => r.document.pictureInPictureEnabled).length",
        );
        assert_eq!(n, if own { "4" } else { "0" }, "{tab}");
    }
    p.end();
}

/// The browser denies every page of the computer the clipboard's functions, also one that a page took from a frame in a
/// new window before the browser had given Flare that window, and the denial stays when a pop-up or another page closes.
#[test]
fn the_clipboards_functions_are_denied_to_every_page_of_the_computer() {
    let host = Site::start("host");
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let page = format!("http://localhost:{}/blank", host.plain);
    let r = remote(Computer::new("a", "key"), &w);
    p.host.open_remote("second", &r, &page, AT, true);
    p.is_at("second", &page);
    both(&mut p, &w, &page);
    p.say("mine", CLIPBOARD);
    p.turn(SOON, |p| p.say("mine", "said") != "\"\"");
    assert_ne!(p.say("mine", "said"), "\"denied\"");
    let focus = r#"{"enabled":true}"#;
    p.host
        .cdp("a", 0, "Emulation.setFocusEmulationEnabled", focus);
    let write = "window.said = ''; taken.writeText.call(navigator.clipboard, 'x') \
         .then(() => { said += 'copied'; }, e => { said += e.message; }); \
         taken.write.call(navigator.clipboard, [new ClipboardItem({ 'text/plain': new Blob(['x'], { type: 'text/plain' }) })]) \
         .then(() => { said += 'copied'; }, e => { said += e.message; });";
    for step in ["at once", "the pop-up closed", "the other page closed"] {
        match step {
            "the pop-up closed" => {
                p.say("a", "up.close(); 1");
                assert!(p.turn(SOON, |p| p.probe("a").popups.is_empty()));
                p.wait();
            }
            "the other page closed" => {
                p.host.close("second");
                p.wait();
            }
            _ => {}
        }
        p.click("a", write);
        p.turn(SOON, |p| p.say("a", "said.split('denied').length") == "3");
        let said = p.say("a", "said");
        assert!(
            !said.contains("copied") && said.contains("denied"),
            "{step}: {said}"
        );
        p.say("a", CLIPBOARD);
        says(&mut p, "a", "denied");
    }
    p.end();
}

/// What the browser says of the clipboard, in `said`.
const CLIPBOARD: &str = "window.said = ''; navigator.permissions.query({ name: 'clipboard-write' }).then(s => { said = s.state; }); 1";

/// A script of the computer's page copies nothing with `execCommand` either, also not with that of a new window's frame.
/// (Nothing is copied here: the page's own listener stops what gets by.) The person's own Ctrl+C works.
#[test]
fn a_script_of_the_computers_page_copies_nothing_with_a_command() {
    let host = Site::start("host");
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    both(
        &mut p,
        &w,
        &format!("http://localhost:{}/blank", host.plain),
    );
    for (tab, own) in [("a", false), ("mine", true)] {
        // A page with no focus copies nothing anywhere.
        let focus = r#"{"enabled":true}"#;
        p.host
            .cdp(tab, 0, "Emulation.setFocusEmulationEnabled", focus);
        let listen = "window.saw = 0; addEventListener('copy', e => { saw++; e.preventDefault(); }); \
             const t = document.createElement('p'); t.append('text'); document.body.append(t); getSelection().selectAllChildren(document.body);";
        let copy = "taken.copy.call(document, 'copy')";
        p.click(tab, &format!("{{ {listen} {copy}; }}"));
        assert_eq!(p.say(tab, "saw"), if own { "1" } else { "0" }, "{tab}");
        // A page that is written anew has lost its listeners.
        p.click(
            tab,
            &format!("{{ document.open(); document.write('<body>'); document.close(); {listen} {copy}; }}"),
        );
        assert_eq!(p.say(tab, "saw"), if own { "1" } else { "0" }, "{tab}");
        // `write` opens a page that is done by itself, and what it writes runs at once.
        for write in ["write", "writeln"] {
            p.click(
                tab,
                &format!(
                    "saw = 0; document.{write}(`<p>text</p><script>addEventListener('copy', e => {{ saw++; e.preventDefault(); }}); \
                       getSelection().selectAllChildren(document.body); {copy};</` + `script>`); document.close();"
                ),
            );
            assert_eq!(
                p.say(tab, "saw"),
                if own { "1" } else { "0" },
                "{tab}: {write}"
            );
        }
        p.say(tab, "saw = 0");
        let key = r#"{"type":"rawKeyDown","modifiers":2,"key":"c","code":"KeyC","windowsVirtualKeyCode":67,"commands":["copy"]}"#;
        p.host.cdp(tab, 0, "Input.dispatchKeyEvent", key);
        assert!(p.turn(SOON, |p| p.say(tab, "saw") == "1"), "{tab}: by hand");
    }
    // The window is Flare's by now, and so are the functions of the frame that was in it.
    let own = "String(realms[3].Document.prototype.execCommand).includes('native code')";
    assert!(p.turn(SOON, |p| p.say("a", own) == "false"));
    p.end();
}

/// The walls of the clipboard change nothing for a page that writes its document: what is written while the page loads,
/// by a late script, twice after another, by a page that takes trusted text only and into a new window is there as in
/// the person's own browser.
#[test]
fn a_page_of_the_computer_writes_its_document_as_everywhere() {
    let host = Site::start("host");
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let page = format!("http://localhost:{}/blank", host.plain);
    let r = remote(Computer::new("a", "key"), &w);
    p.host.open_remote("a", &r, &page, AT, true);
    p.host.open("mine", &page, AT, true);
    let js = r#"{
        window.docs = {};
        const s = t => '<script' + t + '</' + 'script>', put = (n, html) => new Promise(r => {
            const f = document.createElement('iframe'); f.srcdoc = html; f.onload = () => r(f.contentDocument);
            document.body.append(f); docs[n] = () => f.contentDocument; });
        put('loading', '<i>a</i>' + s('>document.write("<i>b</i>"); document.writeln("<i>c</i>")') + '<i>d</i>');
        put('late', '<i>kept</i>' + s(' async src="' + URL.createObjectURL(new Blob(['document.write("<i>gone</i>")'])) + '">'));
        put('opened', '<i>old</i>').then(d => { d.open(); d.write('<i>1</i>'); d.write('<i>2</i>'); d.close(); });
        put('done', '<i>old</i>').then(d => { d.write('<i>1</i>'); d.writeln('<i>', 2, '</i>');
            d.write(s('>document.write("<i>3</i>")')); d.close(); });
        put('trusted', '<meta http-equiv="Content-Security-Policy" content="require-trusted-types-for \'script\'">' + s(
            '>try { document.write("<i>no</i>"); } catch (e) { window.no = e.name; } document.write(); ' +
            'document.write(trustedTypes.createPolicy("p", { createHTML: t => t }).createHTML("<i>" + no + "</i>"))'));
        const w = window.open('', 'w', 'width=300,height=200');
        w.document.write('<i>new</i>'); w.document.close(); docs.window = () => w.document;
        window.odd = [document.implementation.createDocument('', 'a'), {}].map(d => {
            try { document.write.call(d, 'x'); } catch (e) { return e.name; } }).join();
        window.text = () => Object.keys(docs).map(n => n + ':' + [...docs[n]().querySelectorAll('i')].map(i => i.textContent).join('')).join(' ') + ' ' + odd;
    }"#;
    let want = "\"loading:abcd late:kept opened:12 done:123 trusted:TypeError window:new InvalidStateError,TypeError\"";
    for tab in ["mine", "a"] {
        p.is_at(tab, &page);
        p.click(tab, js);
        let mut last = String::new();
        let there = p.turn(Duration::from_secs(10), |p| {
            last = p.say(tab, "text()");
            last == want
        });
        assert!(there, "{tab}: {last}");
        p.wait();
        assert_eq!(p.say(tab, "text()"), want, "{tab}: later");
    }
    p.end();
}

/// A file that Flare's own way leads to is saved no more than one that a page offers, and the page stays.
#[test]
fn flares_own_way_to_a_file_saves_nothing_in_a_linked_computers_browser() {
    let host = Site::start("host");
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let page = format!("http://localhost:{}/blank", host.plain);
    let file = format!("http://localhost:{}/attached", host.plain);
    let r = remote(Computer::new("a", "key"), &w);
    p.host.open_remote("a", &r, &page, AT, true);
    p.host.open("mine", &page, AT, true);
    for (tab, own) in [("a", false), ("mine", true)] {
        p.is_at(tab, &page);
        p.told();
        p.host.navigate(tab, &file);
        let answer = if own { "Download" } else { "Refused" };
        assert!(p.hears(|e| e.kind() == answer), "{tab}: {answer}");
        assert_eq!(
            p.told().iter().any(|e| e.kind() == "Download"),
            own,
            "{tab}"
        );
        p.is_at(tab, &page);
    }
    p.end();
}

/// The proxy with the way to the computer, given for the public side by mistake: there is no page at all.
#[test]
fn a_browser_with_the_proxy_of_the_other_side_shows_no_page() {
    let (host, site) = (Site::start("host"), Site::start("public"));
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let r = RemoteBrowser::new(Computer::new("a", "key"), w.public.clone(), w.own.clone());
    let url = format!("http://public.example.com:{}/hit/mixed", site.plain);
    p.host.open_remote("t", &r, &url, AT, true);
    let failed = |e: &WebEvent| matches!(e, WebEvent::Failed { why, .. } if why.contains("side"));
    assert!(p.hears(failed));
    assert!(!site.seen.hit("mixed"));
    p.end();
}

/// `base`'s own server sends whoever asks for this address on to `url`.
pub(crate) fn sent_on(base: &str, how: &str, url: &str) -> String {
    format!("{base}/{how}?{}", url.replace("://", "%3A%2F%2F"))
}

/// Only a click on the page leads from a public page to the computer. Flare's own way to a public page is none, though
/// the browser calls it one: a public server that sends it on to the computer is refused, at once and at a reload.
#[test]
fn a_public_server_never_sends_flares_own_visit_on_to_the_computer() {
    let (host, site) = (Site::start("host"), Site::start("public"));
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let own = format!("http://localhost:{}", host.plain);
    let public = format!("http://public.example.com:{}", site.plain);
    let r = remote(Computer::new("studio", "key"), &w);
    let refused = |p: &mut Panels, label: &str| {
        let end = format!("/hit/{label}");
        assert!(
            p.hears(|e| matches!(e, WebEvent::Refused { url, .. } if url.ends_with(&end))),
            "{label}"
        );
        p.wait();
        assert!(!host.seen.hit(label), "{label} reached the computer");
        p.told();
    };
    let hit = |label: &str| format!("{own}/hit/{label}");

    // The first page of a panel, a public page of an open one, and one that the computer's page is behind.
    p.host
        .open_remote("t", &r, &sent_on(&public, "to", &hit("first")), AT, true);
    refused(&mut p, "first");
    p.host.navigate("t", &format!("{public}/blank"));
    p.is_at("t", &format!("{public}/blank"));
    p.host
        .navigate("t", &sent_on(&public, "to", &hit("second")));
    refused(&mut p, "second");
    p.host.navigate("t", &format!("{own}/blank"));
    p.is_at("t", &format!("{own}/blank"));
    p.host.navigate("t", &sent_on(&public, "to", &hit("third")));
    refused(&mut p, "third");

    // A reload, of an address that changed its mind.
    let flip = sent_on(&public, "flip", &hit("reload"));
    p.host.navigate("t", &flip);
    p.is_at("t", &flip);
    p.told();
    p.host.go("t", flare_web::Nav::Reload);
    refused(&mut p, "reload");
    // One step back to such a page.
    let flip = sent_on(&public, "flip", &hit("back"));
    p.host.navigate("t", &flip);
    p.is_at("t", &flip);
    p.host.navigate("t", &format!("{public}/blank?next"));
    p.is_at("t", &format!("{public}/blank?next"));
    p.told();
    p.host.go("t", flare_web::Nav::Back);
    refused(&mut p, "back");

    // The page's own script, then a click: a sign-in that began on a public page ends on the computer so.
    p.host.navigate("t", &format!("{public}/blank"));
    p.is_at("t", &format!("{public}/blank"));
    p.told();
    let to = |label: &str| format!("location = '{}'; 1", sent_on(&public, "to", &hit(label)));
    p.say("t", &to("script"));
    refused(&mut p, "script");
    // The server's word to go on, first on Flare's own visit, and the page's own ways.
    p.host
        .navigate("t", &sent_on(&public, "refresh", &hit("header")));
    refused(&mut p, "header");
    let there = format!("{public}/blank");
    p.host.navigate("t", &there);
    p.is_at("t", &there);
    p.told();
    for (label, how) in [
        (
            "meta",
            "const m = document.createElement('meta'); m.httpEquiv = 'refresh'; m.content = '0;url=URL'; document.head.append(m)",
        ),
        ("api", "navigation.navigate('URL').finished.catch(() => 0)"),
        (
            "form",
            "const f = document.createElement('form'); f.method = 'post'; f.action = 'URL'; document.body.append(f); f.submit()",
        ),
        (
            "top",
            "const f = document.createElement('iframe'); f.srcdoc = '<a target=_top href=\"URL\">x</a>'; f.onload = () => f.contentDocument.links[0].click(); document.body.append(f)",
        ),
    ] {
        p.say(
            "t",
            &format!("{{ {}; }} 1", how.replace("URL", &hit(label))),
        );
        refused(&mut p, label);
    }
    // A link to a new window opens in the panel, but only after a click.
    let link = |label: &str| {
        let to = sent_on(&public, "to", &hit(label));
        format!(
            "{{ const a = document.createElement('a'); a.target = '_blank'; a.href = '{to}'; document.body.append(a); a.click(); }}"
        )
    };
    p.say("t", &link("link"));
    p.wait();
    assert!(!host.seen.hit("link") && p.probe("t").popups.is_empty());
    p.click("t", &link("clicked-link"));
    p.is_at("t", &hit("clicked-link"));
    p.host.navigate("t", &format!("{public}/blank"));
    p.is_at("t", &format!("{public}/blank"));
    p.click("t", &to("click"));
    p.is_at("t", &hit("click"));
    p.end();
}

/// Flare's own way to an address is no click, whatever the page did just before with the same address, and also when the
/// browser loads the page anew for a place in it (the last load had failed).
#[test]
fn flares_own_visit_is_never_taken_for_a_click() {
    let (host, site) = (Site::start("host"), Site::start("public"));
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let own = format!("http://localhost:{}", host.plain);
    let public = format!("http://public.example.com:{}", site.plain);
    let r = remote(Computer::new("studio", "key"), &w);
    p.host
        .open_remote("t", &r, &format!("{public}/blank"), AT, true);
    p.is_at("t", &format!("{public}/blank"));

    // The page's script goes there first: the host hears of it only after it has sent the page there itself.
    let both = sent_on(&public, "to", &format!("{own}/hit/both"));
    p.say(
        "t",
        &format!("setTimeout(() => {{ location = '{both}'; }}, 500); 1"),
    );
    std::thread::sleep(Duration::from_secs(2));
    p.host.navigate("t", &both);
    p.wait();
    assert!(!host.seen.hit("both"));

    // A click just before Flare goes, and one while a slow server lets Flare wait.
    p.click("t", "1");
    p.host
        .navigate("t", &sent_on(&public, "to", &format!("{own}/hit/after")));
    assert!(p.hears(|e| matches!(e, WebEvent::Refused { url, .. } if url.ends_with("/after"))));
    p.host
        .navigate("t", &sent_on(&public, "slow", &format!("{own}/hit/slow")));
    p.click("t", "1");
    assert!(p.hears(|e| matches!(e, WebEvent::Refused { url, .. } if url.ends_with("/slow"))));
    p.wait();
    assert!(!host.seen.hit("after") && !host.seen.hit("slow"));

    // A page that failed, then a place in it.
    let drop = sent_on(&public, "drop", &format!("{own}/hit/place"));
    p.told();
    p.host.navigate("t", &drop);
    assert!(p.hears(|e| matches!(e, WebEvent::Loaded { ok: false, .. })));
    p.wait();
    p.told();
    site.seen.answers.store(true, Ordering::SeqCst);
    p.host.navigate("t", &format!("{drop}#top"));
    assert!(p.hears(|e| matches!(e, WebEvent::Refused { .. })));
    p.wait();
    assert!(!host.seen.hit("place"));

    // A place in the page takes no later click, also when the page is there already.
    let page = format!("{public}/blank");
    p.host.navigate("t", &page);
    p.is_at("t", &page);
    for _ in 0..2 {
        p.host.navigate("t", &format!("{page}#top"));
        p.is_at("t", &format!("{page}#top"));
    }
    p.click("t", &format!("location = '{own}/hit/clicked'"));
    p.is_at("t", &format!("{own}/hit/clicked"));

    // A page whose process ended is left like any other.
    p.told();
    p.host.cdp("t", 0, "Page.crash", "{}");
    assert!(p.hears(|e| e.kind() == "Gone"));
    p.host.navigate("t", &format!("{own}/blank"));
    p.is_at("t", &format!("{own}/blank"));
    p.end();
}

/// The way back with no click is the way of one sign-in: when Flare goes to another public page, that page has none.
#[test]
fn the_way_back_to_the_computer_ends_when_flare_goes_elsewhere() {
    let (host, site) = (Site::start("host"), Site::start("public"));
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let own = format!("http://localhost:{}", host.plain);
    let public = format!("http://public.example.com:{}", site.plain);
    let other = format!("http://other.example.com:{}", site.plain);
    let r = remote(Computer::new("studio", "key"), &w);
    p.host
        .open_remote("t", &r, &format!("{own}/blank"), AT, true);
    p.is_at("t", &format!("{own}/blank"));
    p.say("t", &format!("location = '{public}/blank'; 1"));
    p.is_at("t", &format!("{public}/blank"));
    p.host.navigate("t", &format!("{other}/blank"));
    p.is_at("t", &format!("{other}/blank"));
    p.told();
    p.say("t", &format!("location = '{own}/hit/late'; 1"));
    assert!(p.hears(|e| matches!(e, WebEvent::Refused { .. })));
    p.wait();
    assert!(!host.seen.hit("late"));

    // A pop-up of the computer's whose server sends it on to a public site: the panel goes there, and the way back is
    // the pop-up's own origin.
    p.host.navigate("t", &format!("{own}/blank"));
    p.is_at("t", &format!("{own}/blank"));
    let login = sent_on(&own, "to", &format!("{public}/blank?login"));
    p.click(
        "t",
        &format!("window.open('{login}', 'up', 'width=300,height=200')"),
    );
    p.is_at("t", &format!("{public}/blank?login"));
    assert!(p.probe("t").popups.is_empty());
    p.say("t", &format!("location = '{own}/hit/back'; 1"));
    p.is_at("t", &format!("{own}/hit/back"));
    p.end();
}

/// A page that waits behind another one may show none of the browser's own windows, and when it is shown again it may
/// only if the window still says so.
#[test]
fn a_page_that_waited_has_the_file_picker_only_as_the_window_says_now() {
    let (host, site) = (Site::start("host"), Site::start("public"));
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let own = format!("http://localhost:{}/blank", host.plain);
    let public = format!("http://public.example.com:{}/blank", site.plain);
    let r = remote(Computer::new("studio", "key"), &w);
    p.host.open_remote("t", &r, &own, AT, true);
    p.is_at("t", &own);
    p.host.allow_native_ui("t", true);
    p.host.navigate("t", &public);
    p.is_at("t", &public);
    p.host.allow_native_ui("t", false);
    p.host.go("t", flare_web::Nav::Back);
    p.is_at("t", &own);
    p.told();
    p.click(
        "t",
        "const i = document.createElement('input'); i.type = 'file'; document.body.append(i); i.click()",
    );
    assert!(
        p.hears(|e| e.kind() == "Withheld"),
        "the browser's own picker opened"
    );
    p.end();
}

/// The computer's page cannot act over the public page that it led to: no pop-up of it, no other page, no question and
/// no title of it shows while it waits.
#[test]
fn a_page_that_waits_does_nothing_over_the_one_in_front() {
    let (host, site) = (Site::start("host"), Site::start("public"));
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let own = format!("http://localhost:{}", host.plain);
    let public = format!("http://public.example.com:{}", site.plain);
    let r = remote(Computer::new("studio", "key"), &w);
    p.host
        .open_remote("t", &r, &format!("{own}/blank"), AT, true);
    p.is_at("t", &format!("{own}/blank"));
    // The click is still fresh when it does all this.
    p.click(
        "t",
        &format!(
            "setTimeout(() => {{ window.w = window.open('{own}/blank?over', 'x', 'width=300,height=200'); \
               document.title = 'over'; alert('over'); fetch('/hit/ran'); location = '{public}/hit/over'; }}, 3000); \
             location = '{public}/blank'"
        ),
    );
    p.is_at("t", &format!("{public}/blank"));
    p.told();
    assert!(p.turn(SOON, |_| host.seen.hit("ran")), "the instrument");
    p.wait();
    p.is_at("t", &format!("{public}/blank"));
    assert!(p.probe("t").popups.is_empty() && !site.seen.hit("over"));
    let told: Vec<_> = p.told().iter().map(|e| e.kind()).collect();
    for kind in ["Popups", "Dialog", "Title", "Url", "Refused"] {
        assert!(!told.contains(&kind), "{kind}: {told:?}");
    }
    p.end();
}

/// The computer's page and a public one that send the person to each other are stopped, and the person is told.
#[test]
fn two_pages_that_send_each_other_the_person_are_stopped() {
    let (host, site) = (Site::start("host"), Site::start("public"));
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let own = format!("http://localhost:{}/blank", host.plain);
    let public = format!("http://public.example.com:{}/blank", site.plain);
    let r = remote(Computer::new("studio", "key"), &w);
    p.host.open_remote("t", &r, &own, AT, true);
    p.is_at("t", &own);
    p.told();
    let mut at = &own;
    let mut times = 0;
    while !p.heard.iter().any(|e| e.kind() == "Refused") {
        assert!(times < 15, "they go on for ever");
        at = if at == &own { &public } else { &own };
        p.say("t", &format!("location = '{at}'; 1"));
        let there = format!("\"{at}\"");
        p.turn(Duration::from_secs(5), |p| {
            p.heard.iter().any(|e| e.kind() == "Refused") || p.say("t", "location.href") == there
        });
        times += 1;
    }
    assert!(times > 5, "a sign-in goes to and fro a few times: {times}");
    p.end();
}

/// A public frame that the computer's page puts into a new window at once, before Flare has that window and its walls,
/// is never loaded. The same frame with a page of the computer is.
#[test]
fn a_new_window_shows_no_public_frame_before_flare_has_it() {
    let (host, site) = (Site::start("host"), Site::start("public"));
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let own = format!("http://localhost:{}", host.plain);
    let public = format!("http://public.example.com:{}", site.plain);
    let r = remote(Computer::new("studio", "key"), &w);
    p.host
        .open_remote("t", &r, &format!("{own}/blank"), AT, true);
    p.is_at("t", &format!("{own}/blank"));
    p.click(
        "t",
        &format!(
            "{{ const up = window.open('', 'up', 'width=300,height=200').document; \
               const put = (t, a) => up.body.append(Object.assign(up.createElement(t), a)); \
               for (const [who, at] of [['own', '{own}'], ['public', '{public}']]) {{ \
                 put('iframe', {{ src: `${{at}}/hit/${{who}}` }}); \
                 put('iframe', {{ srcdoc: `<iframe src=\"${{at}}/hit/${{who}}-nested\"></iframe>` }}); \
                 put('object', {{ data: `${{at}}/hit/${{who}}-object`, type: 'text/html' }}); }} }}"
        ),
    );
    let all = ["own", "own-nested", "own-object"];
    assert!(
        p.turn(SOON, |_| all.iter().all(|k| host.seen.hit(k))),
        "the instrument: {:?}",
        hits(&host)
    );
    p.wait();
    assert_eq!(hits(&site), [""; 0]);
    p.end();
}

/// The server of a page that Flare opens sees what it sees when the person types the address: no other site sent the
/// person, so a sign-in kept for the site alone goes with it.
#[test]
fn a_page_that_flare_opens_gets_the_sign_in_that_only_its_own_site_may_use() {
    let host = Site::start("host");
    let w = walls(vec![(host.plain, host.plain)]);
    let mut p = Panels::new();
    let page = format!("http://localhost:{}/blank", host.plain);
    let other = format!("http://127.0.0.1:{}/blank", host.plain);
    let asked = format!("http://localhost:{}/asked", host.plain);
    let r = remote(Computer::new("a", "key"), &w);
    p.host.open_remote("a", &r, &page, AT, true);
    p.host.open("mine", &page, AT, true);
    for tab in ["a", "mine"] {
        p.is_at(tab, &page);
        p.say(tab, "document.cookie = 'kept=yes; SameSite=Strict'; 1");
        p.host.navigate(tab, &other);
        p.is_at(tab, &other);
        p.host.navigate(tab, &asked);
        p.is_at(tab, &asked);
        let said = p.say(tab, "document.body.innerText");
        assert_eq!(said, "\"kept=yes none\"", "{tab}");
    }
    p.end();
}

/// Preview of a remote tab: the address is the one the computer printed, and a redirect and a web socket of its page to
/// `localhost` are the computer's too, as they are in a browser there. This PC has a server on the same port, which
/// hears nothing.
#[test]
fn a_dev_server_works_at_its_own_address_with_its_redirect_and_its_web_socket() {
    let (here, host) = (Site::start("secret"), Site::start("host"));
    let w = walls(vec![(here.plain, host.plain)]);
    let mut p = Panels::new();
    let own = format!("localhost:{}", here.plain);
    let r = remote(Computer::new("studio", "key"), &w);
    let first = format!("http://{own}/to?http://{own}/blank");
    p.host.open_remote("t", &r, &first, AT, true);
    p.is_at("t", &format!("http://{own}/blank"));
    p.say(
        "t",
        &format!(
            "new WebSocket('ws://{own}/hit/reload').onmessage = e => {{ window.said = e.data; }}; 1"
        ),
    );
    assert!(
        p.turn(SOON, |p| p.say("t", "window.said") == "\"host\""),
        "the web socket answers"
    );
    assert!(host.seen.hit("reload"));
    assert_eq!(here.seen.accepts.load(Ordering::SeqCst), 0);
    p.end();
}

/// How Flare knows that the browsers of a removed computer have ended (`remote_browser`): while one runs, its folder
/// gets no other name.
#[test]
fn a_folder_gets_another_name_only_once_its_browser_ended() {
    let site = Site::start("host");
    let w = walls(vec![(site.plain, site.plain)]);
    let mut p = Panels::new();
    let c = Computer::new("studio", "key");
    let at = format!("http://localhost:{}/blank", site.plain);
    p.host.open_remote("t", &remote(c, &w), &at, AT, true);
    p.is_at("t", &at);
    let folder = c.folder(&p.dir.join("WebView2"), Side::Host);
    let going = flare_web::remote::waste(&folder);
    assert!(folder.is_dir());
    assert!(std::fs::rename(&folder, &going).is_err(), "it runs");
    p.host.close("t");
    let named = p.turn(Duration::from_secs(60), |_| {
        std::fs::rename(&folder, &going).is_ok()
    });
    assert!(named && !folder.exists());
    // The computer is added again at once: Flare may still keep that browser (rule 1788), and it works in a new folder.
    std::fs::remove_dir_all(&going).unwrap();
    p.host.open_remote("t", &remote(c, &w), &at, AT, true);
    p.is_at("t", &at);
    assert!(folder.is_dir());
    p.end();
}
