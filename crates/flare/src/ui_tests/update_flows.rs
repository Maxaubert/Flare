//! M9 Task 34: the update flows, the guard and the hostile notes. Headless only.
//!
//! One `Harness<AppWindow>` plus the real `AppCtl` (with its `UpdateCtl`, wired by
//! `AppCtl::attach_update`) and a real `Engine` over `FakeFeed` or `RefusingFeed`, per test. Nothing
//! starts a shell, a network source or an OS window. The test names carry the PT e2e scenarios they
//! port (`updateWindow`, `updateGuard`, `updateNotes`, `tools/e2e/run.mjs` in Prism Terminal v0.55.6).
//! The window's geometry is read from `UpdateWindowPreview` (its out properties are the layout), the
//! flows from the `AppWindow` the app itself drives.
//!
//! The test names are the PT e2e scenario names (camelCase where PT used them), so `docs/test-port.md`
//! can find each one by name; that is why the lint for snake_case names is off in this file.
#![allow(non_snake_case)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flare_agent::kinds::AgentKind;
use flare_settings::kv::PrefStore;
use flare_tabs::restore::NoSessions;
use flare_tabs::tabs_store::TabsStore;
use flare_term::fake::{FakeShells, FakeSpawner};
use flare_term::keys::KeyEvent;
use flare_update::engine::{Calls, CondvarSleeper, Engine, Mode};
use flare_update::feed::{FakeFeed, Feed, RefusingFeed};
use flare_update::notes::{MAX_ENTRIES, NO_NOTES};
use flare_update::preview::{SAMPLE_NOTES, Waiter};
use flare_update::types::{Offer, Outcome};
use flare_win::window_state::WindowStateStore;
use slint::Model;

use crate::appctl::{AppCtl, CloseDecision, Deps, KeyOutcome, Post, TermPorts, UiMsg, UpdateParts};
use crate::tab_host::TabHost;
use crate::ui_harness::Harness;
use crate::update_ctl::PostEvents;
use crate::{AppWindow, UpdateWindowPreview};

type Queue = Arc<Mutex<VecDeque<UiMsg>>>;
type Jobs = Rc<RefCell<Vec<Box<dyn FnOnce() + Send>>>>;

/// `Theme.sel-bg` (the chip fill) and `Theme.on-accent` (the chip's label ink), as in the chip tests.
const SEL_BG: [u8; 4] = [0xfe, 0x8f, 0x34, 255];
const ON_ACCENT: [u8; 4] = [0x0b, 0x0b, 0x0f, 255];
const ESC: &str = "\u{1b}";

/// The preview's current version: its offer is the next minor, 0.56.0.
const CURRENT: &str = "0.55.6";

struct NoWait;

impl Waiter for NoWait {
    fn wait(&self, _ms: u64) {}
}

struct Fx {
    h: Harness<AppWindow>,
    ctl: Rc<RefCell<AppCtl>>,
    q: Queue,
    engine: Arc<Engine>,
    jobs: Jobs,
    quits: Rc<Cell<u32>>,
    raised: Rc<Cell<u32>>,
    clock: Rc<Cell<u64>>,
    /// Counts the downloads the feed was asked for (shares its state with the feed the engine uses).
    probe: FakeFeed,
    _dir: tempfile::TempDir,
}

fn make(mode: Mode, feed: Arc<dyn Feed>, probe: FakeFeed, current: &str) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let q: Queue = Arc::default();
    let post: Post = {
        let q = q.clone();
        Arc::new(move |m| q.lock().unwrap().push_back(m))
    };
    let prefs = PrefStore::memory();
    let sp = FakeSpawner::new();
    let waker: Arc<dyn Fn() + Send + Sync> = {
        let post = post.clone();
        Arc::new(move || post(UiMsg::HostWake))
    };
    let host = TabHost::new(sp.clone(), FakeShells::new(), prefs.clone(), waker, None);
    let clock = Rc::new(Cell::new(0u64));
    let quits = Rc::new(Cell::new(0u32));
    let raised = Rc::new(Cell::new(0u32));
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
        is_dir: Arc::new(|p| !p.contains("gone")),
        home: "C:\\home".to_string(),
        clock: {
            let c = clock.clone();
            Rc::new(move || c.get())
        },
        post: post.clone(),
        clipboard: Rc::new(|_| {}),
        open_url: Rc::new(|_| {}),
        set_grid_source: Rc::new(|_| {}),
        raise: {
            let r = raised.clone();
            Rc::new(move || r.set(r.get() + 1))
        },
        quit: {
            let k = quits.clone();
            Rc::new(move || k.set(k.get() + 1))
        },
        hide: Rc::new(|| {}),
        starter_folders: Rc::new(|_| {}),
        launch_folders: Vec::new(),
        e2e: true,
        term: TermPorts::inert(),
    };
    let h = Harness::new(1.0, 1000, 640, || AppWindow::new().unwrap());
    let ctl = AppCtl::new(&h.comp, deps);
    // Pinned: the runner's Windows "show animations" switch must not decide the clock or the marks (the help panel and chrome motion still read the OS).
    ctl.borrow_mut().set_animations_source(Rc::new(|| true));
    h.advance(0);
    ctl.borrow_mut().refresh();
    let engine = Engine::new(
        mode,
        feed,
        current,
        None,
        Arc::new(PostEvents { post: post.clone() }),
        Arc::new(CondvarSleeper::new()),
        Arc::new(NoWait),
    );
    let jobs: Jobs = Rc::default();
    {
        let j = jobs.clone();
        AppCtl::attach_update(
            &h.comp,
            &ctl,
            UpdateParts {
                engine: engine.clone(),
                current_version: current.to_string(),
                e2e_dir: None,
                profile: Some(dir.path().to_path_buf()),
                spawn: Rc::new(move |job| j.borrow_mut().push(job)),
            },
        );
    }
    Fx {
        h,
        ctl,
        q,
        engine,
        jobs,
        quits,
        raised,
        clock,
        probe,
        _dir: dir,
    }
}

/// A live engine over a fake feed that offers `version` with `notes`.
fn offering(version: &str, notes: &str) -> Fx {
    let probe = FakeFeed::new().offering(version, notes);
    make(Mode::Live, Arc::new(probe.clone()), probe, CURRENT)
}

impl Fx {
    /// Applies every message the workers and the engine posted, on this (the UI) thread.
    fn pump(&self) {
        loop {
            let m = self.q.lock().unwrap().pop_front();
            let Some(m) = m else { break };
            self.ctl.borrow_mut().on_msg(m);
        }
    }

    /// Runs the queued worker jobs (the installs and the state writes) on this thread.
    fn run_jobs(&self) {
        let jobs: Vec<_> = self.jobs.borrow_mut().drain(..).collect();
        for j in jobs {
            j();
        }
    }

    /// One engine check, then the messages it posted.
    fn offered(&self) {
        self.engine.tick();
        self.pump();
    }

    fn app(&self) -> &AppWindow {
        &self.h.comp
    }

    fn click_chip(&self) {
        self.h.comp.invoke_update_chip_clicked();
        self.pump();
    }

    fn install(&self) {
        self.h.comp.invoke_update_main();
        self.pump();
    }

    fn rows(&self) -> usize {
        self.h.comp.get_tab_rows().row_count()
    }

    fn key(&self, ev: KeyEvent) -> KeyOutcome {
        self.ctl.borrow_mut().on_key(&ev)
    }
}

fn entries_of(app: &AppWindow) -> Vec<String> {
    app.get_update_rows()
        .iter()
        .map(|r| r.text.to_string())
        .collect()
}

/// The hostile body of PT's `updateNotes` scenario, plus a bidi override and a `javascript:` link.
fn hostile_body() -> String {
    [
        "## What's Changed",
        "* <img src=x onerror=\"window.__pwned = 1\"> an image tag by @a in https://github.com/o/r/pull/1",
        "* [a link](https://evil.example/login) and <a href=\"https://evil.example\">an anchor</a> by @a in https://github.com/o/r/pull/2",
        "* <script>window.__pwned = 2</script> a script by @a in https://github.com/o/r/pull/3",
        "* <iframe src=\"https://evil.example\"></iframe> a frame by @a in https://github.com/o/r/pull/4",
        "* [click me](javascript:alert(1)) a \u{202e}reversed\u{202c} line by @a in https://github.com/o/r/pull/5",
        "",
        "**Full Changelog**: https://github.com/o/r/compare/v1...v2",
    ]
    .join("\n")
}

fn long_body(n: usize) -> String {
    let mut lines = vec!["## What's Changed".to_string()];
    for i in 0..n {
        lines.push(format!(
            "* Change number {i} with a title long enough to wrap onto a second line by @a in https://github.com/o/r/pull/{i}"
        ));
    }
    lines.join("\n")
}

fn contrast(a: [u8; 4], b: [u8; 4]) -> f64 {
    let hex = |c: [u8; 4]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    flare_theme::ansi::contrast_ratio(&hex(a), &hex(b))
}

// ---- the preview -----------------------------------------------------------------------------

#[test]
fn updateWindow_preview_button_next_minor_accent_click_opens_nothing_installs() {
    let f = make(
        Mode::Preview,
        Arc::new(FakeFeed::new()),
        FakeFeed::new(),
        CURRENT,
    );
    f.engine.start();
    f.pump();
    let app = f.app();
    assert!(app.get_update_chip_shown(), "the preview's button is shown");
    assert_eq!(app.get_update_chip_label(), "Update to 0.56.0");
    assert!(f.engine.offer().expect("an offer").mock, "a preview offer");
    assert!(
        contrast(SEL_BG, ON_ACCENT) >= 4.5,
        "the button's label on its fill reads at 4.5:1 or better"
    );
    f.run_jobs();

    f.click_chip();
    assert!(app.get_update_open(), "the click opens the window");
    assert!(f.jobs.borrow().is_empty(), "and starts nothing");
    assert_eq!(app.get_update_title(), "Flare 0.56.0");
    assert_eq!(app.get_update_from(), "From 0.55.6, 38 MB");

    let kinds: Vec<i32> = app.get_update_rows().iter().map(|r| r.kind).collect();
    assert!(
        kinds.is_sorted(),
        "new, then fixed, then the rest: {kinds:?}"
    );
    assert!([0, 2, 3].iter().all(|k| kinds.contains(k)));
    let entries = entries_of(app);
    assert!(entries.len() >= 5, "at least five entries: {entries:?}");
    for e in &entries {
        for banned in [
            "by @",
            "http",
            "Full Changelog",
            "New Contributors",
            "What's Changed",
            "fix:",
            "fix(",
            "feat:",
        ] {
            assert!(!e.contains(banned), "{banned:?} in {e:?}");
        }
        assert!(!e.contains("pull/"), "no PR link in {e:?}");
    }

    // The whole way: the download, "ready", the restart, and the word that it was a preview.
    f.install();
    f.run_jobs();
    f.pump();
    assert_eq!(app.get_update_title(), "Flare 0.56.0 is ready");
    f.install();
    f.run_jobs();
    f.pump();
    assert_eq!(app.get_update_title(), "This was a preview");
    assert_eq!(app.get_update_sub(), "Nothing was downloaded or installed.");
    assert!(!app.get_update_chip_bad());
    assert_eq!(f.engine.calls(), Calls::default(), "no check, no download");
    f.h.advance(1_000);
    assert_eq!(f.quits.get(), 0);
}

// ---- the guard -------------------------------------------------------------------------------

#[test]
fn updateGuard_a_real_shaped_offer_shows_the_chip_and_is_not_a_preview() {
    let f = offering("99.0.0", SAMPLE_NOTES);
    f.offered();
    let app = f.app();
    assert!(app.get_update_chip_shown());
    assert_eq!(app.get_update_chip_label(), "Update to 99.0.0");
    assert!(
        !f.engine.offer().expect("an offer").mock,
        "a real offer, not a mock"
    );
    assert!(!app.get_update_open(), "the chip alone opens nothing");
}

/// Max, 2026-11-13: a control with a text label gets no tooltip. Hovering "Update <version>" past the tooltip delay
/// shows none, while the settings cog (an icon) still shows its own; a click at the same point opens the window.
#[test]
fn hovering_the_update_button_shows_no_tooltip() {
    let f = offering("99.0.0", SAMPLE_NOTES);
    f.offered();
    let app = f.app();
    assert!(app.get_update_chip_shown());
    let x = app.get_update_chip_x() + app.get_update_chip_w() / 2.0;
    let y = app.get_update_chip_y() + app.get_update_chip_h() / 2.0;
    f.h.move_to(x, y);
    f.h.move_to(x + 1.0, y);
    f.h.advance(0);
    f.clock.set(f.clock.get() + 1_001);
    f.ctl.borrow_mut().tick();
    assert!(!app.get_tip_visible(), "the labelled chip has no tooltip");
    f.h.move_to(1000.0 - 22.0 - 36.0 * 3.0, 18.0);
    f.h.advance(0);
    f.clock.set(f.clock.get() + 1_001);
    f.ctl.borrow_mut().tick();
    assert!(app.get_tip_visible(), "the cog still has its tooltip");
    assert_eq!(app.get_tip_text().as_str(), "Settings (Ctrl+,)");
    f.h.click(x, y);
    f.pump();
    assert!(app.get_update_open(), "the hover point is on the chip");
}
#[test]
fn updateGuard_install_for_another_token_is_refused_with_no_fetch() {
    let f = offering("99.0.0", SAMPLE_NOTES);
    f.offered();
    let token = f.engine.offer().expect("an offer").token;
    assert_ne!(
        f.engine.download(Some(token + 1)),
        Outcome::Ready,
        "a token that is not the offer's is refused"
    );
    assert_eq!(f.probe.downloads(), 0, "and nothing was fetched");
    assert_eq!(f.engine.calls().installs, 0);
}

#[test]
fn updateGuard_empty_notes_say_no_notes_were_published() {
    let f = offering("99.0.0", "");
    f.offered();
    f.click_chip();
    assert!(f.app().get_update_open());
    assert_eq!(f.app().get_update_empty_note(), NO_NOTES);
    assert_eq!(f.app().get_update_rows().row_count(), 0);
}

#[test]
fn updateGuard_ctrl_w_over_the_update_window_still_asks_about_the_agent() {
    let f = offering("99.0.0", SAMPLE_NOTES);
    f.offered();
    f.click_chip();
    let id = f.ctl.borrow_mut().open_folder("C:\\a");
    {
        let mut c = f.ctl.borrow_mut();
        c.model_mut().set_agent(&id, Some(AgentKind::Claude));
        c.set_working(&id, Some(0));
    }
    f.clock.set(5_000);
    // Ctrl+W over the update window still raises the question about the agent; no tab closes.
    assert_eq!(
        f.key(KeyEvent::new("w", "KeyW").ctrl()),
        KeyOutcome::Consumed
    );
    assert!(f.app().get_dialog_open(), "the question is up");
    assert_eq!(
        f.app().get_dialog_title().as_str(),
        "Stop the agent and close?"
    );
    assert_eq!(f.rows(), 1, "no tab closed behind the question");
    // Escape reaches the question through the window's own keys (the controller hands it on).
    assert_eq!(
        f.key(KeyEvent::new("Escape", "Escape")),
        KeyOutcome::Slint,
        "Escape goes to the question, not the shell"
    );
    f.app().invoke_dialog_cancel();
    f.pump();
    assert!(
        !f.app().get_dialog_open(),
        "Escape backs out of the question"
    );
    assert!(
        f.app().get_update_open(),
        "and the update window is still there"
    );
    assert_eq!(f.rows(), 1);

    // The window's own close is held the same way while an agent works.
    assert_eq!(
        f.ctl.borrow_mut().on_close_requested(),
        CloseDecision::KeepOpen,
        "an agent works: the close is held"
    );
    assert!(f.app().get_dialog_open(), "the question is up");
    assert_eq!(
        f.app().get_dialog_title().as_str(),
        "Stop the agent and close the window?"
    );
    assert_eq!(f.raised.get(), 1, "the window is raised for it");
    f.app().invoke_dialog_cancel();
    f.pump();
    assert!(
        !f.app().get_dialog_open(),
        "backing out closes the question"
    );
    assert_eq!(f.quits.get(), 0);
}

/// Rule 2029: the download never asks and never stops an agent; the restart asks first.
#[test]
fn updateGuard_the_restart_asks_about_a_working_agent_and_the_download_does_not() {
    let f = offering("99.0.0", SAMPLE_NOTES);
    f.offered();
    f.run_jobs();
    let id = f.ctl.borrow_mut().open_folder("C:\\a");
    {
        let mut c = f.ctl.borrow_mut();
        c.model_mut().set_agent(&id, Some(AgentKind::Claude));
        c.set_working(&id, Some(0));
    }
    f.clock.set(5_000);
    f.click_chip();
    f.install();
    let app = f.app();
    assert!(!app.get_dialog_open(), "a download asks nothing");
    f.run_jobs();
    f.pump();
    assert_eq!(app.get_update_main_label(), "Restart to update");
    assert_eq!(f.probe.applies(), 0);

    f.install();
    assert!(app.get_dialog_open(), "the close question is up");
    assert_eq!(
        app.get_dialog_title().as_str(),
        "Stop the agent and install the update?"
    );
    assert_eq!(app.get_dialog_primary().as_str(), "Install and restart");
    assert!(!app.get_update_open(), "the update window steps aside");
    assert!(f.jobs.borrow().is_empty(), "nothing starts while asked");

    app.invoke_dialog_cancel();
    f.pump();
    assert!(!app.get_dialog_open());
    assert!(app.get_update_open(), "Cancel: the window comes back");
    assert_eq!(app.get_update_title(), "Flare 99.0.0 is ready");
    assert!(f.jobs.borrow().is_empty(), "and nothing started");

    f.install();
    app.invoke_dialog_confirm();
    f.pump();
    assert_eq!(f.jobs.borrow().len(), 1, "the go-ahead starts the restart");
    assert_eq!(f.probe.applies(), 0);
    f.run_jobs();
    f.pump();
    assert_eq!(f.probe.applies(), 1);
    assert_eq!(f.quits.get(), 0, "not before the 400 ms");
    f.h.advance(400);
    assert_eq!(f.quits.get(), 1);
}

#[test]
fn updateGuard_a_failed_download_says_so_and_can_be_tried_again() {
    let refusing: Arc<dyn Feed> = Arc::new(RefusingFeed::new(SAMPLE_NOTES));
    let f = make(Mode::Off, refusing, FakeFeed::new(), CURRENT);
    f.engine.set_offer(Offer {
        version: "99.0.0".into(),
        notes: SAMPLE_NOTES.into(),
        ..Offer::default()
    });
    f.pump();
    f.click_chip();
    f.install();
    f.run_jobs();
    f.pump();
    let app = f.app();
    assert_eq!(app.get_update_title(), "The download failed");
    assert!(app.get_update_sub().ends_with("You still have 0.55.6."));
    assert_eq!(app.get_update_chip_label(), "Update failed");
    assert!(app.get_update_chip_bad());
    assert_eq!(app.get_update_left_label(), "Close");
    assert_eq!(app.get_update_main_label(), "Try again");
    f.install();
    assert_eq!(app.get_update_title(), "Downloading Flare 99.0.0");
}

// ---- the hostile notes -----------------------------------------------------------------------

#[test]
fn updateNotes_a_hostile_body_becomes_no_element_and_runs_no_handler() {
    let f = offering("99.0.0", &hostile_body());
    f.offered();
    f.click_chip();
    let app = f.app();
    assert!(app.get_update_open());
    let entries = entries_of(app);
    assert!(!entries.is_empty(), "the lines survive as plain strings");
    let text = entries.join("|");
    for banned in [
        "<",
        ">",
        "onerror",
        "javascript:",
        "evil.example",
        "by @",
        "http",
        "pwned",
        "\u{202e}",
    ] {
        assert!(!text.contains(banned), "{banned:?} survived in {text:?}");
    }
    assert!(
        text.contains("An image tag") && text.contains("A link and an anchor"),
        "what is left of each line is its words: {text:?}"
    );
}

#[test]
fn updateNotes_the_list_is_capped_at_20_with_plus_10_more_and_scrolls_inside() {
    let f = offering("99.0.0", &long_body(30));
    f.offered();
    f.click_chip();
    let app = f.app();
    let shown = entries_of(app).len();
    assert_eq!(shown, MAX_ENTRIES, "20 shown");
    assert_eq!(app.get_update_more(), "+ 10 more");

    // The buttons stay on screen at 1000 x 420, with the list scrolling inside its cap.
    let h = Harness::new(1.0, 1000, 420, || {
        UpdateWindowPreview::new().expect("the preview builds")
    });
    h.comp.set_rows(app.get_update_rows());
    h.comp.set_more_text("+ 10 more".into());
    h.comp
        .set_notes_max_h(flare_update::geom::notes_max_h(420.0));
    h.comp.set_open(true);
    h.advance(0);
    let _ = h.render();
    let on_screen = |y: f32, hh: f32| y >= 0.0 && y + hh <= 420.0;
    assert!(
        on_screen(h.comp.get_main_y(), h.comp.get_main_h()),
        "Download on screen"
    );
    assert!(
        on_screen(h.comp.get_left_y(), h.comp.get_left_h()),
        "Later on screen"
    );
    assert!(
        h.comp.get_notes_h() <= flare_update::geom::notes_max_h(420.0) + 0.01,
        "the list is capped inside the window"
    );
}

// ---- the keys ---------------------------------------------------------------------------------

/// Escape puts the window away and stops nothing: the download goes on, and the button shows how far it is.
#[test]
fn escape_puts_the_window_away_and_the_download_goes_on() {
    let f = offering("99.0.0", SAMPLE_NOTES);
    f.offered();
    f.run_jobs();
    f.click_chip();
    f.install();
    f.h.key_text(ESC);
    let app = f.app();
    assert!(!app.get_update_open());
    assert_eq!(app.get_update_chip_label(), "Downloading 0%");
    assert_eq!(f.jobs.borrow().len(), 1);
    f.run_jobs();
    f.pump();
    assert!(!app.get_update_open(), "it does not open by itself");
    assert_eq!(app.get_update_chip_label(), "Restart to update");
    f.click_chip();
    assert_eq!(app.get_update_title(), "Flare 99.0.0 is ready");
    assert_eq!(f.probe.applies(), 0);
}

#[test]
fn a_second_press_on_the_button_while_open_changes_nothing() {
    let f = offering("99.0.0", SAMPLE_NOTES);
    f.offered();
    f.run_jobs();
    f.click_chip();
    let app = f.app();
    let seen = || {
        (
            app.get_update_title().to_string(),
            entries_of(app),
            f.engine.calls(),
        )
    };
    let before = seen();
    f.click_chip();
    assert!(app.get_update_open());
    assert_eq!(before, seen());
    assert!(f.jobs.borrow().is_empty());
}

/// The button is over New tab while the sidebar is there, and in the title bar while it is away: never both, never none.
#[test]
fn the_button_is_in_the_sidebar_or_in_the_title_bar() {
    let f = offering("99.0.0", SAMPLE_NOTES);
    f.offered();
    f.ctl.borrow_mut().open_folder("C:\\a");
    let app = f.app();
    let fills = |f: &Fx| {
        let frame = f.h.render();
        let hit = |x0, y0, x1, y1| {
            frame.count_where(x0, y0, x1, y1, |p| {
                crate::ui_harness::Frame::near(p, SEL_BG, 2)
            }) > 400
        };
        (hit(0, 540, 200, 640), hit(300, 0, 1000, 36))
    };
    for (side, collapsed, want) in [
        (true, false, (true, false)),
        (true, true, (false, true)),
        (false, false, (false, true)),
    ] {
        if app.get_sidebar_collapsed() != collapsed {
            f.ctl.borrow_mut().toggle_sidebar();
        }
        // The pointer still rests on the button pressed last: under it the fill is lighter.
        f.h.leave();
        f.h.advance(400);
        f.pump();
        // Last: the sidebar's change tells the window again that there is a tab.
        app.set_has_tabs(side);
        let _ = f.h.render();
        let (in_side, in_bar) = fills(&f);
        assert_eq!(in_bar, want.1, "side {side} collapsed {collapsed}");
        // A sidebar that was just put away is still sliding out on the real clock.
        assert!(collapsed || in_side == want.0, "side {side}");
        let (x, y) = (
            app.get_update_chip_x() + app.get_update_chip_w() / 2.0,
            app.get_update_chip_y() + app.get_update_chip_h() / 2.0,
        );
        f.h.click(x, y);
        assert!(app.get_update_open(), "a press at {x}, {y} opens it");
        app.invoke_update_close();
    }
}
