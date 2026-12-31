//! Interaction tests through the real window (Task 31): one `Harness<AppWindow>` plus an `AppCtl`
//! over fakes per test (no real shell, no OS window), driven the way the winit filter drives it:
//! pointer events go through Slint, keys go through `AppCtl::on_key` first and reach a Slint
//! control only when it answers `Slint`. Pointer positions come from the sidebar's own geometry
//! (`e2e_probes::vertical`, the numbers the e2e scenarios check against painted pixels), never from magic numbers.
//! The test names carry the e2e scenario of `docs/parity.md` they port.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flare_agent::kinds::AgentKind;
use flare_settings::kv::PrefStore;
use flare_settings::new_tab::{set_hide_open_folders, set_new_tab_folder, set_recent_shown};
use flare_settings::recent_roots::{forget_root, pinned_roots, recent_roots, remember_root};
use flare_settings::sidebar::{SidebarMode, set_sidebar_mode_stored, sidebar_mode};
use flare_settings::tab_switch::{TabSwitch, set_tab_switch};
use flare_tabs::restore::{NoSessions, SavedTab, SavedTabs, tabs_json};
use flare_tabs::tabs_store::TabsStore;
use flare_term::fake::{FakeShells, FakeSpawner};
use flare_term::keys::KeyEvent;
use flare_win::single_instance::Handoff;
use flare_win::window_state::WindowStateStore;
use slint::platform::{Key, PointerEventButton};
use slint::{Image, Model, Rgba8Pixel, SharedPixelBuffer};

use crate::appctl::{AppCtl, Deps, KeyOutcome, Post, UiMsg};
use crate::e2e_probes::vertical::{card_rect, card_tops, new_tab_rect};
use crate::startup::{ask_view, tab_ask};
use crate::tab_host::TabHost;
use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{AppWindow, TabRow};

type Queue = Arc<Mutex<VecDeque<UiMsg>>>;

/// `Theme.ground`, `Theme.secondary` (the sidebar and the title row beside it), the test grid image and the loading
/// ring's ink.
const GROUND: [u8; 4] = [23, 23, 23, 255];
const SIDE: [u8; 4] = [13, 13, 13, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const RING: [u8; 4] = [0xfe, 0x8f, 0x34, 255];

const BAR_H: f32 = 36.0;
#[cfg(windows)]
const HOME: &str = "C:\\home";
/// A POSIX home on macOS, so the folder rows read it as `~` (`flare_tabs::sidebar_rows::folder_line`).
/// A Mac home lives under `/Users`: `/home` is the `auto_home` automount point, which a restore refuses.
#[cfg(not(windows))]
const HOME: &str = "/Users/me";

#[derive(Default)]
struct Log {
    raised: usize,
    quit: usize,
    hidden: usize,
    close_clicks: u32,
    minimize_clicks: u32,
    maximize_clicks: u32,
    sources: Vec<Option<String>>,
}

#[derive(Default)]
struct Opts {
    scale: Option<f32>,
    saved: Vec<(String, Option<AgentKind>)>,
    active: usize,
    real_fs: bool,
}

impl Opts {
    fn saved(mut self, names: &[&str]) -> Self {
        self.saved = names.iter().map(|n| ((*n).to_string(), None)).collect();
        self
    }
    fn scale(mut self, s: f32) -> Self {
        self.scale = Some(s);
        self
    }
}

struct Fx {
    h: Harness<AppWindow>,
    ctl: Rc<RefCell<AppCtl>>,
    q: Queue,
    sp: Arc<FakeSpawner>,
    dir: tempfile::TempDir,
    clock: Rc<Cell<u64>>,
    log: Rc<RefCell<Log>>,
    prefs: PrefStore,
    scale: f32,
    css: (u32, u32),
}

fn grid_image() -> Image {
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(8, 8);
    for p in buf.make_mut_slice() {
        *p = Rgba8Pixel {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
    }
    Image::from_rgba8(buf)
}

fn names(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("C:\\w\\proj{i:02}")).collect()
}

impl Fx {
    fn new(opts: Opts) -> Fx {
        Self::with_prefs(opts, |_| {})
    }

    fn with_prefs(opts: Opts, prep: impl FnOnce(&PrefStore)) -> Fx {
        let scale = opts.scale.unwrap_or(1.0);
        let css = (1000, 640);
        let dir = tempfile::tempdir().unwrap();
        if !opts.saved.is_empty() {
            let saved = SavedTabs {
                tabs: opts
                    .saved
                    .iter()
                    .map(|(cwd, agent)| SavedTab {
                        chat: false,
                        name: None,
                        accounts: Vec::new(),
                        cwd: cwd.clone(),
                        agent: *agent,
                        remote: None,
                        session: None,
                    })
                    .collect(),
                active: opts.active,
                hidden: Vec::new(),
            };
            std::fs::write(dir.path().join("tabs.json"), tabs_json(&saved)).unwrap(); // sync-ok: test code only, never the app
        }
        let prefs = PrefStore::memory();
        // Nothing is stored for the sidebar: it is open at 220 px, as a fresh profile has it.
        prep(&prefs);
        let q: Queue = Arc::default();
        let post: Post = {
            let q = q.clone();
            Arc::new(move |m| q.lock().unwrap().push_back(m))
        };
        let sp = FakeSpawner::new();
        let waker: Arc<dyn Fn() + Send + Sync> = {
            let post = post.clone();
            Arc::new(move || post(UiMsg::HostWake))
        };
        let host = TabHost::new(sp.clone(), FakeShells::new(), prefs.clone(), waker, None);
        let clock = Rc::new(Cell::new(0u64));
        let log: Rc<RefCell<Log>> = Rc::default();
        let is_dir: Arc<dyn Fn(&str) -> bool + Send + Sync> = if opts.real_fs {
            Arc::new(|p| Path::new(p).is_dir())
        } else {
            Arc::new(|p| !p.contains("gone"))
        };
        let deps = Deps {
            prefs: prefs.clone(),
            tabs_store: Arc::new(TabsStore::new(
                dir.path().join("tabs.json"),
                Duration::from_millis(30),
            )),
            window_store: Arc::new(WindowStateStore::new(
                dir.path().join("window.json"),
                Duration::from_millis(30),
            )),
            host,
            lookup: Arc::new(NoSessions),
            is_dir,
            home: HOME.to_string(),
            clock: {
                let c = clock.clone();
                Rc::new(move || c.get())
            },
            post,
            clipboard: Rc::new(|_| {}),
            open_url: Rc::new(|_| {}),
            set_grid_source: {
                let log = log.clone();
                Rc::new(move |h| {
                    log.borrow_mut().sources.push(h.map(|h| h.id().to_string()));
                })
            },
            raise: {
                let log = log.clone();
                Rc::new(move || log.borrow_mut().raised += 1)
            },
            quit: {
                let log = log.clone();
                Rc::new(move || log.borrow_mut().quit += 1)
            },
            hide: {
                let log = log.clone();
                Rc::new(move || log.borrow_mut().hidden += 1)
            },
            starter_folders: Rc::new(|_| {}),
            launch_folders: Vec::new(),
            e2e: true,
            term: crate::appctl::TermPorts::inert(),
        };
        let h = Harness::new(scale, css.0, css.1, || AppWindow::new().unwrap());
        h.comp.set_grid_image(grid_image());
        let ctl = AppCtl::new(&h.comp, deps);
        // Pinned: the runner's Windows "show animations" switch must not decide the clock or the marks (the help panel and chrome motion still read the OS).
        ctl.borrow_mut().set_animations_source(Rc::new(|| true));
        // The window glue (Task 30b) in miniature: the grid size reaches the controller, cells
        // are 8 x 16 device pixels, and the three window buttons are counted.
        {
            let weak = Rc::downgrade(&ctl);
            h.comp.on_grid_resized(move |w, hgt, _scale| {
                if let Some(rc) = weak.upgrade()
                    && let Ok(mut c) = rc.try_borrow_mut()
                {
                    c.on_grid_dims((w / 8).max(2) as usize, (hgt / 16).max(1) as usize);
                }
            });
            let l = log.clone();
            h.comp
                .on_close_clicked(move || l.borrow_mut().close_clicks += 1);
            let l = log.clone();
            h.comp
                .on_minimize_clicked(move || l.borrow_mut().minimize_clicks += 1);
            let l = log.clone();
            h.comp
                .on_maximize_clicked(move || l.borrow_mut().maximize_clicks += 1);
        }
        h.advance(0);
        ctl.borrow_mut().refresh();
        Fx {
            h,
            ctl,
            q,
            sp,
            dir,
            clock,
            log,
            prefs,
            scale,
            css,
        }
    }

    // ---- plumbing -------------------------------------------------------------------------

    fn pump(&self) {
        loop {
            let m = self.q.lock().unwrap().pop_front();
            let Some(m) = m else { break };
            self.ctl.borrow_mut().on_msg(m);
        }
        self.h.advance(0);
    }

    fn pump_until(&self, what: &str, mut cond: impl FnMut(&Fx) -> bool) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(5) {
            self.pump();
            if cond(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for {what}");
    }

    fn restore(&self) {
        AppCtl::start_restore(&self.ctl);
        self.pump_until("the restore", |f| f.ctl.borrow().model().restore_done());
        self.h.advance(0);
        self.ctl.borrow_mut().refresh();
        self.h.advance(0);
    }

    /// The window clock and the Slint animation clock move together; the controller ticks.
    fn step(&self, ms: u64) {
        self.clock.set(self.clock.get() + ms);
        self.h.advance(ms);
        self.ctl.borrow_mut().tick();
        self.pump();
    }

    fn rows(&self) -> usize {
        self.h.comp.get_tab_rows().row_count()
    }

    fn row(&self, i: usize) -> TabRow {
        self.h.comp.get_tab_rows().row_data(i).unwrap()
    }

    fn all_rows(&self) -> Vec<TabRow> {
        (0..self.rows()).map(|i| self.row(i)).collect()
    }

    fn cwds(&self) -> Vec<String> {
        self.ctl
            .borrow()
            .model()
            .state
            .tabs
            .iter()
            .map(|t| t.cwd.clone())
            .collect()
    }

    fn front_cwd(&self) -> String {
        self.ctl.borrow().model().active().unwrap().cwd.clone()
    }

    fn key(&self, ev: KeyEvent) -> KeyOutcome {
        self.ctl.borrow_mut().on_key(&ev)
    }

    fn key_up(&self, ev: KeyEvent) {
        self.ctl.borrow_mut().on_key_up(&ev);
    }

    /// A key the app does not take: the focused Slint control gets it (the filter's `Slint`).
    fn type_text(&self, text: &str) {
        assert!(
            self.h.comp.get_chrome_has_focus(),
            "a Slint control should hold the keys"
        );
        self.h.key_text(text);
        self.h.advance(0);
    }

    fn made_with(&self, cwd: &str) -> Vec<Arc<flare_term::fake::FakeState>> {
        self.sp
            .made()
            .into_iter()
            .filter(|m| m.spec().cwd == cwd)
            .collect()
    }

    fn wait_made(&self, cwd: &str) {
        self.pump_until("a spawn", |f| !f.made_with(cwd).is_empty());
    }

    /// No key reached any shell. The emulator's own answers to a program's queries (the cursor
    /// report and the device attributes a starting shell asks for) are not keys and are ignored.
    fn nothing_was_typed(&self) -> bool {
        self.sp.made().iter().all(|m| {
            let mut w = String::from_utf8_lossy(&m.written()).into_owned();
            for reply in ["\x1b[1;1R", "\x1b[?1;2c"] {
                w = w.replace(reply, "");
            }
            w.is_empty()
        })
    }

    /// Opens a tab the way a user does, with Ctrl+T, in the user's folder.
    fn ctrl_t(&self) {
        assert_eq!(self.key(ctrl("t", "KeyT")), KeyOutcome::Consumed);
        self.h.advance(0);
    }

    /// Opens a folder tab through the + menu's recent list (a real click path) when `path` is
    /// among the recents, else through a hand-off.
    fn open_via_handoff(&self, rel: &str) {
        self.ctl.borrow_mut().handoff(Handoff {
            cwd: self.dir.path().to_string_lossy().into_owned(),
            args: vec!["flare.exe".to_string(), rel.to_string()],
        });
    }

    // ---- layout, from the rendered window ---------------------------------------------------

    fn hair_phys(&self) -> u32 {
        self.scale.floor().max(1.0) as u32
    }

    fn park_pointer(&self) {
        self.h
            .move_to(self.css.0 as f32 - 5.0, self.css.1 as f32 - 5.0);
        self.h.advance(0);
    }

    /// The card of tab `i` in the sidebar, in css px (x, y, w, h).
    fn card(&self, i: usize) -> (f32, f32, f32, f32) {
        let k = self.h.comp.get_scale();
        card_rect(
            card_tops(&self.all_rows(), k)[i],
            self.h.comp.get_sidebar_width(),
        )
    }

    /// The css centre of tab `i`: the middle of its card.
    fn tab_center(&self, i: usize) -> (f32, f32) {
        let (x, y, w, h) = self.card(i);
        (x + w / 2.0, y + h / 2.0)
    }

    /// The css centre of the sidebar's New tab button, without its arrow (the last 40 px).
    fn plus_center(&self) -> (f32, f32) {
        let (x, y, w, h) = new_tab_rect(self.h.comp.get_sidebar_width(), self.css.1 as f32);
        (x + (w - 40.0) / 2.0, y + h / 2.0)
    }

    /// The css centre of the arrow beside New tab, which opens the folder menu.
    fn arrow_center(&self) -> (f32, f32) {
        let (x, y, w, h) = new_tab_rect(self.h.comp.get_sidebar_width(), self.css.1 as f32);
        (x + w - 20.0, y + h / 2.0)
    }

    fn start_new_center(&self, places: usize) -> (f32, f32) {
        let s = self.scale;
        let body = self.css.1 as f32 - BAR_H;
        let nav = if places > 0 {
            112.0 + 38.0 * places as f32
        } else {
            93.0
        };
        let block = 45.0 + 83.0 + 40.0 + nav;
        let top = ((body - 36.0 - block) / 2.0 * s).round() / s;
        (self.css.0 as f32 / 2.0, BAR_H + top + 168.0 + 18.0)
    }

    fn start_place_center(&self, places: usize, i: usize) -> (f32, f32) {
        let (x, y) = self.start_new_center(places);
        let top = y - 18.0;
        let place = ((57.0 + 38.0 * i as f32) * self.scale).round() / self.scale;
        (x, top + place + 18.0)
    }

    /// The window button `n` counted from the right (0 close, 1 maximise, 2 minimise, 3 settings).
    fn button_center(&self, n: u32) -> (f32, f32) {
        (self.css.0 as f32 - 22.0 - 36.0 * n as f32, BAR_H / 2.0)
    }
}

fn ctrl(key: &str, code: &str) -> KeyEvent {
    KeyEvent::new(key, code).ctrl()
}

fn is_ground(p: [u8; 4]) -> bool {
    Frame::near(p, GROUND, 2)
}

// ---------------------------------------------------------------------------------------------

#[test]
fn new_terminal_from_the_start_screen_opens_one_tab_in_the_home_folder() {
    let f = Fx::new(Opts::default());
    f.restore();
    assert_eq!(
        f.h.comp.get_front_kind(),
        2,
        "no tabs.json: the start screen"
    );
    f.h.advance(500);
    let (x, y) = f.start_new_center(0);
    f.h.click(x, y);
    f.pump_until("the tab", |f| f.rows() == 1);
    assert_eq!(f.cwds(), [HOME]);
    f.wait_made(HOME);
    // The tooltip: a second of rest, then the full path.
    let (tx, ty) = f.tab_center(0);
    f.h.move_to(tx, ty);
    f.h.advance(0);
    f.clock.set(1001);
    f.ctl.borrow_mut().tick();
    assert!(f.h.comp.get_tip_visible());
    assert_eq!(f.h.comp.get_tip_text().as_str(), HOME);
    // Ctrl+T opens a second.
    f.ctrl_t();
    f.pump_until("the second tab", |f| f.rows() == 2);
    assert!(f.nothing_was_typed(), "no tab chord reached the pty");
}

#[test]
fn the_start_screen_footer_says_version_in_words() {
    // Visual review (Task 33): the footer read "v0.1.0". PT and the plan: "Version 0.1.0".
    let f = Fx::new(Opts::default());
    f.restore();
    assert_eq!(f.h.comp.get_front_kind(), 2);
    assert_eq!(
        f.h.comp.get_version_text().as_str(),
        format!("Version {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn ctrl_tab_in_order_and_most_recent() {
    // Stored `order`: the next tab, wrapping.
    let f = Fx::with_prefs(Opts::default().saved(&["C:\\a", "C:\\b", "C:\\c"]), |p| {
        set_tab_switch(p, TabSwitch::Order)
    });
    f.restore();
    assert_eq!(f.front_cwd(), "C:\\a");
    f.key(KeyEvent::new("Tab", "Tab").ctrl());
    assert_eq!(f.front_cwd(), "C:\\b");
    f.key(KeyEvent::new("Tab", "Tab").ctrl());
    f.key(KeyEvent::new("Tab", "Tab").ctrl());
    assert_eq!(f.front_cwd(), "C:\\a", "the walk wraps");

    // Stored `recent`: A, B, C used; Ctrl+Tab goes to the previous-used; held, further back.
    let g = Fx::with_prefs(Opts::default().saved(&["C:\\a", "C:\\b", "C:\\c"]), |p| {
        set_tab_switch(p, TabSwitch::Recent)
    });
    g.restore();
    for i in 0..3 {
        let (x, y) = g.tab_center(i);
        g.h.click(x, y);
        g.h.advance(0);
    }
    assert_eq!(g.front_cwd(), "C:\\c");
    g.key(KeyEvent::new("Tab", "Tab").ctrl());
    assert_eq!(g.front_cwd(), "C:\\b", "the previous-used");
    g.key(KeyEvent::new("Tab", "Tab").ctrl());
    assert_eq!(g.front_cwd(), "C:\\a", "held: further back");
    g.key_up(KeyEvent::new("Control", "ControlLeft").released());
    g.key(KeyEvent::new("Tab", "Tab").ctrl());
    assert_eq!(
        g.front_cwd(),
        "C:\\c",
        "the committed walk made A the latest, so the one before it is C"
    );
    g.key_up(KeyEvent::new("Control", "ControlLeft").released());
    // Ctrl+W closes the front.
    assert_eq!(g.key(ctrl("w", "KeyW")), KeyOutcome::Consumed);
    assert_eq!(g.cwds(), ["C:\\a", "C:\\b"]);
    assert!(g.nothing_was_typed());
}

#[test]
fn the_cog_and_ctrl_comma_toggle_settings() {
    let f = Fx::new(Opts::default().saved(&["C:\\a", "C:\\b"]));
    f.restore();
    let (cx, cy) = f.button_center(3);
    f.h.click(cx, cy);
    f.h.advance(0);
    assert_eq!(f.h.comp.get_front_kind(), 1, "the Settings page");
    assert_eq!(f.rows(), 3);
    assert!(f.all_rows().iter().any(|r| r.settings && r.active));
    f.h.click(cx, cy);
    f.h.advance(0);
    assert_eq!(f.h.comp.get_front_kind(), 0);
    assert_eq!(f.rows(), 2);
    assert_eq!(f.front_cwd(), "C:\\a", "the previous tab is back in front");
    // Ctrl+, does the same.
    assert_eq!(f.key(ctrl(",", "Comma")), KeyOutcome::Consumed);
    assert_eq!(f.h.comp.get_front_kind(), 1);
    assert_eq!(f.key(ctrl(",", "Comma")), KeyOutcome::Consumed);
    assert_eq!(f.h.comp.get_front_kind(), 0);
    assert_eq!(f.rows(), 2);
}

#[test]
fn the_cog_has_a_tip_with_its_key_and_it_stays_inside_the_window() {
    let f = Fx::new(Opts::default().saved(&["C:\\a"]));
    f.restore();
    let (cx, cy) = f.button_center(3);
    f.h.move_to(cx, cy);
    f.h.advance(0);
    f.clock.set(f.clock.get() + 1_001);
    f.ctl.borrow_mut().tick();
    assert!(f.h.comp.get_tip_visible(), "hovering the cog shows its tip");
    assert_eq!(f.h.comp.get_tip_text().as_str(), "Settings (Ctrl+,)");
    assert!(
        f.h.comp.get_tip_x() + f.h.comp.get_tip_w() <= 1000.0,
        "the tip stays inside the window"
    );
    // Rule 1591: held in by the edge or not, the arrow points at the cog.
    let point = f.h.comp.get_tip_x() + f.h.comp.get_tip_arrow();
    assert!((point - cx).abs() <= 0.5, "{point} for {cx}");
}

#[test]
fn closing_the_last_tab_lands_on_the_start_screen() {
    let f = Fx::with_prefs(Opts::default().saved(&["C:\\p1"]), |p| {
        remember_root(p, "C:\\p1");
        remember_root(p, "C:\\p2");
    });
    f.restore();
    assert_eq!(f.rows(), 1);
    let (x, y) = f.tab_center(0);
    f.h.middle_click(x, y);
    f.h.advance(500);
    assert_eq!(f.rows(), 0);
    assert_eq!(f.h.comp.get_front_kind(), 2, "the start screen");
    assert_eq!(f.log.borrow().quit, 0, "the window stays");
    assert_eq!(f.h.comp.get_places().row_count(), 2);
    let want = slint::Model::row_data(&f.h.comp.get_places(), 0)
        .unwrap()
        .path
        .to_string();
    let (px, py) = f.start_place_center(2, 0);
    f.h.click(px, py);
    f.pump_until("the tab", |f| f.rows() == 1);
    assert_eq!(f.cwds(), std::slice::from_ref(&want));
    f.wait_made(&want);
    assert_eq!(f.log.borrow().quit, 0);
}

/// Rule 1470 (review of #370): the real start screen lists "Recent folders shown" places, and follows the setting
/// while it is in front: 5 by default, then 30, then 12.
#[test]
fn the_start_screen_lists_the_recent_folders_shown_count() {
    let f = Fx::with_prefs(Opts::default().saved(&["C:\\p1"]), |p| {
        for n in names(36).iter().rev() {
            remember_root(p, n);
        }
    });
    f.restore();
    let (x, y) = f.tab_center(0);
    f.h.middle_click(x, y);
    f.h.advance(500);
    assert_eq!(f.h.comp.get_front_kind(), 2, "the start screen");
    assert_eq!(f.h.comp.get_places().row_count(), 5, "the default count");
    set_recent_shown(&f.prefs, 30);
    f.pump();
    assert_eq!(f.h.comp.get_places().row_count(), 30, "the count at 30");
    set_recent_shown(&f.prefs, 12);
    f.pump();
    assert_eq!(f.h.comp.get_places().row_count(), 12, "the count at 12");
}

#[test]
fn dragging_the_first_tab_moves_it_and_not_the_window() {
    let f = Fx::new(Opts::default().saved(&["C:\\a", "C:\\b", "C:\\c"]));
    f.restore();
    assert_eq!(f.cwds(), ["C:\\a", "C:\\b", "C:\\c"]);
    let (x, y) = f.tab_center(0);
    f.h.move_to(x, y);
    f.h.press(x, y, PointerEventButton::Left);
    // The press reached the card (not a window drag): moving carries the tab.
    for i in 1..=6 {
        f.h.move_to(x, y + 10.0 * i as f32);
        f.h.advance(0);
        if i == 3 {
            assert!(f.h.comp.get_carrying(), "the first tab is carried");
        }
    }
    f.h.release(x, y + 60.0, PointerEventButton::Left);
    f.h.advance(0);
    assert!(!f.h.comp.get_carrying());
    assert_eq!(f.cwds(), ["C:\\b", "C:\\a", "C:\\c"], "one card down");
}

/// CSS `cubic-bezier(0.16, 1, 0.3, 1)` at time fraction `t`, solved apart from the app's own code.
fn css_ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    let at = |a: f64, b: f64, s: f64| {
        3.0 * a * (1.0 - s).powi(2) * s + 3.0 * b * (1.0 - s) * s * s + s.powi(3)
    };
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..60 {
        let mid = (lo + hi) / 2.0;
        if at(0.16, 0.3, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    at(1.0, 1.0, (lo + hi) / 2.0)
}

/// The pin/unpin slide starts at its first frame, as a CSS transition does, not at the key: time
/// that passes between the key and the first frame is not skipped (audit V3, the first frame jumped
/// well into the curve). `sliding` is true at once, and the slide follows the declared curve.
#[test]
fn the_sidebar_slide_starts_at_its_first_frame_and_follows_the_curve() {
    for scale in [1.0, 1.5, 2.25, 3.0] {
        let f = Fx::new(
            Opts::default()
                .scale(scale)
                .saved(&["C:\\w\\api", "C:\\w\\web"]),
        );
        f.restore();
        for _ in 0..30 {
            f.step(16);
        }
        let from = f64::from(f.h.comp.get_sidebar_slot_visual());
        assert!(from > 200.0, "scale {scale}: pinned open ({from})");
        f.key(KeyEvent::new("B", "KeyB").ctrl().shift());
        assert!(
            f.h.comp.get_sidebar_sliding() && f.h.comp.get_sidebar_collapsed(),
            "scale {scale}: sliding and collapsed at once"
        );
        // 30 ms go by before the first frame comes.
        f.clock.set(f.clock.get() + 30);
        f.h.advance(30);
        let first = f64::from(f.h.comp.get_sidebar_slot_visual());
        assert!(
            (first - from).abs() < 0.5,
            "scale {scale}: the first frame still shows the open slot ({first} of {from})"
        );
        f.step(120);
        let mid = f64::from(f.h.comp.get_sidebar_slot_visual());
        let want = from * (1.0 - css_ease(120.0 / 240.0));
        assert!(
            (mid - want).abs() < 0.5,
            "scale {scale}: 120 ms into the slide the slot is {mid}, the curve says {want}"
        );
        assert!(
            f.h.comp.get_sidebar_sliding(),
            "scale {scale}: still sliding"
        );
        f.step(120);
        let end = f64::from(f.h.comp.get_sidebar_slot_visual());
        assert!(end.abs() < 0.5, "scale {scale}: arrived ({end})");
    }
}

/// Pinning from collapsed: the terminal keeps its width through the slide, read at once after the key
/// (the e2e verticalTabs "the terminal keeps its width while they do").
#[test]
fn pinning_holds_the_terminals_width_from_the_key_on() {
    let f = Fx::new(Opts::default().saved(&["C:\\w\\api", "C:\\w\\web"]));
    f.restore();
    f.key(KeyEvent::new("B", "KeyB").ctrl().shift());
    for _ in 0..30 {
        f.step(16);
    }
    f.park_pointer();
    let _ = f.h.render();
    let before = f.h.comp.get_grid_phys_width();
    assert!(f.h.comp.get_sidebar_collapsed());
    f.key(KeyEvent::new("B", "KeyB").ctrl().shift());
    assert!(f.h.comp.get_sidebar_sliding());
    assert_eq!(f.h.comp.get_grid_phys_width(), before, "at once");
    for i in 0..15 {
        f.step(16);
        let _ = f.h.render();
        assert_eq!(f.h.comp.get_grid_phys_width(), before, "frame {i}");
    }
}

/// With reduced motion the slot takes its new width at once, with no slide.
#[test]
fn the_sidebar_jumps_with_reduced_motion() {
    let f = Fx::new(Opts::default().saved(&["C:\\w\\api", "C:\\w\\web"]));
    f.restore();
    slint::ComponentHandle::global::<crate::Motion>(&f.h.comp).set_reduced(true);
    for _ in 0..30 {
        f.step(16);
    }
    f.key(KeyEvent::new("B", "KeyB").ctrl().shift());
    f.h.advance(0);
    assert!(f.h.comp.get_sidebar_slot_visual().abs() < 0.5, "no slide");
    f.key(KeyEvent::new("B", "KeyB").ctrl().shift());
    f.h.advance(0);
    assert!(
        f.h.comp.get_sidebar_slot_visual() > 200.0,
        "and back at once"
    );
}

#[cfg(windows)]
#[test]
fn vertical_tabs_show_a_sidebar_with_folders_find_and_a_collapse_key() {
    let f = Fx::new(Opts::default().saved(&[
        "C:\\home\\mine",
        "C:\\w\\api",
        "C:\\w\\web",
        "C:\\w\\docs",
        "C:\\w\\site",
        "C:\\w\\tools",
    ]));
    f.restore();
    assert_eq!(f.rows(), 6, "a six-row sidebar");
    assert!(f.row(0).folder.as_str() == "~", "the home folder reads ~");
    // No tab is in the title row: between the mark and the buttons it is bare.
    f.park_pointer();
    let fr = f.h.render();
    assert!(
        fr.count_where(
            f.h.phys(300.0),
            0,
            f.h.phys(800.0),
            f.h.phys(30.0),
            |p| !is_ground(p) && !Frame::near(p, SIDE, 2)
        ) == 0,
        "no tab is drawn in the title row"
    );

    // Find: Ctrl+Shift+K focuses the box; typing filters; Enter fronts the first kept.
    assert_eq!(
        f.key(KeyEvent::new("K", "KeyK").ctrl().shift()),
        KeyOutcome::Consumed
    );
    f.h.advance(0);
    assert!(f.h.comp.get_chrome_has_focus(), "the find box has the keys");
    f.type_text("web");
    let kept: Vec<String> = f
        .all_rows()
        .iter()
        .filter(|r| r.kept)
        .map(|r| r.label.to_string())
        .collect();
    assert_eq!(kept, ["web"]);
    f.type_text("\n");
    assert_eq!(f.front_cwd(), "C:\\w\\web");
    // Whatever Enter left in the box, Escape empties it (Enter itself clearing is tested apart).
    f.key(KeyEvent::new("K", "KeyK").ctrl().shift());
    f.type_text("\u{1b}");
    // Escape clears.
    f.key(KeyEvent::new("K", "KeyK").ctrl().shift());
    f.type_text("doc");
    assert_eq!(f.all_rows().iter().filter(|r| r.kept).count(), 1);
    f.type_text("\u{1b}");
    assert!(f.h.comp.get_sidebar_find().is_empty());
    assert!(f.all_rows().iter().all(|r| r.kept));

    // The sidebar takes room until it is collapsed; Ctrl+Shift+B collapses, Ctrl+S too.
    f.h.comp.invoke_focus_terminal();
    f.h.advance(400);
    f.park_pointer();
    let open = f.h.render();
    assert!(
        !Frame::near(open.px(f.h.phys(5.0), f.h.phys(300.0)), RED, 2),
        "the sidebar covers the left edge"
    );
    assert_eq!(sidebar_mode(&f.prefs), SidebarMode::Open);
    assert_eq!(
        f.key(KeyEvent::new("B", "KeyB").ctrl().shift()),
        KeyOutcome::Consumed
    );
    for _ in 0..30 {
        f.step(16);
    }
    f.park_pointer();
    let shut = f.h.render();
    assert_eq!(sidebar_mode(&f.prefs), SidebarMode::Collapsed);
    assert!(
        Frame::near(shut.px(f.h.phys(5.0), f.h.phys(300.0)), RED, 2),
        "a collapsed sidebar takes no room"
    );
    assert_eq!(f.key(ctrl("s", "KeyS")), KeyOutcome::Consumed);
    assert_eq!(
        sidebar_mode(&f.prefs),
        SidebarMode::Open,
        "Ctrl+S toggles with agent keys on"
    );
    assert_eq!(f.key(ctrl("s", "KeyS")), KeyOutcome::Consumed);
    for _ in 0..30 {
        f.step(16);
    }
    // Hover at the left edge for 60 ms reveals; leaving hides after 100 ms.
    let t = f.clock.get();
    f.ctl.borrow_mut().on_cursor(3.0, 300.0);
    f.clock.set(t + 30);
    f.ctl.borrow_mut().tick();
    assert!(!f.h.comp.get_sidebar_revealed(), "30 ms is too early");
    f.clock.set(t + 70);
    f.ctl.borrow_mut().tick();
    assert!(f.h.comp.get_sidebar_revealed(), "60 ms reveals");
    let t2 = f.clock.get();
    f.ctl.borrow_mut().on_cursor(600.0, 300.0);
    f.clock.set(t2 + 60);
    f.ctl.borrow_mut().tick();
    assert!(f.h.comp.get_sidebar_revealed(), "100 ms of grace");
    f.clock.set(t2 + 120);
    f.ctl.borrow_mut().tick();
    assert!(!f.h.comp.get_sidebar_revealed(), "gone after 100 ms");
}

#[cfg(not(windows))]
#[test]
fn vertical_tabs_show_a_sidebar_with_folders_find_and_a_collapse_key_posix() {
    let f = Fx::new(Opts::default().saved(&[
        "/Users/me/mine",
        "/w/api",
        "/w/web",
        "/w/docs",
        "/w/site",
        "/w/tools",
    ]));
    f.restore();
    assert_eq!(f.rows(), 6, "a six-row sidebar");
    assert!(f.row(0).folder.as_str() == "~", "the home folder reads ~");
    // No tab is in the title row: between the mark and the buttons it is bare.
    f.park_pointer();
    let fr = f.h.render();
    assert!(
        fr.count_where(
            f.h.phys(300.0),
            0,
            f.h.phys(800.0),
            f.h.phys(30.0),
            |p| !is_ground(p) && !Frame::near(p, SIDE, 2)
        ) == 0,
        "no tab is drawn in the title row"
    );

    // Find: Ctrl+Shift+K focuses the box; typing filters; Enter fronts the first kept.
    assert_eq!(
        f.key(KeyEvent::new("K", "KeyK").ctrl().shift()),
        KeyOutcome::Consumed
    );
    f.h.advance(0);
    assert!(f.h.comp.get_chrome_has_focus(), "the find box has the keys");
    f.type_text("web");
    let kept: Vec<String> = f
        .all_rows()
        .iter()
        .filter(|r| r.kept)
        .map(|r| r.label.to_string())
        .collect();
    assert_eq!(kept, ["web"]);
    f.type_text("\n");
    assert_eq!(f.front_cwd(), "/w/web");
    // Whatever Enter left in the box, Escape empties it (Enter itself clearing is tested apart).
    f.key(KeyEvent::new("K", "KeyK").ctrl().shift());
    f.type_text("\u{1b}");
    // Escape clears.
    f.key(KeyEvent::new("K", "KeyK").ctrl().shift());
    f.type_text("doc");
    assert_eq!(f.all_rows().iter().filter(|r| r.kept).count(), 1);
    f.type_text("\u{1b}");
    assert!(f.h.comp.get_sidebar_find().is_empty());
    assert!(f.all_rows().iter().all(|r| r.kept));

    // The sidebar takes room until it is collapsed; Ctrl+Shift+B collapses, Ctrl+S too.
    f.h.comp.invoke_focus_terminal();
    f.h.advance(400);
    f.park_pointer();
    let open = f.h.render();
    assert!(
        !Frame::near(open.px(f.h.phys(5.0), f.h.phys(300.0)), RED, 2),
        "the sidebar covers the left edge"
    );
    assert_eq!(sidebar_mode(&f.prefs), SidebarMode::Open);
    assert_eq!(
        f.key(KeyEvent::new("B", "KeyB").ctrl().shift()),
        KeyOutcome::Consumed
    );
    for _ in 0..30 {
        f.step(16);
    }
    f.park_pointer();
    let shut = f.h.render();
    assert_eq!(sidebar_mode(&f.prefs), SidebarMode::Collapsed);
    assert!(
        Frame::near(shut.px(f.h.phys(5.0), f.h.phys(300.0)), RED, 2),
        "a collapsed sidebar takes no room"
    );
    assert_eq!(f.key(ctrl("s", "KeyS")), KeyOutcome::Consumed);
    assert_eq!(
        sidebar_mode(&f.prefs),
        SidebarMode::Open,
        "Ctrl+S toggles with agent keys on"
    );
    assert_eq!(f.key(ctrl("s", "KeyS")), KeyOutcome::Consumed);
    for _ in 0..30 {
        f.step(16);
    }
    // Hover at the left edge for 60 ms reveals; leaving hides after 100 ms.
    let t = f.clock.get();
    f.ctl.borrow_mut().on_cursor(3.0, 300.0);
    f.clock.set(t + 30);
    f.ctl.borrow_mut().tick();
    assert!(!f.h.comp.get_sidebar_revealed(), "30 ms is too early");
    f.clock.set(t + 70);
    f.ctl.borrow_mut().tick();
    assert!(f.h.comp.get_sidebar_revealed(), "60 ms reveals");
    let t2 = f.clock.get();
    f.ctl.borrow_mut().on_cursor(600.0, 300.0);
    f.clock.set(t2 + 60);
    f.ctl.borrow_mut().tick();
    assert!(f.h.comp.get_sidebar_revealed(), "100 ms of grace");
    f.clock.set(t2 + 120);
    f.ctl.borrow_mut().tick();
    assert!(!f.h.comp.get_sidebar_revealed(), "gone after 100 ms");
}

/// Port of the verticalTabs scenario: Enter fronts the first kept row AND clears the box
/// (PT TabSidebar.tsx: `setQuery('')` before `onPick`).
#[test]
fn enter_in_the_find_box_fronts_the_first_kept_and_clears() {
    let f = Fx::new(Opts::default().saved(&["C:\\w\\api", "C:\\w\\web", "C:\\w\\docs"]));
    f.restore();
    f.key(KeyEvent::new("K", "KeyK").ctrl().shift());
    f.type_text("web");
    f.type_text("\n");
    assert_eq!(f.front_cwd(), "C:\\w\\web");
    assert!(
        f.h.comp.get_sidebar_find().is_empty(),
        "Enter clears the find box"
    );
    assert!(f.all_rows().iter().all(|r| r.kept), "every row is back");
}

/// The sidebar with one row the query "proj" hides and three it keeps, the find box with the keys.
fn finding() -> Fx {
    let f = Fx::new(Opts::default().saved(&[
        "C:\\w\\docs",
        "C:\\w\\proj-a",
        "C:\\w\\proj-b",
        "C:\\w\\proj-c",
    ]));
    f.restore();
    f.key(KeyEvent::new("K", "KeyK").ctrl().shift());
    f
}

/// The text of the Down arrow, or of Up.
fn arrow(down: bool) -> String {
    let key = if down { Key::DownArrow } else { Key::UpArrow };
    char::from(key).to_string()
}

/// The row of the sidebar the find box marks.
fn marked_row(f: &Fx) -> Option<usize> {
    let id = f.h.comp.get_side_find_mark();
    f.all_rows().iter().position(|r| r.id == id)
}

#[test]
fn down_then_enter_opens_the_second_match() {
    let f = finding();
    assert_eq!(marked_row(&f), None, "an empty box marks nothing");
    f.type_text("proj");
    assert_eq!(marked_row(&f), Some(1), "what Enter would open");
    f.type_text(&arrow(true));
    assert_eq!(marked_row(&f), Some(2));
    f.type_text("\n");
    assert_eq!(f.front_cwd(), "C:\\w\\proj-b");
    assert!(f.h.comp.get_sidebar_find().is_empty());
    assert_eq!(marked_row(&f), None, "the next find starts anew");
    // An empty box walks every row.
    f.key(KeyEvent::new("K", "KeyK").ctrl().shift());
    f.type_text(&arrow(false));
    assert_eq!(marked_row(&f), Some(3));
    f.type_text(&arrow(true));
    assert_eq!(marked_row(&f), Some(0));
    f.type_text("\u{1b}");
    assert_eq!(marked_row(&f), None, "Escape clears it");
    assert_eq!(f.front_cwd(), "C:\\w\\proj-b");
}

#[test]
fn a_new_letter_puts_the_mark_back_on_the_first() {
    let f = finding();
    f.type_text("proj");
    f.type_text(&arrow(true));
    f.type_text(&arrow(true));
    assert_eq!(marked_row(&f), Some(3));
    f.ctl.borrow_mut().refresh();
    assert_eq!(marked_row(&f), Some(3), "a refresh keeps it");
    f.type_text("-");
    assert_eq!(marked_row(&f), Some(1));
    f.type_text("\n");
    assert_eq!(f.front_cwd(), "C:\\w\\proj-a");
}

#[test]
fn up_from_the_first_wraps_to_the_last() {
    let f = finding();
    f.type_text("proj");
    f.type_text(&arrow(false));
    assert!(
        f.h.comp.get_side_old_marked(),
        "the last row looks in the old sessions"
    );
    f.type_text(&arrow(false));
    assert_eq!(marked_row(&f), Some(3));
    f.type_text(&arrow(true));
    f.type_text(&arrow(true));
    assert_eq!(marked_row(&f), Some(1), "past the hidden row");
    f.type_text(&arrow(false));
    f.type_text(&arrow(false));
    f.type_text("\n");
    assert_eq!(f.front_cwd(), "C:\\w\\proj-c");
}

#[test]
fn the_slide_holds_the_terminals_size_and_fits_once() {
    let f = Fx::new(Opts::default().saved(&["C:\\a", "C:\\b", "C:\\c"]));
    f.restore();
    let front = f.front_cwd();
    f.wait_made(&front);
    f.h.advance(300);
    f.pump();
    let fake = f.made_with(&front).remove(0);
    // Every pty resize lands on a helper thread (it first flushes the output already read), so the
    // count is read only once the helpers have gone quiet: `calm` quiet 20 ms polls in a row.
    let settled = |calm_needed: usize| {
        let mut seen = fake.resize_calls();
        let mut calm = 0;
        let t = Instant::now();
        while calm < calm_needed && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
            f.pump();
            let now = fake.resize_calls();
            calm = if now == seen { calm + 1 } else { 0 };
            seen = now;
        }
        assert!(calm >= calm_needed, "the resizes never settled");
        seen
    };
    // The shell's own start-up resizes: wait until they have settled.
    let base = settled(10);
    assert_eq!(
        f.key(KeyEvent::new("B", "KeyB").ctrl().shift()),
        KeyOutcome::Consumed
    );
    let mut elapsed = 0;
    while elapsed < 240 {
        f.step(16);
        elapsed += 16;
        assert_eq!(
            settled(3),
            base,
            "no resize during the slide ({elapsed} ms)"
        );
    }
    for _ in 0..3 {
        f.step(16);
    }
    f.step(40);
    // The fit was asked for on this step; its helper lands when it lands, so wait for it.
    let t = Instant::now();
    while fake.resize_calls() == base && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
        f.pump();
    }
    assert_eq!(settled(10), base + 1, "exactly one fit after the slide");
    f.step(100);
    assert_eq!(settled(10), base + 1);
}

#[test]
fn a_row_dragged_over_the_next_swaps_and_a_filtered_list_refuses() {
    let f = Fx::new(Opts::default().saved(&["C:\\w\\a1", "C:\\w\\a2", "C:\\w\\a3", "C:\\w\\a4"]));
    f.restore();
    let (x, y) = f.tab_center(1);
    f.h.move_to(x, y);
    f.h.press(x, y, PointerEventButton::Left);
    for i in 1..=6 {
        f.h.move_to(x, y + 10.0 * i as f32);
        f.h.advance(0);
    }
    assert!(f.h.comp.get_carrying());
    f.h.release(x, y + 60.0, PointerEventButton::Left);
    f.h.advance(0);
    assert_eq!(
        f.cwds(),
        ["C:\\w\\a1", "C:\\w\\a3", "C:\\w\\a2", "C:\\w\\a4"]
    );

    // A typed query: the list refuses the carry.
    f.key(KeyEvent::new("K", "KeyK").ctrl().shift());
    f.type_text("a");
    let before = f.cwds();
    let front = f.front_cwd();
    assert_ne!(front, before[1], "the dragged row is not in front");
    let (x, y) = f.tab_center(1);
    f.h.move_to(x, y);
    f.h.press(x, y, PointerEventButton::Left);
    for i in 1..=6 {
        f.h.move_to(x, y + 10.0 * i as f32);
        f.h.advance(0);
    }
    assert!(!f.h.comp.get_carrying(), "no carry under a query");
    f.h.release(x, y + 60.0, PointerEventButton::Left);
    f.h.advance(0);
    assert_eq!(f.cwds(), before);
    assert_eq!(f.front_cwd(), front, "a refused drag picks nothing");
    assert_eq!(f.h.comp.get_sidebar_find().as_str(), "a");
}

/// With a query typed, a click on any row that is left fronts that tab and empties the box, as Enter does for the first.
#[test]
fn a_click_on_a_found_row_fronts_it_and_clears_the_find_box() {
    let f = Fx::new(Opts::default().saved(&["C:\\w\\web1", "C:\\w\\web2", "C:\\w\\docs"]));
    f.restore();
    assert_eq!(f.front_cwd(), "C:\\w\\web1");
    f.key(KeyEvent::new("K", "KeyK").ctrl().shift());
    f.type_text("web");
    let kept = |f: &Fx| f.all_rows().iter().filter(|r| r.kept).count();
    assert_eq!(kept(&f), 2);
    f.type_text(&arrow(true));
    assert_eq!(marked_row(&f), Some(1));
    let (x, y) = f.tab_center(1);
    f.h.click(x, y);
    f.h.advance(0);
    assert_eq!(f.front_cwd(), "C:\\w\\web2");
    assert!(
        f.h.comp.get_sidebar_find().is_empty(),
        "the pick clears the find box"
    );
    assert_eq!(kept(&f), 3, "every row is back");
    f.key(KeyEvent::new("K", "KeyK").ctrl().shift());
    assert_eq!(marked_row(&f), None, "the next find starts anew");
}

#[test]
fn plus_opens_at_once_in_the_chosen_folder_and_does_not_ask_again() {
    let f = Fx::with_prefs(Opts::default().saved(&["C:\\a"]), |p| {
        set_new_tab_folder(p, "D:\\w");
        // Rule 1470: open folders are listed by default; this test holds rule 1269's hiding.
        set_hide_open_folders(p, true);
        remember_root(p, "C:\\r1");
        remember_root(p, "C:\\r2");
        remember_root(p, "C:\\r3");
    });
    f.restore();
    let (px, py) = f.plus_center();
    f.h.click(px, py);
    f.pump_until("the tab", |f| f.rows() == 2);
    assert_eq!(f.cwds(), ["C:\\a", "D:\\w"]);
    assert!(!f.h.comp.get_rfolder_open(), "the picker was never called");

    // The arrow beside it: the folder menu, "Choose a folder…" first, then the pins.
    let (ax, ay) = f.arrow_center();
    f.h.click(ax, ay);
    f.h.advance(0);
    assert!(f.h.comp.get_menu_open());
    let labels = |f: &Fx| -> Vec<String> {
        let rows = f.h.comp.get_menu_rows();
        (0..rows.row_count())
            .filter_map(|i| rows.row_data(i))
            // The folders, those of "Recent folders" too: "New worktree tab" or the two rows at the foot come after them.
            .take_while(|r| {
                r.label != crate::menus_ui::NEW_WORKTREE && r.label != crate::menus_ui::REOPEN_TAB
            })
            .filter(|r| !r.flyout)
            .map(|r| r.label.to_string())
            .collect()
    };
    let before = labels(&f);
    assert_eq!(before[0], crate::menus_ui::CHOOSE_FOLDER);
    assert!(before.len() >= 4, "recents are listed: {before:?}");
    // C:\a and D:\w have tabs, so the menu leaves them out (rule 1269).
    assert!(
        !before.iter().any(|l| l == "a" || l == "w"),
        "open folders are listed: {before:?}"
    );
    let last = before.len() - 1;
    // Pinning the last row keeps the menu open and moves that row to the top.
    let last_name = before[last].clone();
    // One further on than in the list above: the row "Recent folders" itself.
    f.h.comp.invoke_menu_trailing(last as i32 + 1);
    f.h.advance(0);
    assert!(f.h.comp.get_menu_open(), "the menu stays open");
    assert_eq!(labels(&f)[1], last_name, "the pinned row climbs");
    assert_eq!(pinned_roots(&f.prefs).len(), 1);
    // The menu grew by the pin's row: it is drawn before it is measured.
    f.h.render();
    // Clicking the second row (the first folder, after the group's 9 px gap) opens a tab there.
    let rows_before = f.rows();
    let c = &f.h.comp;
    let row_y =
        c.get_menu_panel_y() + f.hair_phys() as f32 / f.scale + 4.0 + 28.0 + 9.0 + 28.0 / 2.0;
    f.h.click(c.get_menu_panel_x() + 20.0, row_y);
    f.pump_until("the menu tab", |f| f.rows() == rows_before + 1);
    assert!(!f.h.comp.get_menu_open());

    // No recents at all: the first row, then one disabled note.
    for r in recent_roots(&f.prefs) {
        forget_root(&f.prefs, &r);
    }
    for r in pinned_roots(&f.prefs) {
        forget_root(&f.prefs, &r);
        flare_settings::recent_roots::toggle_pin(&f.prefs, &r);
    }
    f.h.click(ax, ay);
    f.h.advance(0);
    assert!(f.h.comp.get_menu_open());
    assert_eq!(
        labels(&f),
        [crate::menus_ui::CHOOSE_FOLDER, "No recent folders"]
    );
    assert!(f.h.comp.get_menu_rows().row_data(1).unwrap().disabled);
}

/// Rule 1470 (Max, 2026-12-05): with "Recent folders shown" at 30 the folder menu lists 30 recents, the ones with an
/// open tab among them while "Hide folders open in a tab" is off (the default). They stand in the flyout of "Recent
/// folders" (rule 2032), which is taller than the window, so it is capped. At 100% and 150%.
/// `FLARE_SAVE_RECENT_PNG=<dir>` saves the menu.
#[test]
fn thirty_recents_fill_the_folder_menu_and_open_ones_stay_until_hidden() {
    for s in [1.0_f32, 1.5] {
        let f = Fx::with_prefs(
            Opts::default()
                .saved(&[r"C:\w\proj01", r"C:\w\proj02"])
                .scale(s),
            |p| {
                for n in names(36).iter().rev() {
                    remember_root(p, n);
                }
                set_recent_shown(p, 30);
            },
        );
        f.restore();
        let labels = |f: &Fx| -> Vec<String> {
            let rows = f.h.comp.get_menu_rows();
            (0..rows.row_count())
                .filter_map(|i| rows.row_data(i))
                // The folders of the flyout too: "New worktree tab" comes after them.
                .take_while(|r| r.label != crate::menus_ui::NEW_WORKTREE)
                .filter(|r| !r.flyout)
                .map(|r| r.label.to_string())
                .collect()
        };
        let (ax, ay) = f.arrow_center();
        f.h.click(ax, ay);
        f.h.advance(0);
        assert!(f.h.comp.get_menu_open(), "scale {s}");
        let shown = labels(&f);
        assert_eq!(shown.len(), 31, "scale {s}: choose, then 30 recents");
        // The two open tabs' folders are the newest (every spawn remembers its folder) and stay listed.
        let mut open = [shown[1].as_str(), shown[2].as_str()];
        open.sort_unstable();
        assert_eq!(
            open,
            ["proj01", "proj02"],
            "scale {s}: the open folders are listed"
        );
        assert_eq!(shown[30], "proj30");
        let save = |what: &str| {
            if let Ok(dir) = std::env::var("FLARE_SAVE_RECENT_PNG") {
                let name = format!("folder-menu-30-{what}-{}.png", (s * 100.0) as u32);
                f.h.render()
                    .save_png(&std::path::Path::new(&dir).join(name))
                    .unwrap();
            }
        };
        save("closed");
        // The menu itself is short (rule 2032): five rows. The pointer on "Recent folders" opens the 30 beside it, capped
        // inside the window.
        let c = &f.h.comp;
        assert!(c.get_menu_h() < 200.0, "scale {s}: {}", c.get_menu_h());
        assert_eq!(c.get_menu_open_sub(), -1);
        let x = c.get_menu_panel_x() + 20.0;
        let y = c.get_menu_panel_y() + 4.0 + 28.0 + 9.0 + 14.0;
        f.h.move_to(x, y);
        f.h.advance(0);
        assert_eq!(c.get_menu_open_sub(), 1, "scale {s}");
        let (top, foot) = (c.get_menu_fly_y(), c.get_menu_fly_y() + c.get_menu_fly_h());
        assert!(
            top >= 7.5 && foot <= f.css.1 as f32 - 7.5,
            "scale {s}: {top} to {foot}"
        );
        save("open");
        // A pin pressed in the flyout: the folder goes up into the menu, and the flyout stays open beside its row.
        let (fx, fw, before) = (c.get_menu_fly_x(), c.get_menu_fly_w(), c.get_menu_h());
        f.h.click(fx + fw - 20.0, top + 5.0 + 14.0);
        f.h.advance(0);
        assert_eq!(pinned_roots(&f.prefs).len(), 1, "scale {s}");
        assert!(c.get_menu_open());
        assert!(c.get_menu_h() > before, "scale {s}: the pin has a row");
        assert_eq!(
            c.get_menu_open_sub(),
            2,
            "scale {s}: the flyout moved along"
        );
        save("pinned");
        flare_settings::recent_roots::toggle_pin(&f.prefs, &pinned_roots(&f.prefs)[0]);
        f.h.leave();
        f.h.comp.invoke_menu_dismissed();
        f.h.advance(0);

        // Hiding on: the two open folders leave, older recents take their spots, still 30.
        set_hide_open_folders(&f.prefs, true);
        f.pump();
        f.h.click(ax, ay);
        f.h.advance(0);
        let hidden = labels(&f);
        assert_eq!(hidden.len(), 31, "scale {s}");
        assert_eq!(
            hidden[1], "proj03",
            "scale {s}: the open folders are left out"
        );
        assert_eq!(hidden[30], "proj32");
    }
}

#[test]
fn a_right_click_outside_an_open_menu_opens_the_menu_of_the_tab_under_it() {
    for s in [1.0_f32, 2.25] {
        let f = Fx::new(Opts::default().saved(&[r"C:\a", r"C:\b", r"C:\c"]).scale(s));
        f.restore();
        // A is the last tab: its menu hangs right and down, away from tab B above it.
        let (ax, ay) = f.tab_center(2);
        let (bx, by) = f.tab_center(0);
        f.h.right_click(ax, ay);
        f.h.advance(0);
        assert!(f.h.comp.get_menu_open(), "scale {s}");
        assert!((f.h.comp.get_menu_y() - ay).abs() < 1.0, "scale {s}");
        // Another tab: the one click closes menu A and opens tab B's, hung at the new point.
        f.h.right_click(bx, by);
        f.pump();
        assert!(
            f.h.comp.get_menu_open(),
            "scale {s}: reopened, not toggled shut"
        );
        assert!((f.h.comp.get_menu_y() - by).abs() < 1.0, "scale {s}");
        // The menu belongs to tab B: its folder is what Copy folder path would copy.
        let rows = f.h.comp.get_menu_rows();
        assert_eq!(rows.row_data(0).unwrap().label, "New tab here", "scale {s}");
        // The New tab button has no menu of its own: the one click only closes.
        let (px, py) = f.plus_center();
        f.h.right_click(px, py);
        f.pump();
        assert!(!f.h.comp.get_menu_open(), "scale {s}");
        assert_eq!(f.rows(), 3, "scale {s}: it opened no tab");
        // A left press outside only closes: tab 1 is above the last tab's menu.
        f.h.right_click(ax, ay);
        f.pump();
        assert!(f.h.comp.get_menu_open(), "scale {s}");
        let (cx, cy) = f.tab_center(1);
        f.h.click(cx, cy);
        f.pump();
        assert!(!f.h.comp.get_menu_open(), "scale {s}");
        assert_eq!(f.front_cwd(), r"C:\a", "scale {s}: it picked no tab");
    }
}

#[test]
fn a_right_click_outside_a_settings_dropdown_closes_it_and_opens_the_tab_menu() {
    let f = Fx::new(Opts::default().saved(&[r"C:", r"C:", r"C:\c"]));
    f.restore();
    let (tx, ty) = f.tab_center(0);
    let b = slint::ComponentHandle::global::<crate::SettingsBridge>(&f.h.comp);
    // The Settings controller is not part of this fixture: stand in for its close.
    b.on_select_dismissed({
        let w = slint::ComponentHandle::as_weak(&f.h.comp);
        move || {
            if let Some(a) = w.upgrade() {
                slint::ComponentHandle::global::<crate::SettingsBridge>(&a).set_select_open(false);
            }
        }
    });
    b.set_select_x(300.0);
    b.set_select_y(200.0);
    b.set_select_w(160.0);
    b.set_select_h(80.0);
    b.set_select_open(true);
    f.h.advance(0);
    f.h.right_click(tx, ty);
    f.pump();
    assert!(!b.get_select_open(), "the dropdown closed");
    assert!(
        f.h.comp.get_menu_open(),
        "the tab menu opened under the pointer"
    );
    assert!((f.h.comp.get_menu_x() - tx).abs() < 1.0);
    assert!((f.h.comp.get_menu_y() - ty).abs() < 1.0);
}

#[test]
fn exit_ends_its_tab_and_ctrl_w_closes_the_front() {
    let f = Fx::new(Opts::default().saved(&["C:\\a", "C:\\b"]));
    f.restore();
    f.wait_made("C:\\a");
    f.wait_made("C:\\b");
    assert_eq!(f.front_cwd(), "C:\\a");
    f.made_with("C:\\a")[0].exit(0);
    f.pump_until("the tab to go", |f| f.rows() == 1);
    assert_eq!(f.cwds(), ["C:\\b"]);
    assert_eq!(f.front_cwd(), "C:\\b");
    f.ctrl_t();
    f.pump_until("the new tab", |f| f.rows() == 2);
    assert_eq!(f.front_cwd(), HOME);
    assert_eq!(f.key(ctrl("w", "KeyW")), KeyOutcome::Consumed);
    assert_eq!(f.cwds(), ["C:\\b"]);
    assert_eq!(f.front_cwd(), "C:\\b");
}

#[test]
fn two_saved_tabs_return_in_their_folders_in_order() {
    let f = Fx::new(Opts::default().saved(&["C:\\one", "C:\\two"]));
    f.restore();
    f.pump_until("both shells", |f| f.sp.made().len() >= 2);
    assert_eq!(f.cwds(), ["C:\\one", "C:\\two"]);
    // One shell per saved tab, each in its own folder (a spare shell warmed in the new-tab
    // folder is not a tab).
    for want in ["C:\\one", "C:\\two"] {
        f.pump_until("a spawn", |f| f.made_with(want).len() == 1);
    }
    let rows = f.all_rows();
    let tips: Vec<&str> = rows.iter().map(|r| r.tip.as_str()).collect();
    assert_eq!(
        tips,
        ["C:\\one", "C:\\two"],
        "the sidebar keeps the saved order"
    );
    assert!(rows[0].active, "the saved front is in front");
}

#[test]
fn the_first_frame_has_the_tabs_and_the_ring_on_agent_tabs() {
    let f = Fx::new(Opts {
        saved: vec![
            ("C:\\a".to_string(), None),
            ("C:\\b".to_string(), Some(AgentKind::Claude)),
        ],
        ..Opts::default()
    });
    // Before the restore answered: placeholders at the first render.
    f.park_pointer();
    let fr = f.h.render();
    let rows = f.all_rows();
    assert_eq!(rows.len(), 2);
    assert!(rows[1].loading && !rows[0].loading);
    // Two cards on the sidebar's ground, and nothing where a third would be.
    let (x, y0, w, h) = f.card(0);
    let drawn = |i: usize| {
        let y = y0 + 50.0 * i as f32;
        fr.count_where(
            f.h.phys(x),
            f.h.phys(y),
            f.h.phys(x + w),
            f.h.phys(y + h),
            |p| !Frame::near(p, SIDE, 2),
        )
    };
    assert!(drawn(0) > 0, "the first card at the first render");
    assert!(drawn(1) > 0, "the second card at the first render");
    assert_eq!(drawn(2), 0, "no third card");
    assert_eq!(f.h.comp.get_front_kind(), 3);
    assert_eq!(f.sp.made().len(), 0, "no shell yet");
    let page = |fr: &Frame| {
        fr.count_where(
            f.h.phys(230.0),
            f.h.phys(100.0),
            f.h.phys(900.0),
            f.h.phys(600.0),
            |p| !is_ground(p),
        )
    };
    assert_eq!(page(&fr), 0, "the front shows the bare ground");
    // The end box: 18 px, 8 in from the card's right edge.
    let ring = |fr: &Frame, i: usize| {
        let (x, y, w, h) = f.card(i);
        fr.count_where(
            f.h.phys(x + w - 26.0),
            f.h.phys(y),
            f.h.phys(x + w - 8.0),
            f.h.phys(y + h),
            |p| Frame::near(p, RING, 40),
        )
    };
    assert_eq!(ring(&fr, 0), 0, "a plain tab has none");
    assert!(ring(&fr, 1) > 0, "the agent tab shows its ring");
    f.restore();
    f.park_pointer();
    let fr = f.h.render();
    let rows = f.all_rows();
    // No session in the folder: the Claude tab comes back as a new blank Claude (rule 1286), so it keeps its ring
    // while Claude starts; the plain tab never had one.
    assert!(!rows[0].loading, "the plain tab has no ring");
    assert!(rows[1].loading, "the new blank Claude is still starting");
    assert!(ring(&fr, 1) > 0);
}

#[test]
fn a_handed_folder_is_a_new_tab_even_when_shown_already() {
    let f = Fx::new(Opts {
        real_fs: true,
        ..Opts::default()
    });
    let sub = f.dir.path().join("sub");
    std::fs::create_dir(&sub).unwrap(); // sync-ok: test code only, never the app
    f.restore();
    f.open_via_handoff("sub");
    f.pump_until("the tab", |f| f.rows() == 1);
    f.open_via_handoff("sub");
    f.pump_until("the second tab", |f| f.rows() == 2);
    assert_eq!(f.cwds()[0], f.cwds()[1]);
    assert_eq!(Path::new(&f.cwds()[1]), sub.as_path());
    assert_eq!(f.log.borrow().raised, 2);
}

fn open_agent_tab(f: &Fx) -> String {
    f.ctrl_t();
    f.pump_until("the tab", |f| f.rows() == 1);
    let id = f.ctl.borrow().model().active().unwrap().id.clone();
    f.ctl
        .borrow_mut()
        .model_mut()
        .set_agent(&id, Some(AgentKind::Claude));
    id
}

#[test]
fn a_tab_with_an_agent_asks_and_cancel_keeps_it() {
    let f = Fx::new(Opts::default());
    f.restore();
    let id = open_agent_tab(&f);
    // The question names the agent (and, when it works, how long).
    assert_eq!(f.key(ctrl("w", "KeyW")), KeyOutcome::Consumed);
    assert!(f.h.comp.get_dialog_open());
    assert_eq!(
        f.h.comp.get_dialog_title().as_str(),
        "Close the tab and end the agent?"
    );
    let body = |working: Option<u64>| {
        let label = f.ctl.borrow().model().labels()[0].clone();
        ask_view(
            &tab_ask(
                &id,
                &label,
                flare_agent::kinds::DetectedAgent::Claude,
                working,
            ),
            flare_tabs::close_flow::NAME_INK,
        )
        .body
    };
    assert!(body(None).contains("Claude"), "{}", body(None));
    assert!(
        body(Some(65_000)).contains("working for"),
        "{}",
        body(Some(65_000))
    );
    // Tab moves between the two buttons and never leaves: one Tab lands on Cancel.
    f.type_text("\t");
    f.type_text("\n");
    assert!(!f.h.comp.get_dialog_open(), "Enter on Cancel cancels");
    assert_eq!(f.rows(), 1, "the tab stays");
    // Two Tabs are back on the primary; Shift+Tab from the primary lands on Cancel.
    f.key(ctrl("w", "KeyW"));
    f.type_text("\t");
    f.type_text("\t");
    f.type_text("\n");
    assert!(!f.h.comp.get_dialog_open(), "confirm closes");
    assert_eq!(f.rows(), 0);
    let g = Fx::new(Opts::default());
    g.restore();
    let _ = open_agent_tab(&g);
    g.key(ctrl("w", "KeyW"));
    g.type_text("\u{19}");
    g.type_text("\n");
    assert_eq!(g.rows(), 1, "Shift+Tab from the primary lands on Cancel");
    // Escape cancels.
    g.key(ctrl("w", "KeyW"));
    assert!(g.h.comp.get_dialog_open());
    g.type_text("\u{1b}");
    assert!(!g.h.comp.get_dialog_open());
    assert_eq!(g.rows(), 1);
    // A press over the title bar cancels.
    g.key(ctrl("w", "KeyW"));
    assert!(g.h.comp.get_dialog_open());
    g.h.click(300.0, 10.0);
    g.h.advance(0);
    assert!(!g.h.comp.get_dialog_open());
    assert_eq!(g.rows(), 1);
    // The working variant.
    {
        let mut c = g.ctl.borrow_mut();
        let id = c.model().active().unwrap().id.clone();
        c.set_working(&id, Some(0));
    }
    g.clock.set(65_000);
    g.key(ctrl("w", "KeyW"));
    assert!(g.h.comp.get_dialog_open());
    g.h.comp.invoke_dialog_confirm();
    assert_eq!(g.rows(), 0);
    assert!(f.nothing_was_typed() && g.nothing_was_typed());
}

#[test]
fn ctrl_t_and_ctrl_tab_do_nothing_under_the_question() {
    let f = Fx::new(Opts::default().saved(&["C:\\a", "C:\\b"]));
    f.restore();
    f.wait_made("C:\\a");
    let id = f.ctl.borrow().model().active().unwrap().id.clone();
    f.ctl
        .borrow_mut()
        .model_mut()
        .set_agent(&id, Some(AgentKind::Claude));
    f.key(ctrl("w", "KeyW"));
    assert!(f.h.comp.get_dialog_open());
    assert_eq!(f.key(ctrl("t", "KeyT")), KeyOutcome::Consumed);
    assert_eq!(
        f.key(KeyEvent::new("Tab", "Tab").ctrl()),
        KeyOutcome::Consumed
    );
    assert_eq!(f.rows(), 2, "no tab was opened");
    assert_eq!(f.front_cwd(), "C:\\a", "no tab was stepped to");
    assert!(f.nothing_was_typed(), "the keys never reached the pty");
}

#[test]
fn the_buttons_are_at_the_right_one_row_above_the_terminal_with_the_tabs_beside_it() {
    for s in [1.0_f32, 1.5, 2.25] {
        let f = Fx::new(Opts::default().scale(s).saved(&["C:\\a", "C:\\b", "C:\\c"]));
        f.restore();
        f.pump_until("a shell", |f| !f.sp.made().is_empty());
        f.park_pointer();
        let fr = f.h.render();
        // The terminal (the test's red page) starts one 36 css px row down, under the page's hairline, and right of
        // the sidebar and its hairline.
        let page = fr
            .bbox_where(0, 0, fr.w, fr.h, |p| Frame::near(p, RED, 2))
            .expect("page pixels");
        assert_eq!(
            page.1,
            (36.0 * s).round() as u32 + f.hair_phys(),
            "scale {s}: the page is one row down"
        );
        // Its left hairline may be thinner beside the rounded corner, so the first red column is on or after it.
        let side = (220.0 * s).round() as u32;
        assert!(
            (side..=side + f.hair_phys()).contains(&page.0),
            "scale {s}: the page is beside the tabs ({} for {side})",
            page.0
        );
        // The buttons are at the right end: close is the last 32 css px (+6 padding).
        let (cx, cy) = f.button_center(0);
        f.h.click(cx, cy);
        let (mx, my) = f.button_center(1);
        f.h.click(mx, my);
        let (nx, ny) = f.button_center(2);
        f.h.click(nx, ny);
        assert_eq!(f.log.borrow().close_clicks, 1, "scale {s}");
        assert_eq!(f.log.borrow().maximize_clicks, 1, "scale {s}");
        assert_eq!(f.log.borrow().minimize_clicks, 1, "scale {s}");
        // The free part of the title row is not a tab: a press there picks nothing and closes a menu.
        let (tx, ty) = f.tab_center(1);
        f.h.click(tx, ty);
        f.h.right_click(tx, ty);
        f.h.advance(0);
        assert!(f.h.comp.get_menu_open(), "scale {s}");
        f.h.click(500.0, BAR_H / 2.0);
        f.h.advance(0);
        assert!(
            !f.h.comp.get_menu_open(),
            "scale {s}: the title row closes it"
        );
        assert_eq!(f.front_cwd(), "C:\\b", "scale {s}: it picked no tab");
        assert!(!f.h.comp.get_carrying());
    }
    // With no tabs the row still holds the buttons.
    let f = Fx::new(Opts::default());
    f.restore();
    assert_eq!(f.rows(), 0);
    let (cx, cy) = f.button_center(0);
    f.h.click(cx, cy);
    assert_eq!(f.log.borrow().close_clicks, 1);
}

/// Rule 1770: a tab's tip names its whole path, so it waits a short rest, then sits beside the tab, on its middle.
#[test]
fn a_name_tip_waits_its_rest_and_sits_beside_the_tab() {
    use flare_tabs::tip_place::TIP_SHOW_MS;
    for s in [1.0_f32, 2.25] {
        let f = Fx::new(
            Opts::default()
                .scale(s)
                .saved(&["C:\\w\\a", "C:\\w\\bravo", "C:\\w\\c"]),
        );
        f.restore();
        let (x, y) = f.tab_center(1);
        let (cx, _, cw, _) = f.card(1);
        f.h.move_to(x, y);
        f.h.advance(0);
        assert!(!f.h.comp.get_tip_visible(), "scale {s}: not at once");
        f.clock.set(f.clock.get() + TIP_SHOW_MS - 1);
        f.ctl.borrow_mut().tick();
        assert!(
            !f.h.comp.get_tip_visible(),
            "scale {s}: {} ms is too early",
            TIP_SHOW_MS - 1
        );
        f.clock.set(f.clock.get() + 2);
        f.ctl.borrow_mut().tick();
        assert!(f.h.comp.get_tip_visible(), "scale {s}: after its rest");
        assert_eq!(f.h.comp.get_tip_text().as_str(), "C:\\w\\bravo");
        let centre = f.h.comp.get_tip_y() + f.h.comp.get_tip_h() / 2.0;
        assert!(
            (centre - y).abs() <= 1.0,
            "scale {s}: tip centre {centre} vs {y}"
        );
        assert_eq!(f.h.comp.get_tip_side(), 2, "right of the tab");
        let gap = f.h.comp.get_tip_x() - (cx + cw);
        assert!(
            (gap - 10.0).abs() <= 1.0,
            "scale {s}: {gap} css px beside the tab"
        );
        // A press clears it.
        f.h.click(x, y);
        f.h.advance(0);
        assert!(
            !f.h.comp.get_tip_visible(),
            "scale {s}: a press clears the tip"
        );
    }
}

/// Rule 1770: the New tab button's tip counts as an icon's, so it shows in the very frame the hover lands, with no tick
/// of the controller's timer.
#[test]
fn an_icon_tip_shows_on_the_first_hover_frame() {
    for s in [1.0_f32, 1.5] {
        let f = Fx::new(Opts::default().scale(s).saved(&["C:\\w\\a"]));
        f.restore();
        let (x, y) = f.plus_center();
        f.park_pointer();
        f.h.move_to(x, y);
        f.h.advance(0);
        assert!(f.h.comp.get_tip_visible(), "scale {s}: at once");
        assert_eq!(
            f.h.comp.get_tip_text(),
            f.h.comp.get_new_tab_side_title(),
            "scale {s}"
        );
        // Leaving takes it away when the round of hover changes is over.
        f.park_pointer();
        f.h.advance(0);
        assert!(!f.h.comp.get_tip_visible(), "scale {s}: leaving hides it");
    }
}

/// Rule 1770: from one tab straight onto the next, the next tab's tip shows at once (no new rest), and the leave of the
/// first tab, told after the enter of the second, does not take it away.
#[test]
fn a_tip_follows_the_pointer_from_tab_to_tab_at_once() {
    use flare_tabs::tip_place::TIP_SHOW_MS;
    let f = Fx::new(Opts::default().saved(&["C:\\w\\a", "C:\\w\\bravo", "C:\\w\\c"]));
    f.restore();
    let (x, y0) = f.tab_center(0);
    let (_, y1) = f.tab_center(1);
    let foot = f.card(0).1 + f.card(0).3;
    let top = f.card(1).1;
    // The pointer rests on tab 0 until its tip shows.
    f.h.move_to(x, y0);
    f.h.advance(0);
    f.clock.set(f.clock.get() + TIP_SHOW_MS);
    f.ctl.borrow_mut().tick();
    assert_eq!(f.h.comp.get_tip_text().as_str(), "C:\\w\\a");
    // Then onto tab 1, from the foot of one card to the top of the next in one move.
    f.h.move_to(x, foot - 1.0);
    f.h.advance(0);
    f.h.move_to(x, top + 1.0);
    f.h.advance(0);
    f.h.advance(0);
    assert!(f.h.comp.get_tip_visible(), "the next tab's tip is up");
    assert_eq!(f.h.comp.get_tip_text().as_str(), "C:\\w\\bravo");
    f.h.move_to(x, y1);
    f.h.advance(0);
    f.h.advance(0);
    assert!(f.h.comp.get_tip_visible(), "and stays");
}

/// Rule 1770: a tip is drawn at its final place from its first shown frame; it never slides from the last tip's place
/// nor leans in (the quick view's logo tips moved a couple of px after they showed).
#[test]
fn a_tip_never_moves_after_its_first_frame() {
    let f = Fx::new(Opts::default().saved(&["C:\\w\\a", "C:\\w\\bravo"]));
    f.restore();
    let (tx, ty) = f.tab_center(0);
    let (px, py) = f.plus_center();
    let still = |what: &str| {
        let at = (f.h.comp.get_tip_x(), f.h.comp.get_tip_y());
        for step in [0, 8, 16, 40, 200] {
            f.h.advance(step);
            let drawn = (f.h.comp.get_tip_drawn_x(), f.h.comp.get_tip_drawn_y());
            assert_eq!(
                drawn, at,
                "{what}: drawn at {drawn:?}, placed at {at:?}, after {step} ms more"
            );
        }
    };
    // An icon tip, then a name tip somewhere else (after the first went), then the icon's again.
    f.h.move_to(px, py);
    f.h.advance(0);
    assert!(f.h.comp.get_tip_visible());
    still("the New tab button's tip");
    f.park_pointer();
    f.h.advance(500);
    f.h.move_to(tx, ty);
    f.h.advance(0);
    f.clock.set(f.clock.get() + 5_000);
    f.ctl.borrow_mut().tick();
    assert!(f.h.comp.get_tip_visible());
    still("the tab's tip");
    f.h.move_to(px, py);
    f.h.advance(0);
    f.h.advance(0);
    assert!(f.h.comp.get_tip_visible());
    assert_eq!(f.h.comp.get_tip_text(), f.h.comp.get_new_tab_side_title());
    still("the New tab button's tip again, straight from the tab's");
}

/// Rule 1773: moving over the same icon keeps its tip (the window tells the controller every move); the wheel takes it
/// away, and an item under the still pointer shows no tip until the pointer moves again.
#[test]
fn a_move_keeps_a_tip_and_the_wheel_quiets_tips_until_the_next_move() {
    let f = Fx::new(Opts::default().saved(&["C:\\w\\a"]));
    f.restore();
    let (px, py) = f.plus_center();
    f.park_pointer();
    f.h.move_to(px, py);
    f.h.advance(0);
    assert!(f.h.comp.get_tip_visible());
    for dx in [1.0, 2.0, 3.0] {
        f.ctl.borrow_mut().on_cursor(px + dx, py);
        f.h.move_to(px + dx, py);
        f.h.advance(0);
        f.h.advance(0);
        assert!(f.h.comp.get_tip_visible(), "still up after a {dx} px move");
    }
    // The wheel: the tip goes.
    f.ctl.borrow_mut().tip_wheel();
    assert!(!f.h.comp.get_tip_visible(), "the wheel hides it");
    // An item that comes under the still pointer (here: the pointer leaves and comes back with no move told) waits.
    f.park_pointer();
    f.h.advance(0);
    f.h.move_to(px, py);
    f.h.advance(0);
    f.h.advance(0);
    assert!(!f.h.comp.get_tip_visible(), "quiet until the pointer moves");
    f.ctl.borrow_mut().on_cursor(px, py);
    assert!(f.h.comp.get_tip_visible(), "a move shows it");
}

#[test]
fn the_sidebar_works_at_every_scale() {
    for s in SCALES {
        // Click the second tab, middle-click the third.
        let f = Fx::new(Opts::default().scale(s).saved(&["C:\\a", "C:\\b", "C:\\c"]));
        f.restore();
        let (x, y) = f.tab_center(1);
        f.h.click(x, y);
        f.h.advance(0);
        assert_eq!(f.front_cwd(), "C:\\b", "scale {s}");
        let (x, y) = f.tab_center(2);
        f.h.middle_click(x, y);
        f.h.advance(0);
        assert_eq!(f.cwds(), ["C:\\a", "C:\\b"], "scale {s}");
        assert_eq!(f.front_cwd(), "C:\\b", "scale {s}");
    }
}

/// Ctrl+Shift+K with the sidebar collapsed: the find box has the keys at once and holds the sidebar out over the
/// terminal; Enter fronts the match and the sidebar goes away again.
#[test]
fn ctrl_shift_k_shows_a_collapsed_sidebar_with_the_find_box() {
    let f = Fx::with_prefs(
        Opts::default().saved(&["C:\\w\\api", "C:\\w\\web", "C:\\w\\docs"]),
        |p| set_sidebar_mode_stored(p, SidebarMode::Collapsed),
    );
    f.restore();
    assert!(f.h.comp.get_sidebar_collapsed() && !f.h.comp.get_sidebar_revealed());
    assert_eq!(
        f.key(KeyEvent::new("K", "KeyK").ctrl().shift()),
        KeyOutcome::Consumed
    );
    assert!(f.h.comp.get_chrome_has_focus(), "the find box has the keys");
    f.step(100);
    assert!(f.h.comp.get_sidebar_revealed(), "the sidebar slides out");
    // The pointer is nowhere near: the box alone keeps it out. In small steps, as the frames of a window come: the
    // slide starts at its first frame, and Slint takes the keys from a box that is still off the window's edge.
    for _ in 0..10 {
        f.step(100);
    }
    assert!(
        f.h.comp.get_sidebar_revealed(),
        "and stays while it is used"
    );
    f.type_text("web");
    f.type_text("\n");
    assert_eq!(f.front_cwd(), "C:\\w\\web");
    assert!(
        !f.h.comp.get_chrome_has_focus(),
        "the terminal has the keys"
    );
    f.step(200);
    assert!(!f.h.comp.get_sidebar_revealed(), "the sidebar goes away");
    assert_eq!(
        sidebar_mode(&f.prefs),
        SidebarMode::Collapsed,
        "still collapsed"
    );
    assert!(f.nothing_was_typed());
}
